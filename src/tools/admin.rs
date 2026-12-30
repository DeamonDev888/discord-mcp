//! Outils MCP d'administration : journal d'audit (`audit_log`) et événements planifiés (`events`).

use crate::{App, Result, app::snowflake, js};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, sync::Arc};

const ENTITY_STAGE: u64 = 1;
const ENTITY_VOICE: u64 = 2;
const ENTITY_EXTERNAL: u64 = 3;
const PRIVACY_GUILD_ONLY: u64 = 2;

pub async fn audit_log(app: &Arc<App>, args: &Value) -> Result<String> {
    match audit_log_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [audit_log] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

pub async fn events(app: &Arc<App>, args: &Value) -> Result<String> {
    match events_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [events] {e}");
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

async fn audit_log_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let Some(gid) = resolve_guild(app, args).await? else {
        return Ok("❌ Aucun serveur".into());
    };
    let path = build_audit_log_path(&gid, args)?;
    let data = app.rest.get(&path).await?;
    Ok(format_audit_logs(&data))
}

async fn events_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let Some(gid) = resolve_guild(app, args).await? else {
        return Ok("❌ Aucun serveur".into());
    };
    let reason = js::text(args, "reason");

    match args["action"].as_str().unwrap_or_default() {
        "lister" => {
            let data = app.rest.get(&format!("/guilds/{gid}/scheduled-events?with_user_count=true")).await?;
            let list = data.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_events(list))
        }
        "creer" => {
            let payload = match build_event_create_payload(args)? {
                Ok(p) => p,
                Err(msg) => return Ok(msg),
            };
            let ev = app.rest.post(&format!("/guilds/{gid}/scheduled-events"), &payload, reason).await?;
            let name = ev["name"].as_str().unwrap_or_default();
            let id = ev["id"].as_str().unwrap_or_default();
            Ok(format!("✅ Événement **{name}** créé (ID: `{id}`)"))
        }
        "modifier" => {
            let Some(event_id) = js::text(args, "eventId") else {
                return Ok("❌ eventId requis pour modifier".into());
            };
            let eid = snowflake(event_id)?;
            let payload = build_event_edit_payload(args)?;
            if payload.as_object().is_none_or(Map::is_empty) {
                return Ok("❌ Aucun champ à modifier".into());
            }
            match app.rest.patch(&format!("/guilds/{gid}/scheduled-events/{eid}"), &payload, reason).await {
                Ok(ev) => {
                    let name = ev["name"].as_str().unwrap_or("?");
                    Ok(format!("✅ Événement **{name}** (`{eid}`) modifié"))
                }
                Err(e) if e.is_not_found() => Ok(format!("❌ Événement {eid} introuvable")),
                Err(e) => Err(e),
            }
        }
        "supprimer" => {
            let Some(event_id) = js::text(args, "eventId") else {
                return Ok("❌ eventId requis pour supprimer".into());
            };
            let eid = snowflake(event_id)?;
            match app.rest.delete(&format!("/guilds/{gid}/scheduled-events/{eid}"), reason).await {
                Ok(_) => Ok(format!("✅ Événement {eid} supprimé")),
                Err(e) if e.is_not_found() => Ok(format!("❌ Événement {eid} introuvable")),
                Err(e) => Err(e),
            }
        }
        _ => Ok("❌ Action inconnue (lister, creer, modifier, supprimer)".into()),
    }
}

fn build_audit_log_path(gid: &str, args: &Value) -> Result<String> {
    let limit = js::uint(args, "limit").filter(|&n| n > 0).unwrap_or(20).min(100);
    let mut query = vec![format!("limit={limit}")];
    if let Some(action_type) = js::uint(args, "actionType").or_else(|| js::uint(args, "action_type")) {
        query.push(format!("action_type={action_type}"));
    }
    if let Some(user_id) = js::text(args, "userId").or_else(|| js::text(args, "user_id")) {
        query.push(format!("user_id={}", snowflake(user_id)?));
    }
    Ok(format!("/guilds/{gid}/audit-logs?{}", query.join("&")))
}

