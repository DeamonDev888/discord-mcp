//! Gestionnaire d'interactions Discord (`INTERACTION_CREATE` : boutons, menus, modals).

use crate::{
    App, Result,
    app::snowflake,
    discord::EPHEMERAL,
    js,
    store::{CUSTOM_BUTTONS, CUSTOM_MENUS, PERSISTENT_BUTTONS, PERSISTENT_MENUS},
};
use chrono::{DateTime, Duration, Utc};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration as StdDuration};

const POLLS_FILE: &str = "polls.json";
const INTRO_FILE: &str = "intro_data.json";

const INTERACTION_APPLICATION_COMMAND: u64 = 2;
const INTERACTION_MESSAGE_COMPONENT: u64 = 3;
const INTERACTION_AUTOCOMPLETE: u64 = 4;
const INTERACTION_MODAL_SUBMIT: u64 = 5;

const COMPONENT_BUTTON: u64 = 2;
const COMPONENT_STRING_SELECT: u64 = 3;

const CALLBACK_CHANNEL_MESSAGE: u64 = 4;
const CALLBACK_DEFERRED_UPDATE: u64 = 6;

const AUTO_HANDLER_ENABLED: bool = true;

/// Contexte d'une interaction entrante. Le jeton n'est jamais journalisé ni exposé via `Debug`.
struct InteractionCtx {
    app: Arc<App>,
    id: String,
    application_id: String,
    token: String,
    kind: u64,
    guild_id: Option<String>,
    channel_id: Option<String>,
    message_id: Option<String>,
    user_id: String,
    username: String,
    member_roles: Vec<String>,
    message: Value,
    data: Value,
    acknowledged: bool,
}

