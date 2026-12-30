//! Outil MCP `gestion_webhooks` : lister, créer, envoyer, modifier, supprimer des webhooks.

use crate::{App, Result, app::snowflake, js};
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub async fn run(app: &Arc<App>, args: &Value) -> Result<String> {
    match run_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [gestion_webhooks] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

async fn resolve_guild(app: &Arc<App>, args: &Value) -> Result<Option<String>> {
    if let Some(id) = js::text(args, "guildId") {
        return Ok(Some(snowflake(id)?.to_string()));
    }
    match app.first_guild_id().await? {
        Some(id) => Ok(Some(snowflake(&id)?.to_string())),
        None => Ok(None),
    }
}

async fn run_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let reason = js::text(args, "reason");

    match args["action"].as_str().unwrap_or_default() {
        "lister" => {
            let path = if let Some(channel_id) = js::text(args, "channelId") {
                format!("/channels/{}/webhooks", snowflake(channel_id)?)
            } else {
                let Some(gid) = resolve_guild(app, args).await? else {
                    return Ok("❌ Aucun serveur".into());
                };
                format!("/guilds/{gid}/webhooks")
            };
            let data = app.rest.get(&path).await?;
            let list = data.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_webhooks(list))
        }
        "creer" => {
            let (Some(channel_id), Some(name)) = (js::text(args, "channelId"), js::text(args, "name")) else {
                return Ok("❌ channelId + name requis pour creer".into());
            };
            let cid = snowflake(channel_id)?;
            let wh = app.rest.post(&format!("/channels/{cid}/webhooks"), &json!({ "name": name }), reason).await?;
            Ok(format_webhook_created(&wh))
        }
        "envoyer" => {
            let Some(webhook_id) = js::text(args, "webhookId") else {
                return Ok("❌ webhookId requis pour envoyer".into());
            };
            let wid = snowflake(webhook_id)?;
            let payload = match build_webhook_message_payload(args) {
                Ok(p) => p,
                Err(msg) => return Ok(msg),
            };
            let wh = match app.rest.get(&format!("/webhooks/{wid}")).await {
                Ok(v) => v,
                Err(e) if e.is_not_found() => return Ok(format!("❌ Webhook {wid} introuvable")),
                Err(e) => return Err(e),
            };
            let Some(token) = wh["token"].as_str().filter(|t| is_safe_token(t)) else {
                return Ok("❌ Jeton du webhook indisponible".into());
            };
            // Le jeton reste uniquement en mémoire pour l'appel REST et n'est jamais journalisé.
            let path = format!("/webhooks/{wid}/{token}?wait=true");
            let msg = app.rest.post(&path, &payload, None).await?;
            let mid = msg["id"].as_str().unwrap_or_default();
            Ok(format!("✅ Message envoyé via webhook {wid} | Message ID: {mid}"))
        }
        "modifier" => {
            let Some(webhook_id) = js::text(args, "webhookId") else {
                return Ok("❌ webhookId requis pour modifier".into());
            };
            let wid = snowflake(webhook_id)?;
            let payload = build_webhook_edit_payload(args)?;
            if payload.as_object().is_none_or(Map::is_empty) {
                return Ok("❌ Aucun champ à modifier".into());
            }
            match app.rest.patch(&format!("/webhooks/{wid}"), &payload, reason).await {
                Ok(wh) => {
                    let name = wh["name"].as_str().unwrap_or("?");
                    let ch = wh["channel_id"].as_str().unwrap_or("?");
                    Ok(format!("✅ Webhook **{name}** (`{wid}`) modifié | Canal: `{ch}`"))
                }
                Err(e) if e.is_not_found() => Ok(format!("❌ Webhook {wid} introuvable")),
                Err(e) => Err(e),
            }
        }
        "supprimer" => {
            let Some(webhook_id) = js::text(args, "webhookId") else {
                return Ok("❌ webhookId requis pour supprimer".into());
            };
            let wid = snowflake(webhook_id)?;
            match app.rest.delete(&format!("/webhooks/{wid}"), reason).await {
                Ok(_) => Ok(format!("✅ Webhook {wid} supprimé")),
                Err(e) if e.is_not_found() => Ok(format!("❌ Webhook {wid} introuvable")),
                Err(e) => Err(e),
            }
        }
        _ => Ok("❌ Action inconnue (lister, creer, envoyer, modifier, supprimer)".into()),
    }
}

fn is_safe_token(token: &str) -> bool {
    !token.is_empty() && !token.bytes().any(|b| matches!(b, b'/' | b'?' | b'#' | b'\\' | b' ' | b'\r' | b'\n'))
}