fn audit_action_label(code: u64) -> String {
    let label = match code {
        1 => "GUILD_UPDATE",
        10 => "CHANNEL_CREATE",
        11 => "CHANNEL_UPDATE",
        12 => "CHANNEL_DELETE",
        13 => "CHANNEL_OVERWRITE_CREATE",
        14 => "CHANNEL_OVERWRITE_UPDATE",
        15 => "CHANNEL_OVERWRITE_DELETE",
        20 => "MEMBER_KICK",
        21 => "MEMBER_PRUNE",
        22 => "MEMBER_BAN_ADD",
        23 => "MEMBER_BAN_REMOVE",
        24 => "MEMBER_UPDATE",
        25 => "MEMBER_ROLE_UPDATE",
        26 => "MEMBER_MOVE",
        27 => "MEMBER_DISCONNECT",
        28 => "BOT_ADD",
        30 => "ROLE_CREATE",
        31 => "ROLE_UPDATE",
        32 => "ROLE_DELETE",
        40 => "INVITE_CREATE",
        41 => "INVITE_UPDATE",
        42 => "INVITE_DELETE",
        50 => "WEBHOOK_CREATE",
        51 => "WEBHOOK_UPDATE",
        52 => "WEBHOOK_DELETE",
        60 => "EMOJI_CREATE",
        61 => "EMOJI_UPDATE",
        62 => "EMOJI_DELETE",
        72 => "MESSAGE_DELETE",
        73 => "MESSAGE_BULK_DELETE",
        74 => "MESSAGE_PIN",
        75 => "MESSAGE_UNPIN",
        80 => "INTEGRATION_CREATE",
        81 => "INTEGRATION_UPDATE",
        82 => "INTEGRATION_DELETE",
        83 => "STAGE_INSTANCE_CREATE",
        84 => "STAGE_INSTANCE_UPDATE",
        85 => "STAGE_INSTANCE_DELETE",
        90 => "STICKER_CREATE",
        91 => "STICKER_UPDATE",
        92 => "STICKER_DELETE",
        100 => "GUILD_SCHEDULED_EVENT_CREATE",
        101 => "GUILD_SCHEDULED_EVENT_UPDATE",
        102 => "GUILD_SCHEDULED_EVENT_DELETE",
        110 => "THREAD_CREATE",
        111 => "THREAD_UPDATE",
        112 => "THREAD_DELETE",
        140 => "AUTO_MODERATION_RULE_CREATE",
        141 => "AUTO_MODERATION_RULE_UPDATE",
        142 => "AUTO_MODERATION_RULE_DELETE",
        143 => "AUTO_MODERATION_BLOCK_MESSAGE",
        144 => "AUTO_MODERATION_FLAG_TO_CHANNEL",
        145 => "AUTO_MODERATION_USER_COMMUNICATION_DISABLED",
        _ => return format!("ACTION_{code}"),
    };
    label.to_string()
}

