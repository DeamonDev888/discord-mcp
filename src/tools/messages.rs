//! Outils MCP messages et réactions (`discord_send_message`, `discord_read_messages`,
//! `discord_manage_message`, `discord_reactions`).

use crate::{
    App, Result, app, js,
    tools::resolve::{self, ResolveInput},
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

#[allow(dead_code)]
pub async fn run(app: &Arc<App>, args: &Value) -> Result<String> {
    match args["action"].as_str().unwrap_or("") {
        "envoyer" => send(app, args).await,
        "lire" => read(app, args).await,
        "modifier" | "supprimer" | "supprimer_masse" | "epingler" | "desepingler" => manage(app, args).await,
        "reagir" => {
            let mut mapped = args.clone();
            if let Some(obj) = mapped.as_object_mut() {
                obj.insert("action".into(), json!("ajouter"));
            }
            reactions(app, &mapped).await
        }
        _ => Ok("❌ Action message invalide".into()),
    }
}

pub async fn send(app: &Arc<App>, args: &Value) -> Result<String> {
    match send_inner(app, args).await {
        Ok(s) => Ok(s),
        Err(e) => {
            tracing::error!("❌ [discord_send_message] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

pub async fn read(app: &Arc<App>, args: &Value) -> Result<String> {
    match read_inner(app, args).await {
        Ok(s) => Ok(s),
        Err(e) => {
            tracing::error!("❌ [discord_read_messages] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

pub async fn manage(app: &Arc<App>, args: &Value) -> Result<String> {
    match manage_inner(app, args).await {
        Ok(s) => Ok(s),
        Err(e) => {
            tracing::error!("❌ [discord_manage_message] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

pub async fn reactions(app: &Arc<App>, args: &Value) -> Result<String> {
    match reactions_inner(app, args).await {
        Ok(s) => Ok(s),
        Err(e) => {
            tracing::error!("❌ [discord_reactions] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

async fn send_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;

    let target_channel_id = if let Some(cid) = js::text(args, "channelId") {
        let channel = app.channel(cid).await?;
        if !app::is_sendable(&channel) {
            return Err("Canal invalide".into());
        }
        cid.to_string()
    } else if let Some(user_id) = js::text(args, "userId") {
        let uid = app::snowflake(user_id)?;
        let dm = app.rest.post("/users/@me/channels", &json!({ "recipient_id": uid }), None).await?;
        let Some(dm_id) = dm["id"].as_str() else {
            return Err("Impossible d'ouvrir le canal DM".into());
        };
        dm_id.to_string()
    } else {
        return Ok("❌ channelId ou userId requis pour envoyer".into());
    };

    let Some(mut payload) = build_send_payload(args)? else {
        return Ok("❌ content requis pour envoyer".into());
    };

    if app.config.fixup_x_links
        && let Some(content) = payload["content"].as_str()
    {
        payload["content"] = json!(fixup_x_links(content));
    }

    let msg = app.send_message(&target_channel_id, &payload, &[]).await?;
    Ok(format!("✅ Message envoyé | ID: {}", msg["id"].as_str().unwrap_or("")))
}

async fn read_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    if js::text(args, "url").is_some() || js::text(args, "messageUrl").is_some() || js::flag(args, "resolve") {
        let normalized = normalize_resolve_args(args);
        return resolve::run(app, &normalized).await;
    }

    app.ensure_connected()?;
    let Some(channel_id) = js::text(args, "channelId") else {
        return Ok("❌ channelId (ou url) requis pour lire".into());
    };
    let channel = app.channel(channel_id).await?;
    if !app::is_sendable(&channel) {
        return Err("Canal invalide".into());
    }

    if js::flag(args, "pinned") {
        let path = format!("/channels/{}/pins", app::snowflake(channel_id)?);
        let msgs = app.rest.get(&path).await?;
        let list = msgs.as_array().map(Vec::as_slice).unwrap_or(&[]);
        if js::flag(args, "json") {
            let data = format_history_json(list, channel["guild_id"].as_str());
            return Ok(serde_json::to_string(&data)?);
        }
        return Ok(format_pinned_text(list));
    }

    if let Some(message_id) = js::text(args, "messageId") {
        let res = resolve::resolve_discord_message(
            app,
            ResolveInput {
                message_url: None,
                channel_id: Some(channel_id),
                message_id: Some(message_id),
                guild_id: channel["guild_id"].as_str(),
                follow_references: false,
                max_depth: 3,
            },
        )
        .await;
        return match res {
            Err(e) => Ok(resolve::format_resolve_error(&e)),
            Ok(msg) => Ok(format!(
                "📖 **Message** `{}`:\n```json\n{}\n```",
                msg["id"].as_str().unwrap_or(""),
                serde_json::to_string_pretty(&msg)?
            )),
        };
    }

    let path = build_history_path(channel_id, args)?;
    let msgs = app.rest.get(&path).await?;
    let list = msgs.as_array().map(Vec::as_slice).unwrap_or(&[]);

    if js::flag(args, "json") {
        let data = format_history_json(list, channel["guild_id"].as_str());
        return Ok(serde_json::to_string(&data)?);
    }
    Ok(format_history_text(list))
}

async fn manage_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;

    let action = args["action"].as_str().unwrap_or("");
    let Some(channel_id) = js::text(args, "channelId") else {
        return Ok("❌ channelId requis".into());
    };
    let channel = app.channel(channel_id).await?;
    if !app::is_sendable(&channel) {
        return Err("Canal invalide".into());
    }
    let reason = js::text(args, "reason");

    match action {
        "modifier" => {
            let (Some(message_id), Some(new_content)) = (
                js::text(args, "messageId"),
                js::text(args, "newContent").or_else(|| js::text(args, "content")),
            ) else {
                return Ok("❌ messageId + newContent requis pour modifier".into());
            };
            app.edit_message(channel_id, message_id, &json!({ "content": new_content }), &[]).await?;
            Ok(format!("✅ Message modifié | ID: {message_id}"))
        }
        "supprimer" => {
            let Some(message_id) = js::text(args, "messageId") else {
                return Ok("❌ messageId requis pour supprimer".into());
            };
            app.delete_message(channel_id, message_id, reason).await?;
            let suffix = reason.map(|r| format!(" | Raison: {r}")).unwrap_or_default();
            Ok(format!("✅ Message supprimé | ID: {message_id}{suffix}"))
        }
        "supprimer_masse" => {
            let ids = match validate_bulk_delete_ids(args) {
                Ok(ids) => ids,
                Err(msg) => return Ok(msg),
            };
            let path = format!("/channels/{}/messages/bulk-delete", app::snowflake(channel_id)?);
            app.rest.post(&path, &json!({ "messages": ids }), reason).await?;
            let suffix = reason.map(|r| format!(" | Raison: {r}")).unwrap_or_default();
            Ok(format!("✅ {} messages supprimés en masse{suffix}", ids.len()))
        }
        "epingler" => {
            let Some(message_id) = js::text(args, "messageId") else {
                return Ok("❌ messageId requis pour epingler".into());
            };
            let path = format!("/channels/{}/pins/{}", app::snowflake(channel_id)?, app::snowflake(message_id)?);
            app.rest.put(&path, None, reason).await?;
            let suffix = reason.map(|r| format!(" | Raison: {r}")).unwrap_or_default();
            Ok(format!("📌 Message épinglé | ID: {message_id}{suffix}"))
        }
        "desepingler" => {
            let Some(message_id) = js::text(args, "messageId") else {
                return Ok("❌ messageId requis pour desepingler".into());
            };
            let path = format!("/channels/{}/pins/{}", app::snowflake(channel_id)?, app::snowflake(message_id)?);
            app.rest.delete(&path, reason).await?;
            let suffix = reason.map(|r| format!(" | Raison: {r}")).unwrap_or_default();
            Ok(format!("✅ Message désépinglé | ID: {message_id}{suffix}"))
        }
        _ => Ok("❌ Action message invalide".into()),
    }
}

async fn reactions_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;

    let action = args["action"].as_str().unwrap_or("");
    let (Some(channel_id), Some(message_id)) = (js::text(args, "channelId"), js::text(args, "messageId")) else {
        return Ok("❌ channelId + messageId requis pour les réactions".into());
    };
    let cid = app::snowflake(channel_id)?;
    let mid = app::snowflake(message_id)?;

    match action {
        "ajouter" => {
            let Some(emoji) = js::text(args, "emoji") else {
                return Ok("❌ emoji requis pour ajouter".into());
            };
            let encoded = encode_reaction_emoji(emoji);
            let path = format!("/channels/{cid}/messages/{mid}/reactions/{encoded}/@me");
            app.rest.put(&path, None, None).await?;
            Ok(format!("✅ Réaction {emoji} ajoutée"))
        }
        "ajouter_plusieurs" => {
            let emojis: Vec<&str> = args["emojis"]
                .as_array()
                .map(|arr| arr.iter().filter_map(Value::as_str).filter(|s| !s.trim().is_empty()).collect())
                .unwrap_or_default();
            if emojis.is_empty() {
                return Ok("❌ emojis (tableau non vide) requis pour ajouter_plusieurs".into());
            }
            for (i, emoji) in emojis.iter().enumerate() {
                let encoded = encode_reaction_emoji(emoji);
                let path = format!("/channels/{cid}/messages/{mid}/reactions/{encoded}/@me");
                app.rest.put(&path, None, None).await?;
                if i + 1 < emojis.len() {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
            }
            Ok(format!("✅ {} réaction(s) ajoutée(s)", emojis.len()))
        }
        "retirer" => {
            let Some(emoji) = js::text(args, "emoji") else {
                return Ok("❌ emoji requis pour retirer".into());
            };
            let encoded = encode_reaction_emoji(emoji);
            let target = match js::text(args, "userId") {
                Some(uid) => app::snowflake(uid)?.to_string(),
                None => "@me".to_string(),
            };
            let path = format!("/channels/{cid}/messages/{mid}/reactions/{encoded}/{target}");
            app.rest.delete(&path, None).await?;
            Ok(format!("✅ Réaction {emoji} retirée"))
        }
        "vider" => {
            if let Some(emoji) = js::text(args, "emoji") {
                let encoded = encode_reaction_emoji(emoji);
                let path = format!("/channels/{cid}/messages/{mid}/reactions/{encoded}");
                app.rest.delete(&path, None).await?;
                Ok(format!("✅ Réactions {emoji} supprimées"))
            } else {
                let path = format!("/channels/{cid}/messages/{mid}/reactions");
                app.rest.delete(&path, None).await?;
                Ok("✅ Toutes les réactions supprimées".into())
            }
        }
        "lister" => {
            let Some(emoji) = js::text(args, "emoji") else {
                return Ok("❌ emoji requis pour lister".into());
            };
            let limit = js::uint(args, "limit").filter(|&n| n > 0).unwrap_or(25).min(100);
            let encoded = encode_reaction_emoji(emoji);
            let path = format!("/channels/{cid}/messages/{mid}/reactions/{encoded}?limit={limit}");
            let users = app.rest.get(&path).await?;
            let list = users.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_reaction_users(emoji, list))
        }
        _ => Ok("❌ Action réaction invalide".into()),
    }
}

/// Remplace `x.com` et `twitter.com` par `fixupx.com` dans les liens de posts ; les autres liens restent.
fn fixup_x_links(content: &str) -> std::borrow::Cow<'_, str> {
    static POST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)https?://(?:www\.|mobile\.)?(?:x|twitter)\.com/((?:i/web|\w+)/status/\d+)").expect("regex valide")
    });
    POST.replace_all(content, "https://fixupx.com/$1")
}

fn build_send_payload(args: &Value) -> Result<Option<Value>> {
    let mut body = Map::new();
    let fwd_ch = js::text(args, "forwardFromChannelId");
    let fwd_msg = js::text(args, "forwardMessageId");

    if let (Some(ch), Some(mid)) = (fwd_ch, fwd_msg) {
        body.insert(
            "message_reference".into(),
            json!({
                "type": 1,
                "channel_id": app::snowflake(ch)?,
                "message_id": app::snowflake(mid)?,
            }),
        );
        if let Some(content) = js::text(args, "content") {
            body.insert("content".into(), json!(content));
        }
        return Ok(Some(Value::Object(body)));
    }

    let Some(content) = js::text(args, "content") else {
        return Ok(None);
    };
    body.insert("content".into(), json!(content));

    if let Some(reply_id) = js::text(args, "replyToMessageId") {
        body.insert(
            "message_reference".into(),
            json!({ "message_id": app::snowflake(reply_id)? }),
        );
    }

    Ok(Some(Value::Object(body)))
}

fn normalize_resolve_args(args: &Value) -> Value {
    let mut out = args.clone();
    if let Some(obj) = out.as_object_mut()
        && !obj.contains_key("messageUrl")
        && let Some(url) = obj.get("url").cloned()
    {
        obj.insert("messageUrl".into(), url);
    }
    out
}

fn build_history_path(channel_id: &str, args: &Value) -> Result<String> {
    let cid = app::snowflake(channel_id)?;
    let limit = js::uint(args, "limit").filter(|&n| n > 0).unwrap_or(10).min(100);
    let mut path = format!("/channels/{cid}/messages?limit={limit}");
    if let Some(before) = js::text(args, "before") {
        path.push_str(&format!("&before={}", app::snowflake(before)?));
    }
    if let Some(after) = js::text(args, "after") {
        path.push_str(&format!("&after={}", app::snowflake(after)?));
    }
    Ok(path)
}

fn validate_bulk_delete_ids(args: &Value) -> std::result::Result<Vec<String>, String> {
    let Some(arr) = args["messageIds"].as_array() else {
        return Err("❌ messageIds (tableau de 2 à 100 IDs) requis pour supprimer_masse".into());
    };
    if !(2..=100).contains(&arr.len()) {
        return Err("❌ supprimer_masse requiert entre 2 et 100 messageIds".into());
    }
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(raw) = entry.as_str() else {
            return Err("❌ Chaque entrée de messageIds doit être un snowflake valide".into());
        };
        let id = app::snowflake(raw).map_err(|e| format!("❌ ID invalide: {e}"))?;
        out.push(id.to_string());
    }
    Ok(out)
}

fn format_history_json(messages: &[Value], guild_id: Option<&str>) -> Value {
    let items = messages
        .iter()
        .map(|m| {
            let s = resolve::serialize_full_message(m, guild_id);
            let mut obj = Map::new();
            obj.insert("id".into(), s["id"].clone());
            obj.insert("author".into(), s["author"]["username"].clone());
            obj.insert("content".into(), s["content"].clone());
            obj.insert("embeds".into(), s["embedCount"].clone());
            obj.insert("channelId".into(), s["channelId"].clone());
            if let Some(g) = s.get("guildId") {
                obj.insert("guildId".into(), g.clone());
            }
            obj.insert("type".into(), s["type"].clone());
            obj.insert("url".into(), s["url"].clone());
            if let Some(r) = s.get("reference") {
                obj.insert("reference".into(), r.clone());
            }
            obj.insert("embedCount".into(), s["embedCount"].clone());
            obj.insert("embedDetails".into(), s["embeds"].clone());
            obj.insert("attachments".into(), s["attachments"].clone());
            Value::Object(obj)
        })
        .collect();
    Value::Array(items)
}

fn format_history_text(messages: &[Value]) -> String {
    let lines: Vec<String> = messages
        .iter()
        .map(|m| {
            format!(
                "• {}: {}",
                m["author"]["username"].as_str().unwrap_or(""),
                m["content"].as_str().unwrap_or("")
            )
        })
        .collect();
    format!("📖 {} messages:\n{}", messages.len(), lines.join("\n"))
}

fn format_pinned_text(messages: &[Value]) -> String {
    if messages.is_empty() {
        return "📌 Aucun message épinglé dans ce canal.".into();
    }
    let lines: Vec<String> = messages
        .iter()
        .map(|m| {
            format!(
                "• [{}] {}: {}",
                m["id"].as_str().unwrap_or(""),
                m["author"]["username"].as_str().unwrap_or(""),
                m["content"].as_str().unwrap_or("")
            )
        })
        .collect();
    format!("📌 {} message(s) épinglé(s):\n{}", messages.len(), lines.join("\n"))
}

fn format_reaction_users(emoji: &str, users: &[Value]) -> String {
    if users.is_empty() {
        return format!("ℹ️ Aucun utilisateur n'a réagi avec {emoji}.");
    }
    let lines: Vec<String> = users
        .iter()
        .map(|u| {
            let username = u["username"].as_str().unwrap_or("");
            let id = u["id"].as_str().unwrap_or("");
            format!("• **{username}** (`{id}`)")
        })
        .collect();
    format!("😀 {} réaction(s) {emoji}:\n{}", users.len(), lines.join("\n"))
}

/// Normalise un emoji (Unicode ou `<:nom:id>` / `<a:nom:id>`) pour l'URL REST Discord.
fn encode_reaction_emoji(emoji: &str) -> String {
    let trimmed = emoji.trim();
    let normalized = if trimmed.starts_with('<') && trimmed.ends_with('>') {
        let inner = &trimmed[1..trimmed.len() - 1];
        inner
            .strip_prefix("a:")
            .or_else(|| inner.strip_prefix(':'))
            .unwrap_or(inner)
    } else {
        trimmed
    };
    utf8_percent_encode(normalized, NON_ALPHANUMERIC).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liens_de_posts_x_en_fixupx() {
        assert_eq!(
            fixup_x_links("a https://x.com/bob/status/12?s=20 b <http://www.twitter.com/i/web/status/3>"),
            "a https://fixupx.com/bob/status/12?s=20 b <https://fixupx.com/i/web/status/3>"
        );
        for inchange in ["https://x.com/bob", "https://fixupx.com/bob/status/1", "https://box.com/bob/status/1"] {
            assert_eq!(fixup_x_links(inchange), inchange);
        }
    }

    #[test]
    fn formatage_historique_texte_et_json() {
        let msgs = vec![
            json!({
                "id": "10",
                "channel_id": "20",
                "type": 0,
                "content": "Bonjour",
                "author": { "id": "1", "username": "alice" },
                "embeds": [{ "title": "T" }],
                "attachments": []
            }),
            json!({
                "id": "11",
                "channel_id": "20",
                "type": 0,
                "content": "Salut",
                "author": { "id": "2", "username": "bob" },
                "embeds": [],
                "attachments": []
            }),
        ];

        assert_eq!(format_history_text(&msgs), "📖 2 messages:\n• alice: Bonjour\n• bob: Salut");

        let j = format_history_json(&msgs, Some("99"));
        assert_eq!(j[0]["id"], "10");
        assert_eq!(j[0]["author"], "alice");
        assert_eq!(j[0]["embeds"], 1);
        assert_eq!(j[0]["embedCount"], 1);
        assert_eq!(j[0]["guildId"], "99");
        assert_eq!(j[0]["embedDetails"][0]["title"], "T");
        assert!(j[0].get("reference").is_none());
    }

    #[test]
    fn encodage_emoji_reaction() {
        assert_eq!(encode_reaction_emoji("👍"), "%F0%9F%91%8D");
        assert_eq!(encode_reaction_emoji("<:rust:123456>"), "rust%3A123456");
        assert_eq!(encode_reaction_emoji("<a:party:999>"), "party%3A999");
        assert_eq!(encode_reaction_emoji("custom:42"), "custom%3A42");
    }

    #[test]
    fn construction_payload_envoi() {
        let reply = build_send_payload(&json!({ "content": "Hello", "replyToMessageId": "12345" }))
            .unwrap()
            .unwrap();
        assert_eq!(reply["content"], "Hello");
        assert_eq!(reply["message_reference"]["message_id"], "12345");

        let fwd = build_send_payload(&json!({
            "forwardFromChannelId": "111",
            "forwardMessageId": "222"
        }))
        .unwrap()
        .unwrap();
        assert_eq!(fwd["message_reference"], json!({"type": 1, "channel_id": "111", "message_id": "222"}));
        assert!(fwd.get("content").is_none());

        assert!(build_send_payload(&json!({})).unwrap().is_none());
    }

    #[test]
    fn chemin_historique_et_pagination() {
        let path = build_history_path("100", &json!({ "limit": 250, "before": "200", "after": "150" })).unwrap();
        assert_eq!(path, "/channels/100/messages?limit=100&before=200&after=150");
        assert!(build_history_path("100", &json!({ "before": "bad" })).is_err());
    }

    #[test]
    fn validation_suppression_masse() {
        assert!(validate_bulk_delete_ids(&json!({ "messageIds": ["1"] })).is_err());
        assert!(validate_bulk_delete_ids(&json!({ "messageIds": ["1", "abc"] })).is_err());
        assert_eq!(
            validate_bulk_delete_ids(&json!({ "messageIds": ["10", "20"] })).unwrap(),
            vec!["10", "20"]
        );
    }

    #[test]
    fn formatage_epingles_reactions_et_resolve() {
        assert_eq!(format_pinned_text(&[]), "📌 Aucun message épinglé dans ce canal.");
        let pins = vec![json!({"id": "42", "author": {"username": "alice"}, "content": "Important"})];
        assert_eq!(format_pinned_text(&pins), "📌 1 message(s) épinglé(s):\n• [42] alice: Important");

        let users = vec![json!({"id": "7", "username": "bob"})];
        assert_eq!(format_reaction_users("🔥", &users), "😀 1 réaction(s) 🔥:\n• **bob** (`7`)");

        let norm = normalize_resolve_args(&json!({ "url": "https://discord.com/channels/1/2/3" }));
        assert_eq!(norm["messageUrl"], "https://discord.com/channels/1/2/3");
    }
}