impl InteractionCtx {
    fn from_raw(app: Arc<App>, raw: Value) -> Option<Self> {
        let id = raw["id"].as_str()?.to_string();
        let application_id = raw["application_id"].as_str().unwrap_or_default().to_string();
        let token = raw["token"].as_str()?.to_string();
        let kind = raw["type"].as_u64()?;
        let (user_id, username) = extract_user(&raw);
        let guild_id = raw["guild_id"].as_str().map(str::to_string);
        let channel_id = raw["channel_id"]
            .as_str()
            .or_else(|| raw["channel"]["id"].as_str())
            .map(str::to_string);
        let message_id = raw["message"]["id"].as_str().map(str::to_string);
        let member_roles = raw["member"]["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str().map(str::to_string))
            .collect();

        Some(Self {
            app,
            id,
            application_id,
            token,
            kind,
            guild_id,
            channel_id,
            message_id,
            user_id,
            username,
            member_roles,
            message: raw["message"].clone(),
            data: raw["data"].clone(),
            acknowledged: false,
        })
    }

    /// Acquitte immédiatement le composant sans afficher de nouveau message.
    async fn defer_update(&mut self) -> Result<()> {
        if self.acknowledged {
            return Ok(());
        }
        let path = format!("/interactions/{}/{}/callback", snowflake(&self.id)?, self.token);
        match self.app.rest.post(&path, &json!({ "type": CALLBACK_DEFERRED_UPDATE }), None).await {
            Ok(_) => {
                self.acknowledged = true;
                Ok(())
            }
            Err(e) if e.code == Some(40060) => {
                self.acknowledged = true;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Répond à l'interaction : callback initial si non acquittée, sinon message de suivi.
    async fn reply(&mut self, data: Value) -> Result<Option<Value>> {
        if !self.acknowledged {
            let path = format!("/interactions/{}/{}/callback", snowflake(&self.id)?, self.token);
            let body = json!({ "type": CALLBACK_CHANNEL_MESSAGE, "data": data });
            match self.app.rest.post(&path, &body, None).await {
                Ok(_) => {
                    self.acknowledged = true;
                    return Ok(None);
                }
                Err(e) if e.code == Some(40060) => {
                    self.acknowledged = true;
                }
                Err(e) => return Err(e),
            }
        }
        self.follow_up(data).await.map(Some)
    }

    async fn reply_text(&mut self, content: &str, ephemeral: bool) -> Result<Option<Value>> {
        self.reply(callback_message(Some(content), None, ephemeral)).await
    }

    async fn follow_up(&self, data: Value) -> Result<Value> {
        let path = format!("/webhooks/{}/{}", snowflake(&self.application_id)?, self.token);
        self.app.rest.post(&path, &data, None).await
    }
}

/// Traite un événement `INTERACTION_CREATE` brut.
pub async fn handle(app: Arc<App>, interaction: Value) {
    let Some(mut ctx) = InteractionCtx::from_raw(app, interaction) else {
        tracing::warn!("Interaction invalide ou incomplète ignorée");
        return;
    };

    let result = match ctx.kind {
        INTERACTION_MESSAGE_COMPONENT => match ctx.data["component_type"].as_u64() {
            Some(COMPONENT_BUTTON) => handle_button(&mut ctx).await,
            Some(COMPONENT_STRING_SELECT) => handle_select_menu(&mut ctx).await,
            _ => Ok(()),
        },
        INTERACTION_MODAL_SUBMIT => handle_modal_submit(&mut ctx).await,
        INTERACTION_APPLICATION_COMMAND => {
            let name = ctx.data["name"].as_str().unwrap_or("?");
            tracing::info!(command = name, user = %ctx.username, "Commande slash reçue");
            Ok(())
        }
        _ => Ok(()),
    };

    if let Err(e) = result {
        tracing::error!(interaction_type = ctx.kind, error = %e, "Erreur traitement interaction");
        if ctx.kind != INTERACTION_AUTOCOMPLETE && !ctx.acknowledged {
            let _ = ctx
                .reply_text("❌ Une erreur est survenue lors du traitement de votre interaction.", true)
                .await;
        }
    }
}

// ============================================================================
// BOUTONS
// ============================================================================

async fn handle_button(ctx: &mut InteractionCtx) -> Result<()> {
    let custom_id = ctx.data["custom_id"].as_str().unwrap_or_default().to_string();
    tracing::info!(custom_id = %custom_id, user = %ctx.username, "Bouton cliqué");

    // Acquittement immédiat pour éviter l'expiration Discord (3s).
    if let Err(e) = ctx.defer_update().await {
        tracing::warn!(custom_id = %custom_id, error = %e, "Échec deferUpdate bouton");
    }

    if custom_id.starts_with("intro_") {
        return handle_intro(ctx, &custom_id, None).await;
    }

    if let Some((poll_id, action)) = parse_poll_custom_id(&custom_id) {
        return handle_poll(ctx, &poll_id, action).await;
    }

    // Recherche dans buttons.json puis persistent-buttons.json (lecture disque fraîche).
    let custom_btn = ctx.app.store.find(CUSTOM_BUTTONS, &custom_id).await?;
    let (button, is_persistent) = match custom_btn {
        Some(b) => (Some(b), false),
        None => (ctx.app.store.find(PERSISTENT_BUTTONS, &custom_id).await?, true),
    };

    if let Some(btn) = button {
        if !is_persistent && is_button_expired(&custom_id, btn["createdAt"].as_str(), Utc::now()) {
            tracing::info!(custom_id = %custom_id, "Bouton expiré (TTL 24h)");
            let cid = custom_id.clone();
            let _ = ctx
                .app
                .store
                .update(CUSTOM_BUTTONS, json!([]), move |list| {
                    if let Some(arr) = list.as_array_mut() {
                        arr.retain(|e| e["id"].as_str() != Some(cid.as_str()));
                    }
                })
                .await;
            let _ = ctx.reply_text("⏰ Ce bouton a expiré (validité 24h).", true).await;
            return Ok(());
        }

        if execute_button(ctx, &btn, &custom_id, is_persistent).await? {
            return Ok(());
        }
    }

    if AUTO_HANDLER_ENABLED {
        let content = auto_button_response(&custom_id, &ctx.username);
        let _ = ctx.reply_text(&content, true).await;
    }
    Ok(())
}

/// Exécute l'action configurée d'un bouton. Retourne `true` si l'interaction a été traitée.
async fn execute_button(
    ctx: &mut InteractionCtx,
    btn: &Value,
    custom_id: &str,
    is_persistent: bool,
) -> Result<bool> {
    let action = &btn["action"];
    let action_type = action["type"].as_str().unwrap_or_default();
    let label = btn["label"].as_str().unwrap_or(custom_id);

    // Structure 1 (custom avec data) ou Structure 2 (embed/message direct ou dans data).
    let action_data = if action_type == "custom" && action["data"].is_object() {
        Some(&action["data"])
    } else if action_type == "embed" || action_type == "message" {
        if action["data"].is_object() && action["embed"].is_null() && action["content"].is_null() {
            Some(&action["data"])
        } else {
            Some(action)
        }
    } else {
        None
    };

    if let Some(data) = action_data {
        if action_type == "embed" || data["embed"].is_object() {
            if let Some(embed_raw) = data["embed"].as_object() {
                let embed = build_action_embed(embed_raw, &ctx.username, None);
                send_button_response(ctx, callback_message(None, Some(vec![embed]), resolve_ephemeral(data)), data)
                    .await?;
                return Ok(true);
            }
        } else if let Some(raw_msg) = data["message"].as_str().or_else(|| data["content"].as_str()) {
            let msg = raw_msg.replace("{user}", &ctx.username);
            send_button_response(ctx, callback_message(Some(&msg), None, resolve_ephemeral(data)), data).await?;
            return Ok(true);
        }
    }

    match action_type {
        "link" | "url" => {
            let url = action["url"]
                .as_str()
                .or_else(|| action["data"]["url"].as_str())
                .or_else(|| action["data"]["value"].as_str());
            match url {
                Some(u) if !u.is_empty() => {
                    let text = if action_type == "url" {
                        let prefix = action["data"]["text"].as_str().unwrap_or("Lien");
                        format!("🔗 {prefix}: {u}")
                    } else {
                        format!("🔗 {u}")
                    };
                    ctx.reply_text(&text, false).await?;
                }
                _ => {
                    ctx.reply_text("❌ Lien non configuré", true).await?;
                }
            }
            Ok(true)
        }
        "role" => {
            let role_id = action["roleId"].as_str().or_else(|| action["data"]["roleId"].as_str());
            let default_mode = if is_persistent { "toggle" } else { "add" };
            let mode = action["mode"]
                .as_str()
                .or_else(|| action["data"]["action"].as_str())
                .unwrap_or(default_mode);
            handle_single_role(ctx, role_id, mode).await?;
            Ok(true)
        }
        "react" => {
            let emoji = action["data"]["emoji"].as_str().or_else(|| action["emoji"].as_str());
            match (emoji, ctx.channel_id.clone(), ctx.message_id.clone()) {
                (Some(e), Some(ch), Some(msg)) if !e.is_empty() => {
                    let path = format!(
                        "/channels/{}/messages/{}/reactions/{}/@me",
                        snowflake(&ch)?,
                        snowflake(&msg)?,
                        encode_reaction_emoji(e)
                    );
                    match ctx.app.rest.put(&path, None, None).await {
                        Ok(_) => {
                            ctx.reply_text(&format!("✅ Réaction {e} ajoutée"), true).await?;
                        }
                        Err(err) => {
                            ctx.reply_text(&format!("❌ Erreur: {err}"), true).await?;
                        }
                    }
                }
                _ => {
                    ctx.reply_text("❌ Réaction non configurée", true).await?;
                }
            }
            Ok(true)
        }
        "delete" => {
            if let (Some(ch), Some(msg)) = (ctx.channel_id.as_deref(), ctx.message_id.as_deref()) {
                ctx.app.delete_message(ch, msg, None).await?;
            }
            Ok(true)
        }
        "refresh" => {
            refresh_message_embed(ctx).await?;
            Ok(true)
        }
        "edit" => {
            let new_content = action["newContent"]
                .as_str()
                .or_else(|| action["data"]["newContent"].as_str());
            let new_embed = action
                .get("newEmbed")
                .filter(|v| v.is_object())
                .or_else(|| action["data"].get("newEmbed").filter(|v| v.is_object()));
            edit_original_message(ctx, new_content, new_embed).await?;
            Ok(true)
        }
        "none" => {
            ctx.reply_text(&format!("✅ Bouton cliqué (action: {label})"), true).await?;
            Ok(true)
        }
        "modal" => {
            ctx.reply_text("📝 Fonctionnalité Modal à implémenter", true).await?;
            Ok(true)
        }
        "custom" => {
            ctx.reply_text(&format!("⚙️ Action personnalisée: {label}"), true).await?;
            Ok(true)
        }
        "command" => {
            if let Some(cmd) = action["data"]["command"].as_str() {
                tracing::info!(command = cmd, custom_id = %custom_id, "Commande personnalisée de bouton");
            }
            Ok(true)
        }
        _ => {
            if js::text(btn, "functionCode").is_some() {
                tracing::warn!(
                    custom_id = %custom_id,
                    "Bouton avec functionCode JS non supporté en Rust"
                );
                ctx.reply_text(
                    "⚠️ Les fonctions JavaScript dynamiques de bouton ne sont pas supportées.",
                    true,
                )
                .await?;
                return Ok(true);
            }
            Ok(false)
        }
    }
}

/// Envoie la réponse d'un bouton (embed ou message), planifie l'auto-suppression et désactive si éphémère.
async fn send_button_response(ctx: &mut InteractionCtx, payload: Value, action_data: &Value) -> Result<()> {
    let final_ephemeral = resolve_ephemeral(action_data);
    let response = ctx.reply(payload).await?;

    // Auto-suppression différée si configurée.
    let auto_delete = action_data["autoDelete"].as_u64().unwrap_or(0);
    let auto_delete_reply = action_data["autoDeleteReply"] != Value::Bool(false);
    if auto_delete > 0 {
        let delay = StdDuration::from_secs(auto_delete);
        if auto_delete_reply && !final_ephemeral {
            if let Some(resp_id) = response.as_ref().and_then(|r| r["id"].as_str()).map(str::to_string) {
                let app = ctx.app.clone();
                let app_id = ctx.application_id.clone();
                let token = ctx.token.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    if let (Ok(aid), Ok(mid)) = (snowflake(&app_id), snowflake(&resp_id)) {
                        let path = format!("/webhooks/{aid}/{token}/messages/{mid}");
                        let _ = app.rest.delete(&path, None).await;
                    }
                });
            }
        } else if !auto_delete_reply
            && let (Some(ch), Some(msg)) = (ctx.channel_id.clone(), ctx.message_id.clone())
        {
            let app = ctx.app.clone();
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                let _ = app.delete_message(&ch, &msg, None).await;
            });
        }
    }

