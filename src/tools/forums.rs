//! Outils MCP pour les forums (`gestion_forums`) et fils de discussion (`gestion_threads`).

use crate::{App, Result, app::snowflake, discord::channel_type, js};
use serde_json::{Map, Value, json};
use std::sync::Arc;

const THREAD_PUBLIC: u64 = 11;
const THREAD_PRIVATE: u64 = 12;

pub async fn forums(app: &Arc<App>, args: &Value) -> Result<String> {
    match forums_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [gestion_forums] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

pub async fn threads(app: &Arc<App>, args: &Value) -> Result<String> {
    match threads_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [gestion_threads] {e}");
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

async fn forums_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let reason = js::text(args, "reason");

    match args["action"].as_str().unwrap_or_default() {
        "lister_forums" => {
            let Some(gid) = resolve_guild(app, args).await? else {
                return Ok("❌ Aucun serveur".into());
            };
            let data = app.rest.get(&format!("/guilds/{gid}/channels")).await?;
            let list = data.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_forums(list))
        }
        "lister_posts" => {
            let Some(channel_id) = js::text(args, "channelId") else {
                return Ok("❌ channelId requis pour lister_posts".into());
            };
            let cid = snowflake(channel_id)?;
            let Some(gid) = resolve_guild(app, args).await? else {
                return Ok("❌ Aucun serveur".into());
            };
            let limit = js::uint(args, "limit").filter(|&n| n > 0).unwrap_or(20).min(100);

            let active_data = app.rest.get(&format!("/guilds/{gid}/threads/active")).await?;
            let active: Vec<&Value> = active_data["threads"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter(|t| t["parent_id"].as_str() == Some(cid))
                .collect();

            let archived_path = format!("/channels/{cid}/threads/archived/public?limit={limit}");
            let archived_data = app.rest.get(&archived_path).await?;
            let archived: Vec<&Value> = archived_data["threads"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .collect();

            Ok(format_forum_posts(&active, &archived))
        }
        "creer_post" => {
            let Some(channel_id) = js::text(args, "channelId") else {
                return Ok("❌ channelId requis pour creer_post".into());
            };
            let cid = snowflake(channel_id)?;
            let payload = match build_forum_post_payload(args)? {
                Ok(p) => p,
                Err(msg) => return Ok(msg),
            };
            let res = app.rest.post(&format!("/channels/{cid}/threads"), &payload, reason).await?;
            let name = res["name"].as_str().unwrap_or_default();
            let id = res["id"].as_str().unwrap_or_default();
            Ok(format!("✅ Post forum **{name}** créé (ID: {id})"))
        }
        "lire_post" => {
            let Some(thread_id) = js::text(args, "threadId") else {
                return Ok("❌ threadId requis pour lire_post".into());
            };
            let tid = snowflake(thread_id)?;
            let limit = js::uint(args, "limit").filter(|&n| n > 0).unwrap_or(20).min(100);
            let thread = app.rest.get(&format!("/channels/{tid}")).await?;
            let msgs_val = app.rest.get(&format!("/channels/{tid}/messages?limit={limit}")).await?;
            let msgs = msgs_val.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_post_details(&thread, msgs))
        }
        "repondre_post" => {
            let (Some(thread_id), Some(content)) = (js::text(args, "threadId"), js::text(args, "content")) else {
                return Ok("❌ threadId + content requis pour repondre_post".into());
            };
            let tid = snowflake(thread_id)?;
            let msg = app.rest.post(&format!("/channels/{tid}/messages"), &json!({ "content": content }), None).await?;
            let mid = msg["id"].as_str().unwrap_or_default();
            Ok(format!("✅ Réponse publiée dans le post {tid} | Message ID: {mid}"))
        }
        "supprimer_post" => {
            let Some(thread_id) = js::text(args, "threadId") else {
                return Ok("❌ threadId requis pour supprimer_post".into());
            };
            let tid = snowflake(thread_id)?;
            match app.rest.delete(&format!("/channels/{tid}"), reason).await {
                Ok(_) => Ok(format!("✅ Post forum {tid} supprimé")),
                Err(e) if e.is_not_found() => Ok(format!("❌ Post {tid} introuvable")),
                Err(e) => Err(e),
            }
        }
        "tags" => {
            let Some(channel_id) = js::text(args, "channelId") else {
                return Ok("❌ channelId requis pour tags".into());
            };
            let cid = snowflake(channel_id)?;
            let ch = app.rest.get(&format!("/channels/{cid}")).await?;
            Ok(format_tags(&ch))
        }
        _ => Ok(
            "❌ Action inconnue (lister_forums, lister_posts, creer_post, lire_post, repondre_post, supprimer_post, tags)"
                .into(),
        ),
    }
}

async fn threads_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let reason = js::text(args, "reason");

    match args["action"].as_str().unwrap_or_default() {
        "lister" => {
            let Some(gid) = resolve_guild(app, args).await? else {
                return Ok("❌ Aucun serveur".into());
            };
            let filter_cid = match js::text(args, "channelId") {
                Some(id) => Some(snowflake(id)?),
                None => None,
            };
            let data = app.rest.get(&format!("/guilds/{gid}/threads/active")).await?;
            let list: Vec<&Value> = data["threads"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter(|t| filter_cid.is_none_or(|cid| t["parent_id"].as_str() == Some(cid)))
                .collect();
            Ok(format_threads(&list))
        }
        "creer" => {
            let (Some(channel_id), Some(name)) = (js::text(args, "channelId"), js::text(args, "name")) else {
                return Ok("❌ channelId + name requis pour creer".into());
            };
            let cid = snowflake(channel_id)?;
            let message_id = match js::text(args, "messageId") {
                Some(mid) => Some(snowflake(mid)?),
                None => None,
            };
            let payload = build_thread_payload(name, message_id.is_some(), args);
            let path = match message_id {
                Some(mid) => format!("/channels/{cid}/messages/{mid}/threads"),
                None => format!("/channels/{cid}/threads"),
            };
            let res = app.rest.post(&path, &payload, reason).await?;
            let created_name = res["name"].as_str().unwrap_or(name);
            let id = res["id"].as_str().unwrap_or_default();
            Ok(format!("✅ Thread **{created_name}** créé (ID: {id})"))
        }
        "modifier" => {
            let Some(thread_id) = js::text(args, "threadId") else {
                return Ok("❌ threadId requis pour modifier".into());
            };
            let tid = snowflake(thread_id)?;
            let payload = build_thread_edit_payload(args);
            if payload.as_object().is_none_or(Map::is_empty) {
                return Ok("❌ Aucun champ à modifier".into());
            }
            match app.rest.patch(&format!("/channels/{tid}"), &payload, reason).await {
                Ok(_) => Ok(format!("✅ Thread {tid} modifié")),
                Err(e) if e.is_not_found() => Ok(format!("❌ Thread {tid} introuvable")),
                Err(e) => Err(e),
            }
        }
        "supprimer" => {
            let Some(thread_id) = js::text(args, "threadId") else {
                return Ok("❌ threadId requis pour supprimer".into());
            };
            let tid = snowflake(thread_id)?;
            match app.rest.delete(&format!("/channels/{tid}"), reason).await {
                Ok(_) => Ok(format!("✅ Thread {tid} supprimé")),
                Err(e) if e.is_not_found() => Ok(format!("❌ Thread {tid} introuvable")),
                Err(e) => Err(e),
            }
        }
        "rejoindre" => {
            let Some(thread_id) = js::text(args, "threadId") else {
                return Ok("❌ threadId requis pour rejoindre".into());
            };
            let tid = snowflake(thread_id)?;
            app.rest.put(&format!("/channels/{tid}/thread-members/@me"), None, None).await?;
            Ok(format!("✅ Thread {tid} rejoint"))
        }
        "quitter" => {
            let Some(thread_id) = js::text(args, "threadId") else {
                return Ok("❌ threadId requis pour quitter".into());
            };
            let tid = snowflake(thread_id)?;
            app.rest.delete(&format!("/channels/{tid}/thread-members/@me"), None).await?;
            Ok(format!("✅ Thread {tid} quitté"))
        }
        _ => Ok("❌ Action inconnue (lister, creer, modifier, supprimer, rejoindre, quitter)".into()),
    }
}

fn build_forum_post_payload(args: &Value) -> Result<std::result::Result<Value, String>> {
    let (Some(name), Some(content)) = (js::text(args, "name"), js::text(args, "content")) else {
        return Ok(Err("❌ name + content requis pour creer_post".into()));
    };
    let mut body = Map::new();
    body.insert("name".into(), json!(name));
    body.insert("message".into(), json!({ "content": content }));

    let raw_tags = args.get("appliedTags").or_else(|| args.get("applied_tags")).and_then(Value::as_array);
    if let Some(tags) = raw_tags {
        let mut validated = Vec::with_capacity(tags.len());
        for tag in tags {
            if let Some(s) = tag.as_str() {
                validated.push(Value::String(snowflake(s)?.to_string()));
            }
        }
        if !validated.is_empty() {
            body.insert("applied_tags".into(), Value::Array(validated));
        }
    }

    if let Some(dur) = auto_archive_duration(args) {
        body.insert("auto_archive_duration".into(), json!(dur));
    }
    Ok(Ok(Value::Object(body)))
}

fn build_thread_payload(name: &str, from_message: bool, args: &Value) -> Value {
    let mut body = Map::new();
    body.insert("name".into(), json!(name));
    if !from_message {
        let thread_type = parse_thread_type(args);
        body.insert("type".into(), json!(thread_type));
    }
    if let Some(dur) = auto_archive_duration(args) {
        body.insert("auto_archive_duration".into(), json!(dur));
    }
    Value::Object(body)
}

fn build_thread_edit_payload(args: &Value) -> Value {
    let mut body = Map::new();
    if let Some(name) = js::text(args, "name").or_else(|| js::text(args, "newName")) {
        body.insert("name".into(), json!(name));
    }
    if let Some(archived) = args.get("archived").and_then(Value::as_bool) {
        body.insert("archived".into(), json!(archived));
    }
    if let Some(locked) = args.get("locked").and_then(Value::as_bool) {
        body.insert("locked".into(), json!(locked));
    }
    if let Some(dur) = auto_archive_duration(args) {
        body.insert("auto_archive_duration".into(), json!(dur));
    }
    Value::Object(body)
}

fn auto_archive_duration(args: &Value) -> Option<u64> {
    js::uint(args, "autoArchiveDuration").or_else(|| js::uint(args, "auto_archive_duration"))
}

fn parse_thread_type(args: &Value) -> u64 {
    match args.get("type") {
        Some(Value::Number(n)) if n.as_u64() == Some(THREAD_PRIVATE) => THREAD_PRIVATE,
        Some(Value::String(s)) if matches!(s.to_ascii_lowercase().as_str(), "private" | "prive" | "privé" | "12") => {
            THREAD_PRIVATE
        }
        _ => THREAD_PUBLIC,
    }
}

fn format_forums(channels: &[Value]) -> String {
    let forums: Vec<&Value> = channels.iter().filter(|c| c["type"].as_u64() == Some(channel_type::FORUM)).collect();
    if forums.is_empty() {
        return "📋 Aucun canal forum trouvé".into();
    }
    let mut lines = vec![format!("📋 **Canaux forum** ({}) :", forums.len())];
    for ch in forums {
        let id = ch["id"].as_str().unwrap_or("?");
        let name = ch["name"].as_str().unwrap_or("sans-nom");
        let topic = ch["topic"].as_str().filter(|s| !s.is_empty()).unwrap_or("Aucun sujet");
        let tags_count = ch["available_tags"].as_array().map_or(0, Vec::len);
        lines.push(format!("• **{name}** (`{id}`) — {topic} | {tags_count} tag(s)"));
    }
    lines.join("\n")
}

fn format_forum_posts(active: &[&Value], archived: &[&Value]) -> String {
    if active.is_empty() && archived.is_empty() {
        return "📋 Aucun post trouvé dans ce forum".into();
    }
    let mut lines = Vec::new();
    lines.push(format!("📌 **Posts actifs** ({}) :", active.len()));
    if active.is_empty() {
        lines.push("• Aucun post actif".into());
    } else {
        for p in active {
            lines.push(format_thread_line(p));
        }
    }
    lines.push(format!("\n🗄️ **Posts archivés publics** ({}) :", archived.len()));
    if archived.is_empty() {
        lines.push("• Aucun post archivé".into());
    } else {
        for p in archived {
            lines.push(format_thread_line(p));
        }
    }
    lines.join("\n")
}

fn format_thread_line(t: &Value) -> String {
    let id = t["id"].as_str().unwrap_or("?");
    let name = t["name"].as_str().unwrap_or("sans-nom");
    let msgs = t["message_count"].as_u64().unwrap_or(0);
    let locked = if t["thread_metadata"]["locked"].as_bool() == Some(true) { " 🔒" } else { "" };
    let archived = if t["thread_metadata"]["archived"].as_bool() == Some(true) { " 📦" } else { "" };
    format!("• **{name}** (`{id}`) — {msgs} msg{locked}{archived}")
}

fn format_post_details(thread: &Value, msgs: &[Value]) -> String {
    let id = thread["id"].as_str().unwrap_or("?");
    let name = thread["name"].as_str().unwrap_or("sans-nom");
    let archived = thread["thread_metadata"]["archived"].as_bool().unwrap_or(false);
    let locked = thread["thread_metadata"]["locked"].as_bool().unwrap_or(false);
    let mut lines = vec![format!(
        "📖 **Post forum : {name}** (`{id}`) | Archivé: {archived} | Verrouillé: {locked}"
    )];
    if msgs.is_empty() {
        lines.push("• Aucun message".into());
        return lines.join("\n");
    }
    for m in msgs.iter().rev() {
        let author = m["author"]["username"].as_str().unwrap_or("inconnu");
        let ts = m["timestamp"].as_str().and_then(js::iso_from).unwrap_or_else(|| "?".into());
        let raw = m["content"].as_str().unwrap_or("");
        let content = if raw.is_empty() { "[sans texte]" } else { js::truncate(raw, 300) };
        lines.push(format!("• [{ts}] **{author}** : {content}"));
    }
    lines.join("\n")
}

fn format_tags(channel: &Value) -> String {
    let name = channel["name"].as_str().unwrap_or("forum");
    let tags = channel["available_tags"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if tags.is_empty() {
        return format!("🏷️ Aucun tag disponible pour **{name}**");
    }
    let mut lines = vec![format!("🏷️ **Tags de {name}** ({}) :", tags.len())];
    for tag in tags {
        let id = tag["id"].as_str().unwrap_or("?");
        let tname = tag["name"].as_str().unwrap_or("?");
        let moderated = if tag["moderated"].as_bool() == Some(true) { " [modéré]" } else { "" };
        let emoji = tag["emoji_name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|e| format!("{e} "))
            .or_else(|| tag["emoji_id"].as_str().filter(|s| !s.is_empty()).map(|eid| format!("(emoji:{eid}) ")))
            .unwrap_or_default();
        lines.push(format!("• {emoji}**{tname}** (`{id}`){moderated}"));
    }
    lines.join("\n")
}

fn format_threads(threads: &[&Value]) -> String {
    if threads.is_empty() {
        return "🧵 Aucun thread actif trouvé".into();
    }
    let mut lines = vec![format!("🧵 **Threads actifs** ({}) :", threads.len())];
    for t in threads {
        let id = t["id"].as_str().unwrap_or("?");
        let name = t["name"].as_str().unwrap_or("sans-nom");
        let parent = t["parent_id"].as_str().unwrap_or("?");
        let kind = if t["type"].as_u64() == Some(THREAD_PRIVATE) { "privé" } else { "public" };
        let msgs = t["message_count"].as_u64().unwrap_or(0);
        lines.push(format!("• **{name}** (`{id}`) | parent: `{parent}` | {kind} | {msgs} msg"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatage_forums() {
        let channels = vec![
            json!({ "id": "1", "name": "general", "type": 0 }),
            json!({
                "id": "2",
                "name": "aide",
                "type": 15,
                "topic": "Questions",
                "available_tags": [{ "id": "10" }, { "id": "11" }]
            }),
        ];
        let out = format_forums(&channels);
        assert!(out.contains("**aide** (`2`)"));
        assert!(out.contains("Questions"));
        assert!(out.contains("2 tag(s)"));
        assert!(!out.contains("general"));
    }

    #[test]
    fn formatage_posts_et_tags() {
        let active = json!({
            "id": "100",
            "name": "Bug login",
            "message_count": 4,
            "thread_metadata": { "archived": false, "locked": false }
        });
        let archived = json!({
            "id": "101",
            "name": "Ancien sujet",
            "message_count": 12,
            "thread_metadata": { "archived": true, "locked": true }
        });
        let out = format_forum_posts(&[&active], &[&archived]);
        assert!(out.contains("Bug login"));
        assert!(out.contains("Ancien sujet"));
        assert!(out.contains("🔒"));
        assert!(out.contains("📦"));

        let ch = json!({
            "name": "support",
            "available_tags": [
                { "id": "50", "name": "Bug", "moderated": true, "emoji_name": "🐛" },
                { "id": "51", "name": "Doc", "moderated": false, "emoji_id": "999" }
            ]
        });
        let tags_out = format_tags(&ch);
        assert!(tags_out.contains("🐛 **Bug** (`50`) [modéré]"));
        assert!(tags_out.contains("(emoji:999) **Doc** (`51`)"));
    }

    #[test]
    fn payload_creer_post_et_validation_tags() {
        let ok = build_forum_post_payload(&json!({
            "name": "Nouveau post",
            "content": "Bonjour",
            "appliedTags": ["123456789012345678"],
            "autoArchiveDuration": 1440
        }))
        .unwrap()
        .unwrap();
        assert_eq!(ok["name"], "Nouveau post");
        assert_eq!(ok["message"]["content"], "Bonjour");
        assert_eq!(ok["applied_tags"], json!(["123456789012345678"]));
        assert_eq!(ok["auto_archive_duration"], 1440);

        let bad_tag = build_forum_post_payload(&json!({
            "name": "Post",
            "content": "Texte",
            "appliedTags": ["not-a-snowflake"]
        }));
        assert!(bad_tag.is_err());
    }

    #[test]
    fn payloads_threads() {
        let standalone = build_thread_payload("Discussion", false, &json!({
            "type": "private",
            "autoArchiveDuration": 60
        }));
        assert_eq!(standalone, json!({ "name": "Discussion", "type": 12, "auto_archive_duration": 60 }));

        let from_msg = build_thread_payload("Réponse", true, &json!({ "type": "private" }));
        assert_eq!(from_msg, json!({ "name": "Réponse" }));

        let edit = build_thread_edit_payload(&json!({
            "name": "Renommé",
            "archived": true,
            "locked": false,
            "auto_archive_duration": 4320
        }));
        assert_eq!(
            edit,
            json!({ "name": "Renommé", "archived": true, "locked": false, "auto_archive_duration": 4320 })
        );
    }

    #[test]
    fn formatage_details_post_et_threads() {
        let thread = json!({
            "id": "200",
            "name": "Sujet",
            "thread_metadata": { "archived": false, "locked": false }
        });
        let msgs = vec![
            json!({ "author": { "username": "bob" }, "timestamp": "2026-01-02T03:04:05+00:00", "content": "Deuxième" }),
            json!({
                "author": { "username": "alice" },
                "timestamp": "2026-01-02T03:00:00+00:00",
                "content": "Premier"
            }),
        ];
        let details = format_post_details(&thread, &msgs);
        let pos_alice = details.find("alice").unwrap();
        let pos_bob = details.find("bob").unwrap();
        assert!(pos_alice < pos_bob);

        let t = json!({ "id": "300", "name": "Fil", "parent_id": "10", "type": 11, "message_count": 3 });
        let list = format_threads(&[&t]);
        assert!(list.contains("**Fil** (`300`) | parent: `10` | public | 3 msg"));
    }
}