fn build_webhook_message_payload(args: &Value) -> std::result::Result<Value, String> {
    let mut body = Map::new();
    let has_content = if let Some(content) = js::text(args, "content") {
        body.insert("content".into(), json!(content));
        true
    } else {
        false
    };
    if let Some(username) = js::text(args, "username") {
        body.insert("username".into(), json!(username));
    }
    if let Some(avatar_url) = js::text(args, "avatarUrl").or_else(|| js::text(args, "avatar_url")) {
        body.insert("avatar_url".into(), json!(avatar_url));
    }
    let has_embeds = if let Some(embeds) = args.get("embeds").and_then(Value::as_array) {
        if !embeds.is_empty() {
            body.insert("embeds".into(), Value::Array(embeds.clone()));
            true
        } else {
            false
        }
    } else {
        false
    };
    if !has_content && !has_embeds {
        return Err("❌ content ou embeds requis pour envoyer".into());
    }
    Ok(Value::Object(body))
}

fn build_webhook_edit_payload(args: &Value) -> Result<Value> {
    let mut body = Map::new();
    if let Some(name) = js::text(args, "name").or_else(|| js::text(args, "newName")) {
        body.insert("name".into(), json!(name));
    }
    if let Some(cid) = js::text(args, "channelId").or_else(|| js::text(args, "channel_id")) {
        body.insert("channel_id".into(), json!(snowflake(cid)?));
    }
    Ok(Value::Object(body))
}

/// Formate la liste des webhooks sans jamais exposer `token` ni `url`.
fn format_webhooks(list: &[Value]) -> String {
    if list.is_empty() {
        return "🪝 Aucun webhook trouvé".into();
    }
    let mut lines = vec![format!("🪝 **Webhooks** ({}) :", list.len())];
    for wh in list {
        let id = wh["id"].as_str().unwrap_or("?");
        let name = wh["name"].as_str().unwrap_or("sans-nom");
        let channel_id = wh["channel_id"].as_str().unwrap_or("?");
        lines.push(format!("• **{name}** (`{id}`) | Canal: `{channel_id}`"));
    }
    lines.join("\n")
}

/// Formate le retour de création sans jamais exposer `token` ni `url`.
fn format_webhook_created(wh: &Value) -> String {
    let id = wh["id"].as_str().unwrap_or("?");
    let name = wh["name"].as_str().unwrap_or("sans-nom");
    let channel_id = wh["channel_id"].as_str().unwrap_or("?");
    format!("✅ Webhook **{name}** créé (ID: `{id}`, Canal: `{channel_id}`)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liste_et_creation_ne_fuitent_jamais_le_token() {
        let secret = "SUPER_SECRET_TOKEN_XYZ";
        let wh = json!({
            "id": "123456789012345678",
            "name": "Alertes",
            "channel_id": "987654321098765432",
            "token": secret,
            "url": format!("https://discord.com/api/webhooks/123456789012345678/{secret}")
        });
        let listed = format_webhooks(std::slice::from_ref(&wh));
        assert!(listed.contains("**Alertes** (`123456789012345678`) | Canal: `987654321098765432`"));
        assert!(!listed.contains(secret));
        assert!(!listed.contains("https://discord.com/api/webhooks"));

        let created = format_webhook_created(&wh);
        assert!(created.contains("Alertes"));
        assert!(created.contains("123456789012345678"));
        assert!(created.contains("987654321098765432"));
        assert!(!created.contains(secret));
        assert!(!created.contains("https://discord.com/api/webhooks"));
    }

    #[test]
    fn payload_message_webhook() {
        let p = build_webhook_message_payload(&json!({
            "content": "Bonjour",
            "username": "BotAlert",
            "avatarUrl": "https://example.com/a.png",
            "embeds": [{ "title": "Info" }]
        }))
        .unwrap();
        assert_eq!(p["content"], "Bonjour");
        assert_eq!(p["username"], "BotAlert");
        assert_eq!(p["avatar_url"], "https://example.com/a.png");
        assert_eq!(p["embeds"][0]["title"], "Info");

        assert!(build_webhook_message_payload(&json!({ "username": "Seul" })).is_err());
    }

    #[test]
    fn payload_edition_webhook() {
        let ok = build_webhook_edit_payload(&json!({
            "name": "Nouveau",
            "channelId": "111222333444555666"
        }))
        .unwrap();
        assert_eq!(ok, json!({ "name": "Nouveau", "channel_id": "111222333444555666" }));

        assert!(build_webhook_edit_payload(&json!({ "channelId": "../bad" })).is_err());
    }

    #[test]
    fn validation_jeton() {
        assert!(is_safe_token("abcDEF_123-xyz"));
        assert!(!is_safe_token(""));
        assert!(!is_safe_token("abc/../../other"));
    }
}