    // Désactiver les boutons du message d'origine uniquement si réponse éphémère (comportement Node).
    if final_ephemeral
        && let (Some(ch), Some(msg)) = (ctx.channel_id.as_deref(), ctx.message_id.as_deref())
        && let Some(disabled) = disable_components(&ctx.message["components"])
    {
        let _ = ctx.app.edit_message(ch, msg, &json!({ "components": disabled }), &[]).await;
    }

    Ok(())
}

// ============================================================================
// MENUS DÉROULANTS
// ============================================================================

async fn handle_select_menu(ctx: &mut InteractionCtx) -> Result<()> {
    let custom_id = ctx.data["custom_id"].as_str().unwrap_or_default().to_string();
    let values: Vec<String> = ctx.data["values"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();

    tracing::info!(custom_id = %custom_id, user = %ctx.username, count = values.len(), "Menu sélectionné");

    if let Err(e) = ctx.defer_update().await {
        tracing::warn!(custom_id = %custom_id, error = %e, "Échec deferUpdate menu");
    }

    if custom_id.starts_with("intro_") {
        return handle_intro(ctx, &custom_id, Some(&values)).await;
    }

    if custom_id.starts_with("pm_")
        && let Some(menu) = ctx.app.store.find(PERSISTENT_MENUS, &custom_id).await?
    {
        execute_persistent_menu(ctx, &menu["action"], &values).await?;
        return Ok(());
    }

    // Recherche dans menus.json par id, customId ou messageId.
    let menus = ctx.app.store.load(CUSTOM_MENUS, json!([])).await?;
    let found = menus.as_array().and_then(|arr| {
        arr.iter()
            .rev()
            .find(|m| {
                m["id"].as_str() == Some(custom_id.as_str())
                    || m["customId"].as_str() == Some(custom_id.as_str())
                    || m["messageId"].as_str() == Some(custom_id.as_str())
            })
            .cloned()
    });

    if let Some(menu) = found {
        if menu["isActive"] == Value::Bool(false) {
            ctx.reply_text("⚠️ Ce menu est désactivé.", true).await?;
            return Ok(());
        }
        execute_custom_menu(ctx, &menu["action"], &values).await?;
        return Ok(());
    }

    if AUTO_HANDLER_ENABLED {
        let content = auto_menu_response(&custom_id, &ctx.username, &values);
        let _ = ctx.reply_text(&content, true).await;
    }
    Ok(())
}

async fn execute_persistent_menu(ctx: &mut InteractionCtx, action: &Value, values: &[String]) -> Result<()> {
    let ephemeral = action["ephemeral"] != Value::Bool(false);
    match action["type"].as_str().unwrap_or_default() {
        "message" => {
            let content = match action["template"].as_str() {
                Some(tpl) => apply_menu_placeholders(tpl, &ctx.username, values),
                None => action["content"].as_str().unwrap_or_default().to_string(),
            };
            ctx.reply_text(&content, ephemeral).await?;
        }
        "embed" => {
            if let Some(embed_raw) = action["embed"].as_object() {
                let embed = build_action_embed(embed_raw, &ctx.username, Some(values));
                ctx.reply(callback_message(None, Some(vec![embed]), ephemeral)).await?;
            }
        }
        "role" => {
            let mode = action["mode"].as_str().unwrap_or("add");
            handle_single_role(ctx, action["roleId"].as_str(), mode).await?;
        }
        "delete" => {
            if let (Some(ch), Some(msg)) = (ctx.channel_id.as_deref(), ctx.message_id.as_deref()) {
                ctx.app.delete_message(ch, msg, None).await?;
            }
        }
        "refresh" => {
            refresh_message_embed(ctx).await?;
        }
        "link" => {
            let url = match action["template"].as_str() {
                Some(tpl) => tpl.replace("{values}", &values.join(",")),
                None => action["url"].as_str().unwrap_or_default().to_string(),
            };
            ctx.reply_text(&format!("🔗 {url}"), false).await?;
        }
        "edit" => {
            let new_embed = action.get("newEmbed").filter(|v| v.is_object());
            edit_original_message(ctx, None, new_embed).await?;
        }
        "custom" => {
            let handler = action["handler"].as_str().unwrap_or("custom");
            let text = format!("⚙️ Action personnalisée: {handler} - Valeurs: {}", values.join(", "));
            ctx.reply_text(&text, true).await?;
        }
        "modal" => {
            ctx.reply_text("📝 Fonctionnalité Modal à implémenter", true).await?;
        }
        other => {
            tracing::warn!(action_type = other, "Type d'action menu persistant inconnu");
        }
    }
    Ok(())
}

async fn execute_custom_menu(ctx: &mut InteractionCtx, action: &Value, values: &[String]) -> Result<()> {
    let data = &action["data"];
    match action["type"].as_str().unwrap_or_default() {
        "message" => {
            if let Some(tpl) = data["template"].as_str() {
                let content = apply_menu_placeholders(tpl, &ctx.username, values);
                ctx.reply_text(&content, false).await?;
            }
        }
        "embed" => {
            if let Some(embed_raw) = data["embed"].as_object() {
                let embed = build_action_embed(embed_raw, &ctx.username, Some(values));
                ctx.reply(callback_message(None, Some(vec![embed]), false)).await?;
            }
        }
        "role" => {
            let (to_add, to_remove) = compute_menu_role_changes(&data["roleMapping"], values);
            apply_role_changes(ctx, &to_add, &to_remove).await?;
        }
        "webhook" => {
            tracing::warn!("Action menu webhook ignorée (envoi HTTP externe désactivé)");
            ctx.reply_text("⚠️ L'action webhook n'est pas activée.", true).await?;
        }
        "custom" => {
            if let Some(cmd) = data["command"].as_str() {
                tracing::info!(command = cmd, "Commande personnalisée de menu");
            }
            ctx.reply_text("⚙️ Action personnalisée exécutée.", true).await?;
        }
        other => {
            tracing::warn!(action_type = other, "Type d'action menu inconnu");
            ctx.reply_text(&format!("❌ Type d'action non supporté: {other}"), true).await?;
        }
    }
    Ok(())
}

// ============================================================================
// MODALS
// ============================================================================

async fn handle_modal_submit(ctx: &mut InteractionCtx) -> Result<()> {
    let custom_id = ctx.data["custom_id"].as_str().unwrap_or_default().to_string();
    let fields = extract_modal_fields(&ctx.data);
    tracing::info!(custom_id = %custom_id, user = %ctx.username, field_count = fields.len(), "Modal soumis");

    if ctx.defer_update().await.is_err() {
        let _ = ctx.reply_text("✅ Formulaire reçu.", true).await;
    }
    Ok(())
}

// ============================================================================
// SONDAGES
// ============================================================================

async fn handle_poll(ctx: &mut InteractionCtx, poll_id: &str, action: PollAction) -> Result<()> {
    let polls = ctx.app.store.load(POLLS_FILE, json!([])).await?;
    let Some(idx) = find_poll_index(&polls, poll_id) else {
        ctx.reply_text("❌ Sondage non trouvé.", true).await?;
        return Ok(());
    };

    if polls[idx]["ended"] == Value::Bool(true) {
        ctx.reply_text("❌ Ce sondage est déjà terminé.", true).await?;
        return Ok(());
    }

    if is_poll_expired(&polls[idx], Utc::now()) {
        let pid = poll_id.to_string();
        let _ = ctx
            .app
            .store
            .update(POLLS_FILE, json!([]), move |list| {
                if let Some(i) = find_poll_index(list, &pid) {
                    list[i]["ended"] = Value::Bool(true);
                }
            })
            .await;
        ctx.reply_text("⏰ Ce sondage est expiré.", true).await?;
        return Ok(());
    }

    match action {
        PollAction::Results => {
            let embed = build_poll_embed(&polls[idx], None);
            ctx.reply(callback_message(None, Some(vec![embed]), true)).await?;
        }
        PollAction::End => {
            let pid = poll_id.to_string();
            let updated = ctx
                .app
                .store
                .update(POLLS_FILE, json!([]), move |list| {
                    let i = find_poll_index(list, &pid)?;
                    list[i]["ended"] = Value::Bool(true);
                    Some(list[i].clone())
                })
                .await?;
            if let Some(poll) = updated {
                let winner = poll_winner(&poll).map(|(t, _)| t);
                let embed = build_poll_embed(&poll, winner.as_deref());
                if let (Some(ch), Some(msg)) = (ctx.channel_id.as_deref(), ctx.message_id.as_deref()) {
                    let mut body = json!({ "embeds": [embed] });
                    if let Some(disabled) = disable_components(&ctx.message["components"]) {
                        body["components"] = disabled;
                    }
                    let _ = ctx.app.edit_message(ch, msg, &body, &[]).await;
                }
            }
        }
        PollAction::Vote(opt_idx) => {
            let pid = poll_id.to_string();
            let res: std::result::Result<Value, String> = ctx
                .app
                .store
                .update(POLLS_FILE, json!([]), move |list| {
                    let Some(i) = find_poll_index(list, &pid) else {
                        return Err("❌ Sondage non trouvé.".into());
                    };
                    apply_poll_vote(&mut list[i], opt_idx).map(|()| list[i].clone())
                })
                .await?;
            match res {
                Ok(poll) => {
                    let embed = build_poll_embed(&poll, None);
                    if let (Some(ch), Some(msg)) = (ctx.channel_id.as_deref(), ctx.message_id.as_deref()) {
                        let _ = ctx.app.edit_message(ch, msg, &json!({ "embeds": [embed] }), &[]).await;
                    }
                    ctx.reply_text("✅ Vote enregistré !", true).await?;
                }
                Err(msg) => {
                    ctx.reply_text(&msg, true).await?;
                }
            }
        }
    }
    Ok(())
}

// ============================================================================
// QUESTIONNAIRE D'INTRODUCTION (`intro_*`)
// ============================================================================

struct IntroOption {
    label: &'static str,
    value: &'static str,
    emoji: &'static str,
    style: u64,
}

struct IntroQuestion {
    id: &'static str,
    text: &'static str,
    is_menu: bool,
    placeholder: &'static str,
    options: &'static [IntroOption],
}

const INTRO_QUESTIONS: &[IntroQuestion] = &[
    IntroQuestion {
        id: "source",
        text: "👋 Bienvenue ! Pour commencer, comment as-tu découvert ce serveur ?",
        is_menu: true,
        placeholder: "Sélectionne une option...",
        options: &[
            IntroOption { label: "Twitter / X", value: "twitter", emoji: "🐦", style: 1 },
            IntroOption { label: "Invitation d'un ami", value: "friend", emoji: "👥", style: 1 },
            IntroOption { label: "Recherche GitHub/Web", value: "search", emoji: "🔍", style: 1 },
            IntroOption { label: "Autre", value: "other", emoji: "✨", style: 1 },
        ],
    },
    IntroQuestion {
        id: "goal",
        text: "Quel est ton objectif principal ici ?",
        is_menu: false,
        placeholder: "",
        options: &[
            IntroOption { label: "Apprendre / Code", value: "learn", emoji: "📚", style: 1 },
            IntroOption { label: "Partager mes projets", value: "share", emoji: "🚀", style: 3 },
            IntroOption { label: "Discuter / Networking", value: "chat", emoji: "💬", style: 2 },
        ],
    },
    IntroQuestion {
        id: "rules",
        text: "Dernière étape : Accepte-tu la charte de bienveillance et de respect ?",
        is_menu: false,
        placeholder: "",
        options: &[IntroOption { label: "J'accepte la charte", value: "accept", emoji: "✅", style: 3 }],
    },
];

async fn handle_intro(ctx: &mut InteractionCtx, custom_id: &str, values: Option<&[String]>) -> Result<()> {
    let Some(channel_id) = ctx.channel_id.clone() else {
        return Ok(());
    };
    let user_id = ctx.user_id.clone();

    if custom_id == "intro_start" {
        let state = json!({
            "userId": user_id,
            "username": ctx.username,
            "currentStep": 0,
            "answers": {},
            "completed": false,
            "startedAt": js::iso_now(),
        });
        upsert_intro_state(&ctx.app, state.clone()).await?;
        send_intro_question(&ctx.app, &channel_id, &state).await?;
        return Ok(());
    }

    let states = ctx.app.store.load(INTRO_FILE, json!([])).await?;
    let mut state = match states
        .as_array()
        .and_then(|arr| arr.iter().rev().find(|s| s["userId"].as_str() == Some(user_id.as_str())))
        .cloned()
    {
        Some(s) => s,
        None => {
            let payload = json!({
                "content": format!("⚠️ <@{user_id}> Je ne trouve pas ta session. Clique sur 'Commencer' !")
            });
            if let Ok(msg) = ctx.app.send_message(&channel_id, &payload, &[]).await
                && let Some(mid) = msg["id"].as_str().map(str::to_string)
            {
                let app = ctx.app.clone();
                let ch = channel_id.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(StdDuration::from_secs(5)).await;
                    let _ = app.delete_message(&ch, &mid, None).await;
                });
            }
            return Ok(());
        }
    };

    let step = state["currentStep"].as_u64().unwrap_or(0) as usize;
    let Some(current_q) = INTRO_QUESTIONS.get(step) else {
        return Ok(());
    };

    let answer = values
        .and_then(|v| v.first().map(String::as_str))
        .or_else(|| custom_id.rsplit('_').next());

    if let Some(ans) = answer {
        if !state["answers"].is_object() {
            state["answers"] = json!({});
        }
        state["answers"][current_q.id] = json!(ans);
        let next_step = step + 1;
        state["currentStep"] = json!(next_step);
        upsert_intro_state(&ctx.app, state.clone()).await?;

        if let Some(msg_id) = ctx.message_id.as_deref() {
            let _ = ctx.app.delete_message(&channel_id, msg_id, None).await;
        }

        if next_step >= INTRO_QUESTIONS.len() {
            state["completed"] = Value::Bool(true);
            state["completedAt"] = json!(js::iso_now());
            upsert_intro_state(&ctx.app, state.clone()).await?;
            let payload = build_intro_finish_payload(&state);
            ctx.app.send_message(&channel_id, &payload, &[]).await?;
        } else {
            send_intro_question(&ctx.app, &channel_id, &state).await?;
        }
    }
    Ok(())
}

