//! Résolution cross-canal de messages Discord et suivi de références.

use crate::{App, Error, Result, app, js};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::{
    collections::HashSet,
    future::Future,
    pin::Pin,
    sync::{Arc, LazyLock},
};

static DISCORD_URL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)https?://(?:canary\.|ptb\.)?discord(?:app)?\.com/channels/(\d+|@me)/(\d+)/(\d+)")
        .expect("regex URL Discord valide")
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageLocation {
    pub guild_id: Option<String>,
    pub channel_id: String,
    pub message_id: String,
}

impl MessageLocation {
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        if let Some(g) = &self.guild_id {
            m.insert("guildId".into(), json!(g));
        }
        m.insert("channelId".into(), json!(self.channel_id));
        m.insert("messageId".into(), json!(self.message_id));
        Value::Object(m)
    }
}

pub struct ResolveInput<'a> {
    pub message_url: Option<&'a str>,
    pub channel_id: Option<&'a str>,
    pub message_id: Option<&'a str>,
    pub guild_id: Option<&'a str>,
    pub follow_references: bool,
    pub max_depth: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveError {
    pub code: &'static str,
    pub message: String,
    pub source: Option<(Option<String>, Option<String>)>,
}

/// Point d'entrée de l'outil MCP `resolve_message`.
pub async fn run(app: &Arc<App>, args: &Value) -> Result<String> {
    match run_inner(app, args).await {
        Ok(s) => Ok(s),
        Err(e) => Ok(format!("❌ Erreur: {e}")),
    }
}

async fn run_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let input = ResolveInput {
        message_url: js::text(args, "messageUrl"),
        channel_id: js::text(args, "channelId"),
        message_id: js::text(args, "messageId"),
        guild_id: None,
        follow_references: args.get("followReferences").and_then(Value::as_bool).unwrap_or(true),
        max_depth: js::uint(args, "maxDepth").unwrap_or(3) as usize,
    };

    match resolve_discord_message(app, input).await {
        Err(err) => Ok(format_resolve_error(&err)),
        Ok(result) => Ok(format!(
            "🔗 **MESSAGE RÉSOLU**\n\n```json\n{}\n```",
            serde_json::to_string_pretty(&result)?
        )),
    }
}

/// Extrait `{ guild_id, channel_id, message_id }` depuis une URL de message Discord.
pub fn parse_discord_message_url(url: &str) -> Option<MessageLocation> {
    let caps = DISCORD_URL_RE.captures(url)?;
    let guild_raw = caps.get(1)?.as_str();
    let guild_id = if guild_raw.eq_ignore_ascii_case("@me") {
        None
    } else {
        Some(guild_raw.to_string())
    };
    Some(MessageLocation {
        guild_id,
        channel_id: caps.get(2)?.as_str().to_string(),
        message_id: caps.get(3)?.as_str().to_string(),
    })
}

/// Extrait les URLs Discord uniques depuis le contenu, les embeds et les composants.
pub fn extract_discord_message_urls(
    content: Option<&str>,
    embeds: Option<&[Value]>,
    components: Option<&[Value]>,
) -> Vec<String> {
    let mut urls = Vec::new();
    let mut seen = HashSet::new();
    let mut scan = |text: &str| {
        for m in DISCORD_URL_RE.find_iter(text) {
            let s = m.as_str().to_string();
            if seen.insert(s.clone()) {
                urls.push(s);
            }
        }
    };

    if let Some(c) = content {
        scan(c);
    }
    if let Some(embeds) = embeds {
        for e in embeds {
            if let Some(u) = e["url"].as_str() {
                scan(u);
            }
            if let Some(d) = e["description"].as_str() {
                scan(d);
            }
            if let Some(fields) = e["fields"].as_array() {
                for f in fields {
                    if let Some(v) = f["value"].as_str() {
                        scan(v);
                    }
                    if let Some(n) = f["name"].as_str() {
                        scan(n);
                    }
                }
            }
        }
    }
    if let Some(rows) = components {
        for row in rows {
            if let Some(comps) = row["components"].as_array() {
                for c in comps {
                    if let Some(u) = c["url"].as_str() {
                        scan(u);
                    }
                }
            }
        }
    }
    urls
}