fn format_audit_logs(data: &Value) -> String {
    let entries = data["audit_log_entries"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if entries.is_empty() {
        return "📜 Aucune entrée dans le journal d'audit".into();
    }
    let users: HashMap<&str, &str> = data["users"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|u| Some((u["id"].as_str()?, u["username"].as_str()?)))
        .collect();

    let mut lines = vec![format!("📜 **Journal d'audit** ({}) :", entries.len())];
    for e in entries {
        let id = e["id"].as_str().unwrap_or("");
        let date = js::snowflake_time(id).map(js::iso).unwrap_or_else(|| "?".into());
        let action = e["action_type"].as_u64().map(audit_action_label).unwrap_or_else(|| "INCONNUE".into());
        let actor = match e["user_id"].as_str() {
            Some(uid) => match users.get(uid) {
                Some(name) => format!("{name} (`{uid}`)"),
                None => format!("`{uid}`"),
            },
            None => "inconnu".into(),
        };
        let target = e["target_id"].as_str().map(|t| format!(" | Cible: `{t}`")).unwrap_or_default();
        let reason = e["reason"]
            .as_str()
            .filter(|r| !r.is_empty())
            .map(|r| format!(" | Raison: {r}"))
            .unwrap_or_default();
        lines.push(format!("• [{date}] **{action}** par {actor}{target}{reason}"));
    }
    lines.join("\n")
}

fn parse_entity_type(args: &Value) -> Option<u64> {
    let v = args.get("entityType").or_else(|| args.get("entity_type"))?;
    if let Some(n) = v.as_u64() {
        return matches!(n, ENTITY_STAGE..=ENTITY_EXTERNAL).then_some(n);
    }
    match v.as_str()?.to_ascii_lowercase().as_str() {
        "stage" | "1" => Some(ENTITY_STAGE),
        "voice" | "2" => Some(ENTITY_VOICE),
        "external" | "3" => Some(ENTITY_EXTERNAL),
        _ => None,
    }
}

fn parse_event_status(args: &Value) -> Option<u64> {
    let v = args.get("status")?;
    if let Some(n) = v.as_u64() {
        return (1..=4).contains(&n).then_some(n);
    }
    match v.as_str()?.to_ascii_lowercase().as_str() {
        "scheduled" | "1" => Some(1),
        "active" | "2" => Some(2),
        "completed" | "3" => Some(3),
        "canceled" | "cancelled" | "4" => Some(4),
        _ => None,
    }
}

fn build_event_create_payload(args: &Value) -> Result<std::result::Result<Value, String>> {
    let Some(name) = js::text(args, "name") else {
        return Ok(Err("❌ name requis pour creer un événement".into()));
    };
    let Some(start) = js::text(args, "scheduledStartTime").or_else(|| js::text(args, "scheduled_start_time")) else {
        return Ok(Err("❌ scheduledStartTime requis pour creer un événement".into()));
    };
    let entity_type = parse_entity_type(args).unwrap_or_else(|| {
        if js::text(args, "channelId").or_else(|| js::text(args, "channel_id")).is_some() {
            ENTITY_VOICE
        } else {
            ENTITY_EXTERNAL
        }
    });
    let privacy = js::uint(args, "privacyLevel")
        .or_else(|| js::uint(args, "privacy_level"))
        .unwrap_or(PRIVACY_GUILD_ONLY);

    let mut body = Map::new();
    body.insert("name".into(), json!(name));
    body.insert("scheduled_start_time".into(), json!(start));
    body.insert("entity_type".into(), json!(entity_type));
    body.insert("privacy_level".into(), json!(privacy));

    if let Some(desc) = js::text(args, "description") {
        body.insert("description".into(), json!(desc));
    }
    if let Some(end) = js::text(args, "scheduledEndTime").or_else(|| js::text(args, "scheduled_end_time")) {
        body.insert("scheduled_end_time".into(), json!(end));
    }
    if let Some(cid) = js::text(args, "channelId").or_else(|| js::text(args, "channel_id")) {
        body.insert("channel_id".into(), json!(snowflake(cid)?));
    }
    if let Some(loc) = js::text(args, "location") {
        body.insert("entity_metadata".into(), json!({ "location": loc }));
    }
    Ok(Ok(Value::Object(body)))
}

fn build_event_edit_payload(args: &Value) -> Result<Value> {
    let mut body = Map::new();
    if let Some(name) = js::text(args, "name").or_else(|| js::text(args, "newName")) {
        body.insert("name".into(), json!(name));
    }
    if let Some(desc) = js::text(args, "description") {
        body.insert("description".into(), json!(desc));
    }
    if let Some(start) = js::text(args, "scheduledStartTime").or_else(|| js::text(args, "scheduled_start_time")) {
        body.insert("scheduled_start_time".into(), json!(start));
    }
    if let Some(end) = js::text(args, "scheduledEndTime").or_else(|| js::text(args, "scheduled_end_time")) {
        body.insert("scheduled_end_time".into(), json!(end));
    }
    if let Some(et) = parse_entity_type(args) {
        body.insert("entity_type".into(), json!(et));
    }
    if let Some(privacy) = js::uint(args, "privacyLevel").or_else(|| js::uint(args, "privacy_level")) {
        body.insert("privacy_level".into(), json!(privacy));
    }
    if let Some(cid) = js::text(args, "channelId").or_else(|| js::text(args, "channel_id")) {
        body.insert("channel_id".into(), json!(snowflake(cid)?));
    }
    if let Some(loc) = js::text(args, "location") {
        body.insert("entity_metadata".into(), json!({ "location": loc }));
    }
    if let Some(status) = parse_event_status(args) {
        body.insert("status".into(), json!(status));
    }
    Ok(Value::Object(body))
}

fn format_events(list: &[Value]) -> String {
    if list.is_empty() {
        return "📅 Aucun événement planifié".into();
    }
    let mut lines = vec![format!("📅 **Événements planifiés** ({}) :", list.len())];
    for ev in list {
        let id = ev["id"].as_str().unwrap_or("?");
        let name = ev["name"].as_str().unwrap_or("sans-nom");
        let start = ev["scheduled_start_time"].as_str().and_then(js::iso_from).unwrap_or_else(|| "?".into());
        let kind = match ev["entity_type"].as_u64() {
            Some(ENTITY_STAGE) => "stage",
            Some(ENTITY_VOICE) => "voice",
            Some(ENTITY_EXTERNAL) => "external",
            _ => "autre",
        };
        let status = match ev["status"].as_u64() {
            Some(1) => "planifié",
            Some(2) => "actif",
            Some(3) => "terminé",
            Some(4) => "annulé",
            _ => "?",
        };
        let count = ev["user_count"].as_u64().map(|n| format!(" | {n} intéressé(s)")).unwrap_or_default();
        let place = ev["entity_metadata"]["location"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|l| format!(" | Lieu: {l}"))
            .or_else(|| ev["channel_id"].as_str().map(|c| format!(" | Canal: `{c}`")))
            .unwrap_or_default();
        lines.push(format!("• **{name}** (`{id}`) — {start} | {kind} | {status}{count}{place}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chemin_audit_log() {
        let p = build_audit_log_path(
            "123",
            &json!({ "limit": 50, "actionType": 22, "userId": "456789012345678901" }),
        )
        .unwrap();
        assert_eq!(p, "/guilds/123/audit-logs?limit=50&action_type=22&user_id=456789012345678901");

        let capped = build_audit_log_path("123", &json!({ "limit": 500 })).unwrap();
        assert_eq!(capped, "/guilds/123/audit-logs?limit=100");

        assert!(build_audit_log_path("123", &json!({ "userId": "bad/id" })).is_err());
    }

    #[test]
    fn formatage_audit_log() {
        let data = json!({
            "users": [{ "id": "10", "username": "modo" }],
            "audit_log_entries": [{
                "id": "175928847299117063",
                "action_type": 22,
                "user_id": "10",
                "target_id": "20",
                "reason": "Spam"
            }]
        });
        let out = format_audit_logs(&data);
        assert!(out.contains("2016-04-30T11:18:25.796Z"));
        assert!(out.contains("MEMBER_BAN_ADD"));
        assert!(out.contains("modo (`10`)"));
        assert!(out.contains("Cible: `20`"));
        assert!(out.contains("Raison: Spam"));
    }

    #[test]
    fn payloads_evenements() {
        let ext = build_event_create_payload(&json!({
            "name": "Meetup",
            "description": "Soirée communauté",
            "scheduledStartTime": "2026-06-01T18:00:00Z",
            "scheduledEndTime": "2026-06-01T20:00:00Z",
            "entityType": "external",
            "location": "Paris"
        }))
        .unwrap()
        .unwrap();
        assert_eq!(ext["entity_type"], 3);
        assert_eq!(ext["privacy_level"], 2);
        assert_eq!(ext["entity_metadata"]["location"], "Paris");

        let voice = build_event_create_payload(&json!({
            "name": "Vocal",
            "scheduledStartTime": "2026-06-02T18:00:00Z",
            "entityType": "voice",
            "channelId": "111222333444555666"
        }))
        .unwrap()
        .unwrap();
        assert_eq!(voice["entity_type"], 2);
        assert_eq!(voice["channel_id"], "111222333444555666");

        let edit = build_event_edit_payload(&json!({
            "name": "Meetup v2",
            "status": "active",
            "entityType": "stage"
        }))
        .unwrap();
        assert_eq!(edit, json!({ "name": "Meetup v2", "entity_type": 1, "status": 2 }));
    }

    #[test]
    fn formatage_evenements() {
        let list = vec![json!({
            "id": "555",
            "name": "Conférence",
            "scheduled_start_time": "2026-06-01T18:00:00+00:00",
            "entity_type": 3,
            "status": 1,
            "user_count": 42,
            "entity_metadata": { "location": "En ligne" }
        })];
        let out = format_events(&list);
        assert!(out.contains("**Conférence** (`555`)"));
        assert!(out.contains("2026-06-01T18:00:00.000Z"));
        assert!(out.contains("external | planifié | 42 intéressé(s) | Lieu: En ligne"));
    }
}