async fn upsert_intro_state(app: &App, state: Value) -> Result<()> {
    let uid = state["userId"].as_str().unwrap_or_default().to_string();
    app.store
        .update(INTRO_FILE, json!([]), move |data| {
            if !data.is_array() {
                *data = json!([]);
            }
            if let Some(list) = data.as_array_mut() {
                match list.iter_mut().find(|e| e["userId"].as_str() == Some(uid.as_str())) {
                    Some(slot) => *slot = state,
                    None => list.push(state),
                }
            }
        })
        .await
}

async fn send_intro_question(app: &App, channel_id: &str, state: &Value) -> Result<()> {
    let step = state["currentStep"].as_u64().unwrap_or(0) as usize;
    let Some(payload) = build_intro_question_payload(state, step) else {
        return Ok(());
    };
    app.send_message(channel_id, &payload, &[]).await?;
    Ok(())
}

fn build_intro_question_payload(state: &Value, step: usize) -> Option<Value> {
    let q = INTRO_QUESTIONS.get(step)?;
    let total = INTRO_QUESTIONS.len();
    let progress = ((step as f64 / total as f64) * 100.0).round() as u64;
    let username = state["username"].as_str().unwrap_or_default();
    let user_id = state["userId"].as_str().unwrap_or_default();

    let embed = json!({
        "title": format!("Questionnaire d'Introduction ({}/{total})", step + 1),
        "description": format!("{}\n\n*Progression : {progress}%*", q.text),
        "color": 0x0099ff,
        "footer": { "text": format!("Pour: {username}") }
    });

    let row = if q.is_menu {
        let opts: Vec<Value> = q
            .options
            .iter()
            .map(|o| {
                json!({
                    "label": o.label,
                    "value": o.value,
                    "emoji": { "name": o.emoji }
                })
            })
            .collect();
        json!({
            "type": 1,
            "components": [{
                "type": COMPONENT_STRING_SELECT,
                "custom_id": "intro_ans_menu",
                "placeholder": q.placeholder,
                "options": opts
            }]
        })
    } else {
        let btns: Vec<Value> = q
            .options
            .iter()
            .map(|o| {
                json!({
                    "type": COMPONENT_BUTTON,
                    "custom_id": format!("intro_ans_{}", o.value),
                    "label": o.label,
                    "style": o.style,
                    "emoji": { "name": o.emoji }
                })
            })
            .collect();
        json!({ "type": 1, "components": btns })
    };

    Some(json!({
        "content": format!("<@{user_id}>"),
        "embeds": [embed],
        "components": [row]
    }))
}