/// Sérialise un message brut de l'API REST Discord v10 au format enrichi de la version Node.
pub fn serialize_full_message(message: &Value, fallback_guild_id: Option<&str>) -> Value {
    let id = message["id"].as_str().unwrap_or("");
    let channel_id = message["channel_id"]
        .as_str()
        .or_else(|| message["channelId"].as_str())
        .unwrap_or("");
    let guild_id = message["guild_id"]
        .as_str()
        .or_else(|| message["guildId"].as_str())
        .filter(|s| !s.is_empty())
        .or(fallback_guild_id);
    let msg_type = message["type"].as_u64().unwrap_or(0);
    let content = message["content"].as_str().unwrap_or("");
    let url = format!("https://discord.com/channels/{}/{channel_id}/{id}", guild_id.unwrap_or("@me"));

    let mut author = Map::new();
    let author_obj = &message["author"];
    author.insert("id".into(), json!(author_obj["id"].as_str().unwrap_or("")));
    author.insert("username".into(), json!(author_obj["username"].as_str().unwrap_or("")));
    if author_obj.is_object() {
        author.insert("bot".into(), json!(author_obj["bot"].as_bool().unwrap_or(false)));
    }

    let snapshots = serialize_snapshots(message);
    let embeds = serialize_embeds(message);
    let embed_count = embeds.len();
    let attachments = serialize_attachments(message);
    let components = serialize_components(message);

    // Ordre des clés identique à serializeFullMessage() dans resolveMessage.ts.
    let mut out = Map::new();
    out.insert("id".into(), json!(id));
    out.insert("channelId".into(), json!(channel_id));
    out.insert("type".into(), json!(msg_type));
    out.insert("content".into(), json!(content));
    out.insert("url".into(), json!(url));
    out.insert("author".into(), Value::Object(author));
    out.insert("messageSnapshots".into(), Value::Array(snapshots));
    out.insert("embeds".into(), Value::Array(embeds));
    out.insert("embedCount".into(), json!(embed_count));
    out.insert("attachments".into(), Value::Array(attachments));
    out.insert("components".into(), Value::Array(components));

    if let Some(g) = guild_id {
        out.insert("guildId".into(), json!(g));
    }

    let ref_obj = if message["message_reference"].is_object() {
        &message["message_reference"]
    } else {
        &message["reference"]
    };
    let ref_ch = ref_obj["channel_id"].as_str().or_else(|| ref_obj["channelId"].as_str());
    let ref_msg = ref_obj["message_id"].as_str().or_else(|| ref_obj["messageId"].as_str());
    let ref_guild = ref_obj["guild_id"]
        .as_str()
        .or_else(|| ref_obj["guildId"].as_str())
        .filter(|s| !s.is_empty());
    if let (Some(rc), Some(rm)) = (ref_ch, ref_msg) {
        let mut r = Map::new();
        if let Some(rg) = ref_guild {
            r.insert("guildId".into(), json!(rg));
        }
        r.insert("channelId".into(), json!(rc));
        r.insert("messageId".into(), json!(rm));
        out.insert("reference".into(), Value::Object(r));
    }

    let referenced = if message["referenced_message"].is_object() {
        Some(&message["referenced_message"])
    } else if message["referencedMessage"].is_object() {
        Some(&message["referencedMessage"])
    } else {
        None
    };
    if let Some(ref_m) = referenced {
        out.insert("referencedMessage".into(), serialize_full_message(ref_m, ref_guild.or(guild_id)));
    }

    Value::Object(out)
}

fn serialize_snapshots(message: &Value) -> Vec<Value> {
    let arr = message["message_snapshots"]
        .as_array()
        .or_else(|| message["messageSnapshots"].as_array());
    let Some(items) = arr else { return Vec::new() };
    items
        .iter()
        .map(|s| {
            // L'API REST imbrique le contenu sous `s.message`; les objets déjà plats sont aussi tolérés.
            let src = if s["message"].is_object() { &s["message"] } else { s };
            json!({
                "content": src["content"].as_str().unwrap_or(""),
                "embeds": src["embeds"].as_array().cloned().unwrap_or_default(),
            })
        })
        .collect()
}