fn build_intro_finish_payload(state: &Value) -> Value {
    let user_id = state["userId"].as_str().unwrap_or_default();
    let goal = state["answers"]["goal"].as_str().unwrap_or("N/A");
    let source = state["answers"]["source"].as_str().unwrap_or("N/A");
    json!({
        "content": format!("<@{user_id}>"),
        "embeds": [{
            "title": "🎉 Bienvenue parmi nous !",
            "description": format!(
                "Merci <@{user_id}> d'avoir complété l'introduction.\nTu as maintenant accès au serveur."
            ),
            "color": 0x00ff00,
            "fields": [
                { "name": "Objectif", "value": goal, "inline": true },
                { "name": "Source", "value": source, "inline": true },
                { "name": "Statut", "value": "✅ Membre vérifié", "inline": false }
            ]
        }]
    })
}

// ============================================================================
// ACTIONS REST PARTAGÉES (RÔLES, REFRESH, EDIT)
// ============================================================================

async fn handle_single_role(ctx: &mut InteractionCtx, role_id: Option<&str>, mode: &str) -> Result<()> {
    let Some(rid) = role_id.filter(|r| !r.is_empty()) else {
        ctx.reply_text("❌ Rôle non configuré", true).await?;
        return Ok(());
    };
    let (to_add, to_remove) = compute_single_role_change(rid, mode, &ctx.member_roles);
    apply_role_changes(ctx, &to_add, &to_remove).await
}

async fn apply_role_changes(ctx: &mut InteractionCtx, to_add: &[String], to_remove: &[String]) -> Result<()> {
    let Some(guild_id) = ctx.guild_id.as_deref() else {
        ctx.reply_text("❌ Action de rôle disponible uniquement sur un serveur.", true).await?;
        return Ok(());
    };
    let gid = snowflake(guild_id)?;
    let uid = snowflake(&ctx.user_id)?;

    let mut added = 0usize;
    let mut removed = 0usize;
    for rid in to_add {
        let path = format!("/guilds/{gid}/members/{uid}/roles/{}", snowflake(rid)?);
        ctx.app.rest.put(&path, None, None).await?;
        added += 1;
    }
    for rid in to_remove {
        let path = format!("/guilds/{gid}/members/{uid}/roles/{}", snowflake(rid)?);
        ctx.app.rest.delete(&path, None).await?;
        removed += 1;
    }

    let summary = match (added, removed) {
        (a, 0) if a > 0 => format!("✅ Rôle(s) ajouté(s) ({a})."),
        (0, r) if r > 0 => format!("✅ Rôle(s) retiré(s) ({r})."),
        (a, r) if a > 0 && r > 0 => format!("✅ Rôles mis à jour (+{a} / -{r})."),
        _ => "ℹ️ Aucun changement de rôle.".to_string(),
    };
    ctx.reply_text(&summary, true).await?;
    Ok(())
}

async fn refresh_message_embed(ctx: &mut InteractionCtx) -> Result<()> {
    let (Some(ch), Some(msg)) = (ctx.channel_id.as_deref(), ctx.message_id.as_deref()) else {
        return Ok(());
    };
    let Some(mut embed) = ctx.message["embeds"].as_array().and_then(|a| a.first()).cloned() else {
        ctx.reply_text("❌ Impossible de rafraîchir: embed non trouvé", true).await?;
        return Ok(());
    };
    embed["timestamp"] = json!(js::iso_now());
    ctx.app.edit_message(ch, msg, &json!({ "embeds": [embed] }), &[]).await?;
    Ok(())
}

async fn edit_original_message(
    ctx: &mut InteractionCtx,
    new_content: Option<&str>,
    new_embed: Option<&Value>,
) -> Result<()> {
    let (Some(ch), Some(msg)) = (ctx.channel_id.as_deref(), ctx.message_id.as_deref()) else {
        return Ok(());
    };
    let mut payload = Map::new();
    if let Some(c) = new_content {
        payload.insert("content".into(), json!(c));
    }
    if let Some(e) = new_embed {
        payload.insert("embeds".into(), json!([e]));
    }
    if !payload.is_empty() {
        ctx.app.edit_message(ch, msg, &Value::Object(payload), &[]).await?;
    }
    Ok(())
}

// ============================================================================
// LOGIQUE PURE (TESTABLE UNITAIREMENT)
// ============================================================================

#[derive(Debug, PartialEq, Eq)]
enum PollAction {
    Vote(usize),
    End,
    Results,
}

fn parse_poll_custom_id(custom_id: &str) -> Option<(String, PollAction)> {
    if !custom_id.contains("_option_") && !custom_id.starts_with("poll_") {
        return None;
    }
    if let Some((poll_id, rest)) = custom_id.split_once("_option_")
        && !rest.contains("_option_")
    {
        let action = parse_poll_action(rest)?;
        return Some((poll_id.to_string(), action));
    }
    if custom_id.starts_with("poll_")
        && let Some(pos) = custom_id.rfind('_')
        && pos > 4
    {
        let poll_id = &custom_id[..pos];
        let action = parse_poll_action(&custom_id[pos + 1..])?;
        return Some((poll_id.to_string(), action));
    }
    None
}

fn parse_poll_action(raw: &str) -> Option<PollAction> {
    match raw {
        "end" => Some(PollAction::End),
        "results" => Some(PollAction::Results),
        other => other.parse::<usize>().ok().map(PollAction::Vote),
    }
}

fn find_poll_index(polls: &Value, poll_id: &str) -> Option<usize> {
    let arr = polls.as_array()?;
    let prefixed = format!("poll_{poll_id}");
    let stripped = poll_id.strip_prefix("poll_");
    arr.iter().rposition(|p| {
        let id = p["id"].as_str();
        let mid = p["messageId"].as_str();
        id == Some(poll_id)
            || id == Some(prefixed.as_str())
            || stripped.is_some_and(|s| id == Some(s))
            || mid == Some(poll_id)
    })
}

fn is_poll_expired(poll: &Value, now: DateTime<Utc>) -> bool {
    poll["endTime"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .is_some_and(|end| now > end.with_timezone(&Utc))
}

fn apply_poll_vote(poll: &mut Value, option_index: usize) -> std::result::Result<(), String> {
    let Some(options) = poll["options"].as_array_mut() else {
        return Err("❌ Options de sondage invalides.".into());
    };
    if option_index >= options.len() {
        return Err("❌ Option de sondage invalide.".into());
    }
    let votes = options[option_index]["votes"].as_u64().unwrap_or(0) + 1;
    options[option_index]["votes"] = json!(votes);
    let total = poll["totalVotes"].as_u64().unwrap_or(0) + 1;
    poll["totalVotes"] = json!(total);

    if let Some(options) = poll["options"].as_array_mut() {
        for opt in options {
            let v = opt["votes"].as_u64().unwrap_or(0);
            let pct = if total > 0 { (v as f64 / total as f64) * 100.0 } else { 0.0 };
            opt["percentage"] = json!(pct);
        }
    }
    Ok(())
}

fn poll_winner(poll: &Value) -> Option<(String, u64)> {
    let options = poll["options"].as_array()?;
    let mut best: Option<(&Value, u64)> = None;
    for opt in options {
        let votes = opt["votes"].as_u64().unwrap_or(0);
        // Même tie-break que Node `prev.votes > current.votes ? prev : current`.
        if best.is_none_or(|(_, bv)| bv <= votes) {
            best = Some((opt, votes));
        }
    }
    best.map(|(opt, votes)| (opt["text"].as_str().unwrap_or_default().to_string(), votes))
}

fn build_poll_embed(poll: &Value, winner: Option<&str>) -> Value {
    let question = poll["question"].as_str().unwrap_or("Sondage");
    let total = poll["totalVotes"].as_u64().unwrap_or(0);
    let ended = poll["ended"] == Value::Bool(true);

    let mut lines = Vec::new();
    if let Some(options) = poll["options"].as_array() {
        for (i, opt) in options.iter().enumerate() {
            let text = opt["text"].as_str().unwrap_or_default();
            let votes = opt["votes"].as_u64().unwrap_or(0);
            let pct = opt["percentage"].as_f64().unwrap_or(0.0);
            lines.push(format!("**{}.** {text} — {votes} vote(s) ({pct:.1}%)", i + 1));
        }
    }
    if let Some(w) = winner {
        lines.push(format!("\n🏆 **Gagnant :** {w}"));
    }

    json!({
        "title": if ended { format!("🏁 {question}") } else { format!("📊 {question}") },
        "description": lines.join("\n"),
        "color": if ended { 0x99aab5 } else { 0x5865f2 },
        "footer": { "text": format!("Total : {total} vote(s)") }
    })
}

fn extract_user(raw: &Value) -> (String, String) {
    let user = if raw["member"]["user"].is_object() { &raw["member"]["user"] } else { &raw["user"] };
    (
        user["id"].as_str().unwrap_or_default().to_string(),
        user["username"].as_str().unwrap_or("inconnu").to_string(),
    )
}

fn extract_modal_fields(data: &Value) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    for row in data["components"].as_array().into_iter().flatten() {
        for comp in row["components"].as_array().into_iter().flatten() {
            if let Some(cid) = comp["custom_id"].as_str() {
                fields.insert(cid.to_string(), comp["value"].as_str().unwrap_or_default().to_string());
            }
        }
    }
    fields
}