fn serialize_embeds(message: &Value) -> Vec<Value> {
    let Some(arr) = message["embeds"].as_array() else { return Vec::new() };
    arr.iter()
        .map(|e| {
            let mut m = Map::new();
            if let Some(t) = e["title"].as_str() {
                m.insert("title".into(), json!(t));
            }
            if let Some(d) = e["description"].as_str() {
                m.insert("description".into(), json!(d));
            }
            if let Some(c) = e["color"].as_u64() {
                m.insert("color".into(), json!(format!("#{c:06x}")));
            } else if let Some(c) = e["color"].as_str() {
                m.insert("color".into(), json!(c));
            }
            if let Some(u) = e["url"].as_str() {
                m.insert("url".into(), json!(u));
            }
            if let Some(a) = e["author"].as_object() {
                let mut am = Map::new();
                if let Some(n) = a.get("name").and_then(Value::as_str) {
                    am.insert("name".into(), json!(n));
                }
                if let Some(u) = a.get("url").and_then(Value::as_str) {
                    am.insert("url".into(), json!(u));
                }
                if let Some(i) = a
                    .get("icon_url")
                    .or_else(|| a.get("iconURL"))
                    .and_then(Value::as_str)
                {
                    am.insert("iconURL".into(), json!(i));
                }
                m.insert("author".into(), Value::Object(am));
            }
            if let Some(u) = e["thumbnail"]["url"].as_str() {
                m.insert("thumbnail".into(), json!({ "url": u }));
            }
            if let Some(u) = e["image"]["url"].as_str() {
                m.insert("image".into(), json!({ "url": u }));
            }
            if let Some(f) = e["footer"].as_object() {
                let mut fm = Map::new();
                if let Some(t) = f.get("text").and_then(Value::as_str) {
                    fm.insert("text".into(), json!(t));
                }
                if let Some(i) = f
                    .get("icon_url")
                    .or_else(|| f.get("iconURL"))
                    .and_then(Value::as_str)
                {
                    fm.insert("iconURL".into(), json!(i));
                }
                m.insert("footer".into(), Value::Object(fm));
            }
            if let Some(ts) = e["timestamp"].as_str() {
                m.insert("timestamp".into(), json!(ts));
            }
            let fields = e["fields"]
                .as_array()
                .map(|fs| {
                    fs.iter()
                        .map(|f| {
                            let mut fm = Map::new();
                            fm.insert("name".into(), json!(f["name"].as_str().unwrap_or("")));
                            fm.insert("value".into(), json!(f["value"].as_str().unwrap_or("")));
                            if let Some(inl) = f["inline"].as_bool() {
                                fm.insert("inline".into(), json!(inl));
                            }
                            Value::Object(fm)
                        })
                        .collect()
                })
                .unwrap_or_default();
            m.insert("fields".into(), Value::Array(fields));
            Value::Object(m)
        })
        .collect()
}

fn serialize_attachments(message: &Value) -> Vec<Value> {
    let Some(arr) = message["attachments"].as_array() else { return Vec::new() };
    arr.iter()
        .map(|a| {
            let mut m = Map::new();
            m.insert("id".into(), json!(a["id"].as_str().unwrap_or("")));
            let name = a["filename"].as_str().or_else(|| a["name"].as_str()).unwrap_or("");
            m.insert("name".into(), json!(name));
            m.insert("url".into(), json!(a["url"].as_str().unwrap_or("")));
            if let Some(ct) = a["content_type"].as_str().or_else(|| a["contentType"].as_str()) {
                m.insert("contentType".into(), json!(ct));
            }
            if let Some(sz) = a["size"].as_u64() {
                m.insert("size".into(), json!(sz));
            }
            Value::Object(m)
        })
        .collect()
}