fn callback_message(content: Option<&str>, embeds: Option<Vec<Value>>, ephemeral: bool) -> Value {
    let mut map = Map::new();
    if let Some(c) = content {
        map.insert("content".into(), json!(c));
    }
    if let Some(e) = embeds {
        map.insert("embeds".into(), Value::Array(e));
    }
    if ephemeral {
        map.insert("flags".into(), json!(EPHEMERAL));
    }
    Value::Object(map)
}

fn resolve_ephemeral(action_data: &Value) -> bool {
    let is_ephemeral = action_data["ephemeral"] != Value::Bool(false);
    match action_data["visibility"].as_str() {
        Some("author") => true,
        Some(_) => false,
        None => is_ephemeral,
    }
}

fn parse_color(v: &Value, default: u32) -> u32 {
    if let Some(n) = v.as_u64() {
        return n as u32;
    }
    if let Some(s) = v.as_str() {
        let hex = s.trim().trim_start_matches('#').trim_start_matches("0x");
        if let Ok(n) = u32::from_str_radix(hex, 16) {
            return n;
        }
    }
    default
}

fn build_action_embed(raw: &Map<String, Value>, username: &str, values: Option<&[String]>) -> Value {
    let replace = |s: &str| match values {
        Some(vals) => apply_menu_placeholders(s, username, vals),
        None => s.replace("{user}", username),
    };
    let title = raw
        .get("title")
        .and_then(Value::as_str)
        .map(replace)
        .unwrap_or_else(|| "Réponse".to_string());
    let description = raw
        .get("description")
        .and_then(Value::as_str)
        .map(replace)
        .unwrap_or_default();
    let color = raw.get("color").map_or(0x00ff00, |c| parse_color(c, 0x00ff00));

    let mut out = Map::new();
    out.insert("title".into(), json!(title));
    out.insert("description".into(), json!(description));
    out.insert("color".into(), json!(color));
    if raw.get("timestamp") != Some(&Value::Bool(false)) {
        out.insert("timestamp".into(), json!(js::iso_now()));
    }
    Value::Object(out)
}

fn disable_components(components: &Value) -> Option<Value> {
    let rows = components.as_array()?;
    if rows.is_empty() {
        return None;
    }
    let disabled_rows: Vec<Value> = rows
        .iter()
        .map(|row| {
            let mut r = row.clone();
            if let Some(items) = r["components"].as_array_mut() {
                for item in items {
                    if let Some(obj) = item.as_object_mut() {
                        obj.insert("disabled".into(), Value::Bool(true));
                    }
                }
            }
            r
        })
        .collect();
    Some(Value::Array(disabled_rows))
}

fn is_button_expired(custom_id: &str, created_at: Option<&str>, now: DateTime<Utc>) -> bool {
    // Seuls les boutons embedv2_ expirent après 24h (les custom_id personnalisés et pb_ jamais).
    if !custom_id.starts_with("embedv2_") {
        return false;
    }
    let Some(ts) = created_at.and_then(|s| DateTime::parse_from_rfc3339(s).ok()) else {
        return false;
    };
    now.signed_duration_since(ts.with_timezone(&Utc)) > Duration::hours(24)
}

fn apply_menu_placeholders(template: &str, username: &str, values: &[String]) -> String {
    let mut out = template.to_string();
    for (i, val) in values.iter().enumerate() {
        out = out.replace(&format!("{{selection{}}}", i + 1), val);
    }
    let joined = values.join(", ");
    out.replace("{user}", username)
        .replace("{all}", &joined)
        .replace("{values}", &joined)
}

fn compute_single_role_change(role_id: &str, mode: &str, current_roles: &[String]) -> (Vec<String>, Vec<String>) {
    match mode {
        "remove" => (Vec::new(), vec![role_id.to_string()]),
        "toggle" => {
            if current_roles.iter().any(|r| r == role_id) {
                (Vec::new(), vec![role_id.to_string()])
            } else {
                (vec![role_id.to_string()], Vec::new())
            }
        }
        _ => (vec![role_id.to_string()], Vec::new()),
    }
}

fn compute_menu_role_changes(role_mapping: &Value, values: &[String]) -> (Vec<String>, Vec<String>) {
    let mut to_add = Vec::new();
    let mut to_remove = Vec::new();
    let Some(map) = role_mapping.as_object() else {
        return (to_add, to_remove);
    };
    for val in values {
        if let Some(entry) = map.get(val)
            && let Some(rid) = entry["roleId"].as_str().filter(|s| !s.is_empty())
        {
            match entry["action"].as_str() {
                Some("add") => to_add.push(rid.to_string()),
                Some("remove") => to_remove.push(rid.to_string()),
                _ => {}
            }
        }
    }
    (to_add, to_remove)
}

fn encode_reaction_emoji(emoji: &str) -> String {
    let trimmed = emoji.trim();
    if let Some(inner) = trimmed.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
        let stripped = inner.strip_prefix("a:").or_else(|| inner.strip_prefix(':')).unwrap_or(inner);
        return stripped.to_string();
    }
    utf8_percent_encode(trimmed, NON_ALPHANUMERIC).to_string()
}

fn auto_button_response(custom_id: &str, username: &str) -> String {
    if custom_id.starts_with("embedv2_") {
        format!(
            "✅ **Bouton embed cliqué !**\n\n🔘 ID: `{custom_id}`\n👤 Par: **{username}**\n\n💡 Ce bouton fait partie d'un embed créé avec l'outil `creer_embed`. Pour ajouter une action personnalisée, utilisez `enregistrer_fonction_bouton`."
        )
    } else if custom_id.starts_with("pb_") {
        format!(
            "✅ **Bouton persistant cliqué !**\n\n🔘 ID: `{custom_id}`\n👤 Par: **{username}**\n\n💾 Ce bouton est persistant et sauvegardé."
        )
    } else {
        format!(
            "✅ **Bouton cliqué !**\n\n🔘 ID: `{custom_id}`\n👤 Par: **{username}**\n\n> Pour ajouter une action personnalisée, utilisez `enregistrer_fonction_bouton`"
        )
    }
}