fn serialize_components(message: &Value) -> Vec<Value> {
    let Some(rows) = message["components"].as_array() else { return Vec::new() };
    rows.iter()
        .map(|row| {
            let comps: Vec<Value> = row["components"]
                .as_array()
                .map(|cs| {
                    cs.iter()
                        .map(|c| {
                            let mut cm = Map::new();
                            if let Some(t) = c["type"].as_u64() {
                                cm.insert("type".into(), json!(t));
                            }
                            if let Some(l) = c["label"].as_str() {
                                cm.insert("label".into(), json!(l));
                            }
                            if let Some(s) = c["style"].as_u64() {
                                cm.insert("style".into(), json!(s));
                            }
                            if let Some(u) = c["url"].as_str() {
                                cm.insert("url".into(), json!(u));
                            }
                            if let Some(cid) = c["custom_id"].as_str().or_else(|| c["customId"].as_str()) {
                                cm.insert("customId".into(), json!(cid));
                            }
                            if let Some(emoji) = c["emoji"]["name"].as_str().or_else(|| c["emoji"].as_str()) {
                                cm.insert("emoji".into(), json!(emoji));
                            }
                            if let Some(dis) = c["disabled"].as_bool() {
                                cm.insert("disabled".into(), json!(dis));
                            }
                            Value::Object(cm)
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "type": row["type"],
                "components": comps,
            })
        })
        .collect()
}

/// Résout un message Discord et suit récursivement ses références si `follow_references` est vrai.
pub async fn resolve_discord_message(
    app: &App,
    input: ResolveInput<'_>,
) -> std::result::Result<Value, ResolveError> {
    let mut seen = HashSet::new();
    resolve_rec(
        app,
        input.message_url.map(str::to_string),
        input.channel_id.map(str::to_string),
        input.message_id.map(str::to_string),
        input.guild_id.map(str::to_string),
        input.follow_references,
        input.max_depth,
        0,
        &mut seen,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
fn resolve_rec<'a>(
    app: &'a App,
    message_url: Option<String>,
    channel_id: Option<String>,
    message_id: Option<String>,
    guild_id: Option<String>,
    follow_references: bool,
    max_depth: usize,
    depth: usize,
    seen: &'a mut HashSet<String>,
) -> Pin<Box<dyn Future<Output = std::result::Result<Value, ResolveError>> + Send + 'a>> {
    Box::pin(async move {
        let loc = if let Some(u) = message_url.filter(|s| !s.is_empty()) {
            match parse_discord_message_url(&u) {
                Some(parsed) => parsed,
                None => {
                    return Err(ResolveError {
                        code: "INVALID_MESSAGE_URL",
                        message: format!("URL Discord invalide: {u}"),
                        source: None,
                    });
                }
            }
        } else if let (Some(ch), Some(msg)) = (
            channel_id.filter(|s| !s.is_empty()),
            message_id.filter(|s| !s.is_empty()),
        ) {
            MessageLocation { guild_id, channel_id: ch, message_id: msg }
        } else {
            return Err(ResolveError {
                code: "INVALID_MESSAGE_URL",
                message: "Il faut soit messageUrl, soit (channelId + messageId)".into(),
                source: None,
            });
        };

        if depth > max_depth {
            return Err(ResolveError {
                code: "MAX_DEPTH",
                message: format!(
                    "Profondeur maximale ({max_depth}) atteinte — trop de références imbriquées"
                ),
                source: Some((Some(loc.channel_id), Some(loc.message_id))),
            });
        }

        let key = format!("{}:{}", loc.channel_id, loc.message_id);
        if !seen.insert(key.clone()) {
            return Err(ResolveError {
                code: "REFERENCE_CYCLE",
                message: format!("Cycle de référence détecté: {key} a déjà été visité"),
                source: Some((Some(loc.channel_id), Some(loc.message_id))),
            });
        }

        let (msg, ch_guild) = fetch_message_safe(app, &loc.channel_id, &loc.message_id).await?;
        let mut serialized = serialize_full_message(&msg, ch_guild.as_deref().or(loc.guild_id.as_deref()));

        if !follow_references {
            return Ok(serialized);
        }

        // 1. Suivre message_reference (réponse à un message, potentiellement dans un autre canal).
        let ref_pair = serialized["reference"]["channelId"]
            .as_str()
            .zip(serialized["reference"]["messageId"].as_str())
            .map(|(c, m)| (c.to_string(), m.to_string()));
        if let Some((ref_ch, ref_msg)) = ref_pair {
            match resolve_rec(
                app,
                None,
                Some(ref_ch.clone()),
                Some(ref_msg.clone()),
                None,
                true,
                max_depth,
                depth + 1,
                seen,
            )
            .await
            {
                Err(e) if matches!(e.code, "REFERENCE_CYCLE" | "MAX_DEPTH") => return Err(e),
                Err(_) => {}
                Ok(target) => {
                    if let Some(obj) = serialized.as_object_mut() {
                        obj.insert("resolvedTarget".into(), target);
                        obj.insert(
                            "resolutionChain".into(),
                            json!([
                                { "channelId": loc.channel_id, "messageId": loc.message_id },
                                { "channelId": ref_ch, "messageId": ref_msg },
                            ]),
                        );
                    }
                }
            }
            return Ok(serialized);
        }

        // 2. Suivre la première URL Discord trouvée dans le contenu, les embeds ou les boutons.
        let urls = extract_discord_message_urls(
            serialized["content"].as_str(),
            serialized["embeds"].as_array().map(Vec::as_slice),
            serialized["components"].as_array().map(Vec::as_slice),
        );
        if let Some(first_url) = urls.first() {
            match resolve_rec(
                app,
                Some(first_url.clone()),
                None,
                None,
                None,
                true,
                max_depth,
                depth + 1,
                seen,
            )
            .await
            {
                Err(e) if matches!(e.code, "REFERENCE_CYCLE" | "MAX_DEPTH") => return Err(e),
                Err(_) => {}
                Ok(target) => {
                    let mut chain = vec![json!({
                        "channelId": loc.channel_id,
                        "messageId": loc.message_id,
                    })];
                    if let Some(parsed) = parse_discord_message_url(first_url) {
                        chain.push(parsed.to_json());
                    }
                    if let Some(obj) = serialized.as_object_mut() {
                        obj.insert("resolvedTarget".into(), target);
                        obj.insert("resolutionChain".into(), Value::Array(chain));
                    }
                }
            }
        }

        Ok(serialized)
    })
}

async fn fetch_message_safe(
    app: &App,
    channel_id: &str,
    message_id: &str,
) -> std::result::Result<(Value, Option<String>), ResolveError> {
    let channel = app
        .channel(channel_id)
        .await
        .map_err(|e| map_discord_error(e, channel_id, message_id))?;
    if !app::is_sendable(&channel) {
        return Err(ResolveError {
            code: "CHANNEL_NOT_TEXT_BASED",
            message: format!("Le canal {channel_id} n'est pas un canal textuel"),
            source: Some((Some(channel_id.to_string()), Some(message_id.to_string()))),
        });
    }
    let ch_guild = channel["guild_id"].as_str().map(str::to_string);
    let message = app
        .message(channel_id, message_id)
        .await
        .map_err(|e| map_discord_error(e, channel_id, message_id))?;
    Ok((message, ch_guild))
}

fn map_discord_error(err: Error, channel_id: &str, message_id: &str) -> ResolveError {
    let source = Some((Some(channel_id.to_string()), Some(message_id.to_string())));
    match err.code {
        Some(10003) => ResolveError {
            code: "CHANNEL_NOT_FOUND",
            message: format!("Canal introuvable: {channel_id}"),
            source,
        },
        Some(10008) => ResolveError {
            code: "MESSAGE_NOT_FOUND",
            message: format!("Message introuvable: {message_id} dans {channel_id}"),
            source,
        },
        Some(50001) | Some(50009) => ResolveError {
            code: "MISSING_ACCESS",
            message: format!(
                "Accès refusé au canal {channel_id} (le bot n'a pas la permission ViewChannel)"
            ),
            source,
        },
        Some(10009) => ResolveError {
            code: "MISSING_HISTORY_PERMISSION",
            message: format!("Le bot n'a pas la permission ReadMessageHistory dans {channel_id}"),
            source,
        },
        _ => ResolveError {
            code: "UNKNOWN_ERROR",
            message: if err.message.is_empty() { "Erreur inconnue".into() } else { err.message },
            source,
        },
    }
}

/// Formate une `ResolveError` au format structuré identique à Node.
pub fn format_resolve_error(error: &ResolveError) -> String {
    let source_str = match &error.source {
        Some((ch, msg)) => format!(
            " (channelId: {}, messageId: {})",
            ch.as_deref().unwrap_or("?"),
            msg.as_deref().unwrap_or("?")
        ),
        None => String::new(),
    };
    format!("❌ [{}] {}{source_str}", error.code, error.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_urls_discord() {
        let loc = parse_discord_message_url("https://discord.com/channels/111/222/333").unwrap();
        assert_eq!(
            loc,
            MessageLocation {
                guild_id: Some("111".into()),
                channel_id: "222".into(),
                message_id: "333".into(),
            }
        );

        let dm = parse_discord_message_url("https://canary.discordapp.com/channels/@me/444/555").unwrap();
        assert_eq!(dm.guild_id, None);
        assert_eq!(dm.channel_id, "444");
        assert_eq!(dm.message_id, "555");

        let ptb = parse_discord_message_url("http://ptb.discord.com/channels/1/2/3").unwrap();
        assert_eq!(ptb.guild_id.as_deref(), Some("1"));

        assert!(parse_discord_message_url("https://example.com/channels/1/2/3").is_none());
    }

    #[test]
    fn extraction_urls_multi_sources_dedupliquee() {
        let content = "Voir https://discord.com/channels/1/2/3 et https://discord.com/channels/1/2/3";
        let embeds = vec![json!({
            "url": "https://ptb.discord.com/channels/1/2/4",
            "description": "lien https://discord.com/channels/1/2/5",
            "fields": [{"name": "https://discord.com/channels/1/2/6", "value": "x"}]
        })];
        let comps = vec![json!({
            "type": 1,
            "components": [{"type": 2, "url": "https://canary.discord.com/channels/@me/2/7"}]
        })];
        let urls = extract_discord_message_urls(Some(content), Some(&embeds), Some(&comps));
        assert_eq!(
            urls,
            vec![
                "https://discord.com/channels/1/2/3",
                "https://ptb.discord.com/channels/1/2/4",
                "https://discord.com/channels/1/2/5",
                "https://discord.com/channels/1/2/6",
                "https://canary.discord.com/channels/@me/2/7",
            ]
        );
    }

    #[test]
    fn serialisation_message_rest_complete() {
        let raw = json!({
            "id": "900",
            "channel_id": "200",
            "type": 19,
            "content": "Salut",
            "author": { "id": "10", "username": "alice", "bot": false },
            "message_reference": { "guild_id": "100", "channel_id": "201", "message_id": "899" },
            "embeds": [{
                "title": "Titre",
                "color": 0x00ff00,
                "author": { "name": "Bot", "icon_url": "https://img/a.png" },
                "footer": { "text": "Pied", "icon_url": "https://img/f.png" },
                "fields": [{ "name": "K", "value": "V", "inline": true }]
            }],
            "attachments": [{
                "id": "55",
                "filename": "doc.pdf",
                "url": "https://cdn/doc.pdf",
                "content_type": "application/pdf",
                "size": 1234
            }],
            "components": [{
                "type": 1,
                "components": [{
                    "type": 2,
                    "label": "Go",
                    "style": 1,
                    "custom_id": "btn_go",
                    "emoji": { "name": "🚀" },
                    "disabled": false
                }]
            }]
        });

        let out = serialize_full_message(&raw, Some("100"));
        assert_eq!(out["url"], "https://discord.com/channels/100/200/900");
        assert_eq!(out["guildId"], "100");
        assert_eq!(out["embedCount"], 1);
        assert_eq!(out["embeds"][0]["color"], "#00ff00");
        assert_eq!(out["embeds"][0]["author"]["iconURL"], "https://img/a.png");
        assert_eq!(out["embeds"][0]["footer"]["iconURL"], "https://img/f.png");
        assert_eq!(out["attachments"][0]["name"], "doc.pdf");
        assert_eq!(out["attachments"][0]["contentType"], "application/pdf");
        assert_eq!(out["components"][0]["components"][0]["customId"], "btn_go");
        assert_eq!(out["components"][0]["components"][0]["emoji"], "🚀");
        assert_eq!(out["reference"]["messageId"], "899");
    }

    #[test]
    fn format_erreur_structuree() {
        let e1 = ResolveError {
            code: "MESSAGE_NOT_FOUND",
            message: "Message introuvable: 2 dans 1".into(),
            source: Some((Some("1".into()), Some("2".into()))),
        };
        assert_eq!(
            format_resolve_error(&e1),
            "❌ [MESSAGE_NOT_FOUND] Message introuvable: 2 dans 1 (channelId: 1, messageId: 2)"
        );

        let e2 = ResolveError {
            code: "INVALID_MESSAGE_URL",
            message: "URL Discord invalide: x".into(),
            source: None,
        };
        assert_eq!(format_resolve_error(&e2), "❌ [INVALID_MESSAGE_URL] URL Discord invalide: x");
    }
}