fn auto_menu_response(custom_id: &str, username: &str, values: &[String]) -> String {
    let choices = values.iter().map(|v| format!("`{v}`")).collect::<Vec<_>>().join(", ");
    format!(
        "✅ **Menu sélectionné !**\n\n📋 ID: `{custom_id}`\n👤 Par: **{username}**\n🎯 Choix: {choices}\n\n> Pour ajouter une action personnalisée, utilisez `enregistrer_fonction_bouton`"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing_poll_custom_id() {
        assert_eq!(parse_poll_custom_id("poll_123_option_0"), Some(("poll_123".into(), PollAction::Vote(0))));
        assert_eq!(parse_poll_custom_id("abc_option_2"), Some(("abc".into(), PollAction::Vote(2))));
        assert_eq!(parse_poll_custom_id("poll_123_end"), Some(("poll_123".into(), PollAction::End)));
        assert_eq!(parse_poll_custom_id("poll_123_results"), Some(("poll_123".into(), PollAction::Results)));
        assert_eq!(parse_poll_custom_id("pb_mon_bouton"), None);
        assert_eq!(parse_poll_custom_id("poll_"), None);
        assert_eq!(parse_poll_custom_id("poll_123_invalid"), None);
    }

    #[test]
    fn votes_et_gagnant_sondage() {
        let mut poll = json!({
            "id": "poll_1",
            "question": "Langage ?",
            "options": [
                { "text": "Rust", "votes": 0, "percentage": 0.0 },
                { "text": "TS", "votes": 0, "percentage": 0.0 }
            ],
            "totalVotes": 0,
            "ended": false
        });
        assert!(apply_poll_vote(&mut poll, 0).is_ok());
        assert!(apply_poll_vote(&mut poll, 0).is_ok());
        assert!(apply_poll_vote(&mut poll, 1).is_ok());
        assert!(apply_poll_vote(&mut poll, 5).is_err());

        assert_eq!(poll["totalVotes"], 3);
        assert_eq!(poll["options"][0]["votes"], 2);
        assert!((poll["options"][0]["percentage"].as_f64().unwrap() - 66.6666).abs() < 0.01);
        assert_eq!(poll_winner(&poll), Some(("Rust".into(), 2)));

        let embed = build_poll_embed(&poll, Some("Rust"));
        assert!(embed["description"].as_str().unwrap().contains("🏆 **Gagnant :** Rust"));
    }

    #[test]
    fn calcul_roles_bouton_et_menu() {
        let current = vec!["111".to_string(), "222".to_string()];
        assert_eq!(compute_single_role_change("111", "toggle", &current), (vec![], vec!["111".into()]));
        assert_eq!(compute_single_role_change("333", "toggle", &current), (vec!["333".into()], vec![]));
        assert_eq!(compute_single_role_change("333", "add", &current), (vec!["333".into()], vec![]));
        assert_eq!(compute_single_role_change("111", "remove", &current), (vec![], vec!["111".into()]));

        let mapping = json!({
            "dev": { "action": "add", "roleId": "10" },
            "guest": { "action": "remove", "roleId": "20" }
        });
        let vals = vec!["dev".into(), "guest".into(), "unknown".into()];
        assert_eq!(compute_menu_role_changes(&mapping, &vals), (vec!["10".into()], vec!["20".into()]));
    }

    #[test]
    fn reponses_interaction_et_placeholders() {
        let ephem = callback_message(Some("ok"), None, true);
        assert_eq!(ephem, json!({ "content": "ok", "flags": 64 }));
        let pub_msg = callback_message(Some("salut"), None, false);
        assert_eq!(pub_msg, json!({ "content": "salut" }));

        assert!(resolve_ephemeral(&json!({})));
        assert!(!resolve_ephemeral(&json!({ "ephemeral": false })));
        assert!(resolve_ephemeral(&json!({ "ephemeral": false, "visibility": "author" })));
        assert!(!resolve_ephemeral(&json!({ "ephemeral": true, "visibility": "all" })));

        let tpl = "Salut {user}, choix: {selection1} & {selection2} ({all})";
        let rendered = apply_menu_placeholders(tpl, "Alice", &["A".into(), "B".into()]);
        assert_eq!(rendered, "Salut Alice, choix: A & B (A, B)");
    }

    #[test]
    fn expiration_boutons_et_desactivation() {
        let now = DateTime::parse_from_rfc3339("2026-01-02T12:00:00Z").unwrap().with_timezone(&Utc);
        assert!(is_button_expired("embedv2_abc_custom_1", Some("2026-01-01T11:00:00Z"), now));
        assert!(!is_button_expired("embedv2_abc_custom_1", Some("2026-01-02T00:00:00Z"), now));
        assert!(!is_button_expired("pb_1", Some("2020-01-01T00:00:00Z"), now));
        assert!(!is_button_expired("mon_bouton", Some("2020-01-01T00:00:00Z"), now));

        let rows = json!([{ "type": 1, "components": [{ "type": 2, "custom_id": "a", "style": 1 }] }]);
        let disabled = disable_components(&rows).unwrap();
        assert_eq!(disabled[0]["components"][0]["disabled"], Value::Bool(true));
    }

    #[test]
    fn extraction_modal_et_emoji() {
        let modal = json!({
            "custom_id": "feedback",
            "components": [
                { "type": 1, "components": [{ "type": 4, "custom_id": "nom", "value": "Alice" }] },
                { "type": 1, "components": [{ "type": 4, "custom_id": "msg", "value": "Bravo" }] }
            ]
        });
        let fields = extract_modal_fields(&modal);
        assert_eq!(fields.get("nom").map(String::as_str), Some("Alice"));
        assert_eq!(fields.get("msg").map(String::as_str), Some("Bravo"));

        assert_eq!(encode_reaction_emoji("<:rust:12345>"), "rust:12345");
        assert_eq!(encode_reaction_emoji("<a:spin:999>"), "spin:999");
        assert_eq!(encode_reaction_emoji("👍"), "%F0%9F%91%8D");
    }

    #[test]
    fn reponses_auto_handler_identiques_node() {
        assert_eq!(
            auto_button_response("custom_1", "Bob"),
            "✅ **Bouton cliqué !**\n\n🔘 ID: `custom_1`\n👤 Par: **Bob**\n\n> Pour ajouter une action personnalisée, utilisez `enregistrer_fonction_bouton`"
        );
        assert_eq!(
            auto_menu_response("menu_1", "Bob", &["a".into(), "b".into()]),
            "✅ **Menu sélectionné !**\n\n📋 ID: `menu_1`\n👤 Par: **Bob**\n🎯 Choix: `a`, `b`\n\n> Pour ajouter une action personnalisée, utilisez `enregistrer_fonction_bouton`"
        );
    }
}
