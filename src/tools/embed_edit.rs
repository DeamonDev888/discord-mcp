//! Outil MCP `discord_embed_manage` (`lister`, `details`, `modifier`, `themes`).

use crate::{
    App, Result, app, js,
    tools::resolve::{self, ResolveInput},
};
use chrono::{DateTime, Local, Utc};
use serde_json::{Map, Value, json};
use std::{fmt::Write as _, sync::Arc};

/// Catalogue des 24 thèmes officiels de `creer_embed` (même ordre que `VALID_THEMES` côté Node).
const THEMES: &[(&str, &str, &str, &str)] = &[
    ("data_report", "Rapport de données", "#2F3136", "Dashboards, analytics, métriques"),
    ("status_update", "Status service", "#2ECC71", "Statut système, santé services"),
    ("product_showcase", "Vitrine produit", "#3498DB", "Démo, feature highlight"),
    ("leaderboard", "Classement", "#F1C40F", "Top X, ranking"),
    ("tech_announcement", "Annonce tech", "#9B59B6", "Releases, changelogs"),
    ("social_feed", "Feed social", "#EB459E", "Posts, activité communauté"),
    ("dashboard", "Dashboard", "#1ABC9C", "Métriques live"),
    ("noel", "Noël", "#C0392B", "Saison festive"),
    ("minimal", "Minimal", "#95A5A6", "Sobre, lisible"),
    ("cyber_code", "Cyber Code", "#00FF00", "Code, terminal, dev"),
    ("cyberpunk", "Cyberpunk", "#FF00FF", "Futuriste dystopique"),
    ("gaming", "Gaming", "#E74C3C", "Jeux, esport"),
    ("corporate", "Corporate", "#34495E", "Pro, B2B"),
    ("sunset", "Sunset", "#E67E22", "Chill, événement"),
    ("ocean", "Ocean", "#006994", "Calme, pro aquatique"),
    ("halloween", "Halloween", "#D35400", "Saison horreur"),
    ("vector_pg", "Vector PG", "#16A085", "BD, illustration"),
    ("claude_code", "Claude Code", "#D97706", "Code IA, assistant dev"),
    ("mcp", "MCP", "#0EA5E9", "Model Context Protocol"),
    ("sentinel_alpha", "Sentinel Alpha", "#FFD700", "🚨 Trading signals"),
    ("deep_logic", "Deep Logic", "#2C3E50", "Raisonnement, analysis"),
    ("matrix_rain", "Matrix Rain", "#00FF41", "🕶️ Hacker, ASCII art"),
    ("trading_master", "Trading Master", "#00FF85", "💰 Finance, momentum"),
    ("nebula_vision", "Nebula Vision", "#8E44AD", "🌌 AI vision"),
];

/// Dispatcher de l'outil unifié `discord_embed_manage`.
pub async fn manage(app: &Arc<App>, args: &Value) -> Result<String> {
    match manage_inner(app, args).await {
        Ok(s) => Ok(s),
        Err(e) => {
            tracing::error!("❌ [discord_embed_manage] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

async fn manage_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    match args["action"].as_str().unwrap_or("") {
        "lister" => {
            if js::text(args, "channelId").is_none() {
                return Ok("❌ channelId requis pour lister les embeds".into());
            }
            list_embeds(app, args).await
        }
        "details" | "obtenir" => {
            if js::text(args, "messageId").is_none() && js::text(args, "messageUrl").is_none() {
                return Ok("❌ messageId ou messageUrl requis pour obtenir les détails".into());
            }
            get_embed_details(app, args).await
        }
        "modifier" => {
            if js::text(args, "messageId").is_none() {
                return Ok("❌ messageId requis pour modifier un embed".into());
            }
            let normalized = normalize_modifier_args(args);
            update_embed(app, &normalized).await
        }
        "themes" => Ok(build_themes_catalog()),
        _ => Ok("❌ Action embed invalide".into()),
    }
}

/// Outil MCP `list_embeds` (et action `lister` de `gestion_embeds`).
pub async fn list_embeds(app: &Arc<App>, args: &Value) -> Result<String> {
    match list_embeds_inner(app, args).await {
        Ok(s) => Ok(s),
        Err(e) => Ok(format!("❌ Erreur: {e}")),
    }
}

async fn list_embeds_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let channel_id = args["channelId"].as_str().unwrap_or("");
    let limit = js::uint(args, "limit").unwrap_or(50);

    let channel = app.channel(channel_id).await?;
    if !app::is_sendable(&channel) {
        return Ok("❌ Canal invalide ou inaccessible".into());
    }

    let path = format!("/channels/{}/messages?limit={limit}", app::snowflake(channel_id)?);
    let msgs = app.rest.get(&path).await?;
    let list = msgs.as_array().map(Vec::as_slice).unwrap_or(&[]);
    Ok(format_list_embeds(list, channel_id, channel["guild_id"].as_str(), limit))
}

/// Outil MCP `get_embed_details` (et action `obtenir` de `gestion_embeds`).
pub async fn get_embed_details(app: &Arc<App>, args: &Value) -> Result<String> {
    match get_embed_details_inner(app, args).await {
        Ok(s) => Ok(s),
        Err(e) => Ok(format!("❌ Erreur: {e}")),
    }
}

async fn get_embed_details_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let embed_index = js::uint(args, "embedIndex").unwrap_or(0) as usize;
    let follow_references = args.get("followReferences").and_then(Value::as_bool).unwrap_or(true);

    let resolved = match resolve::resolve_discord_message(
        app,
        ResolveInput {
            message_url: js::text(args, "messageUrl"),
            channel_id: js::text(args, "channelId"),
            message_id: js::text(args, "messageId"),
            guild_id: None,
            follow_references,
            max_depth: 5,
        },
    )
    .await
    {
        Ok(v) => v,
        Err(err) => return Ok(resolve::format_resolve_error(&err)),
    };

    let Some((message, embed, idx)) = find_embed_source(&resolved, embed_index) else {
        let ch = resolved["channelId"].as_str().unwrap_or("");
        let id = resolved["id"].as_str().unwrap_or("");
        return Ok(format!(
            "❌ [NO_EMBED] Le message existe mais ne contient aucun embed (channelId: {ch}, messageId: {id})"
        ));
    };

    let details = build_embed_details(&resolved, message, embed, idx);
    format_embed_details(&details)
}

/// Outil MCP `update_embed` (et action `modifier` de `gestion_embeds`).
pub async fn update_embed(app: &Arc<App>, args: &Value) -> Result<String> {
    match update_embed_inner(app, args).await {
        Ok(s) => Ok(s),
        Err(e) => Ok(format!("❌ Erreur: {e}")),
    }
}

async fn update_embed_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let channel_id = args["channelId"].as_str().unwrap_or("");
    let message_id = args["messageId"].as_str().unwrap_or("");
    let embed_index = js::uint(args, "embedIndex").unwrap_or(0) as usize;

    let channel = app.channel(channel_id).await?;
    if !app::is_sendable(&channel) {
        return Ok("❌ Canal invalide ou inaccessible".into());
    }

    let message = app.message(channel_id, message_id).await?;
    let existing_embeds = message["embeds"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let Some(existing) = existing_embeds.get(embed_index) else {
        return Ok(format!("❌ Embed introuvable à l'index {embed_index} dans le message"));
    };

    let updated = build_updated_embed(existing, args)?;
    let mut embeds: Vec<Value> = existing_embeds.to_vec();
    embeds[embed_index] = updated;

    app.edit_message(channel_id, message_id, &json!({ "embeds": embeds }), &[]).await?;
    Ok(format_update_response(message_id, embed_index, args))
}

fn normalize_modifier_args(args: &Value) -> Value {
    let mut out = args.clone();
    if let Some(obj) = out.as_object_mut() {
        for (alias, target) in [
            ("newTitle", "title"),
            ("newDescription", "description"),
            ("newColor", "color"),
        ] {
            if !obj.contains_key(target)
                && let Some(v) = obj.get(alias).cloned()
            {
                obj.insert(target.into(), v);
            }
        }
    }
    out
}

fn build_themes_catalog() -> String {
    let mut out = format!(
        "🎨 CATALOGUE DES {} THEMES D'EMBED\n\n\
         ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\
         THÈMES SUPPORTÉS PAR creer_embed (source: VALID_THEMES dans embeds.ts)\n\
         ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\n",
        THEMES.len()
    );
    let lines: Vec<String> = THEMES
        .iter()
        .map(|(id, name, color, usage)| {
            format!("• {} — {name} ({color})\n                  Usage: {usage}", js::pad_end(id, 20))
        })
        .collect();
    out.push_str(&lines.join("\n"));
    out.push_str(
        "\n\n\
         ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\
         UTILISATION\n\
         ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\n\
         Passez le nom du theme au paramètre 'theme' lors de la creation:\n\
         {\n  \
           \"action\": \"creer\",\n  \
           \"channelId\": \"123\",\n  \
           \"title\": \"Mon titre\",\n  \
           \"description\": \"Ma description\",\n  \
           \"theme\": \"minimal\"\n\
         }\n\n\
         NOTE: Le theme definit la COULEUR de la barre latérale gauche + le formatage.\n\
         Pour le reste (titre, description, image, etc.), utilisez les autres parametres.",
    );
    out
}

fn format_fr_timestamp(msg: &Value) -> String {
    let dt = msg["timestamp"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Utc))
        .or_else(|| msg["id"].as_str().and_then(js::snowflake_time));
    match dt {
        Some(t) => t.with_timezone(&Local).format("%d/%m/%Y %H:%M:%S").to_string(),
        None => String::new(),
    }
}

fn format_list_embeds(messages: &[Value], channel_id: &str, guild_id: Option<&str>, limit: u64) -> String {
    struct Entry {
        message_id: String,
        url: String,
        timestamp: String,
        title: Option<String>,
        author_name: Option<String>,
        color: Option<String>,
        thumbnail: Option<String>,
        image: Option<String>,
        footer_text: Option<String>,
        description: Option<String>,
        fields_count: usize,
        buttons_count: Option<usize>,
    }

    let mut entries = Vec::new();
    for msg in messages {
        let Some(embeds) = msg["embeds"].as_array() else { continue };
        if embeds.is_empty() {
            continue;
        }
        let msg_id = msg["id"].as_str().unwrap_or("");
        let msg_url = format!(
            "https://discord.com/channels/{}/{channel_id}/{msg_id}",
            guild_id.unwrap_or("@me")
        );
        let timestamp = format_fr_timestamp(msg);
        let buttons_count = msg["components"].as_array().filter(|a| !a.is_empty()).map(|rows| {
            rows.iter()
                .map(|r| r["components"].as_array().map(Vec::len).unwrap_or(0))
                .sum()
        });

        for embed in embeds {
            let description = embed["description"].as_str().filter(|s| !s.is_empty()).map(|d| {
                if js::len(d) > 200 {
                    format!("{}...", js::truncate(d, 200))
                } else {
                    d.to_string()
                }
            });
            let url = embed["url"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| msg_url.clone());
            entries.push(Entry {
                message_id: msg_id.to_string(),
                url,
                timestamp: timestamp.clone(),
                title: embed["title"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
                author_name: embed["author"]["name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                color: embed["color"]
                    .as_u64()
                    .filter(|&c| c != 0)
                    .map(|c| format!("#{c:06x}")),
                thumbnail: embed["thumbnail"]["url"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                image: embed["image"]["url"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                footer_text: embed["footer"]["text"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                description,
                fields_count: embed["fields"].as_array().map(Vec::len).unwrap_or(0),
                buttons_count,
            });
        }
    }

    if entries.is_empty() {
        return format!("ℹ️ Aucun embed trouvé dans les {limit} derniers messages du channel.");
    }

    let mut response = format!("📊 **{} embed(s) trouvé(s)** dans le channel:\n\n", entries.len());
    for (i, e) in entries.iter().enumerate() {
        let _ = writeln!(response, "**#{} - Message ID: `{}`**", i + 1, e.message_id);
        if let Some(v) = &e.title {
            let _ = writeln!(response, "📌 **Titre:** {v}");
        }
        if let Some(v) = &e.author_name {
            let _ = writeln!(response, "👤 **Auteur:** {v}");
        }
        if let Some(v) = &e.color {
            let _ = writeln!(response, "🎨 **Couleur:** {v}");
        }
        if let Some(v) = &e.thumbnail {
            let _ = writeln!(response, "🖼️ **Thumbnail:** {v}");
        }
        if let Some(v) = &e.image {
            let _ = writeln!(response, "🖼️ **Image:** {v}");
        }
        if let Some(v) = &e.footer_text {
            let _ = writeln!(response, "📝 **Footer:** {v}");
        }
        if let Some(v) = &e.description {
            let _ = writeln!(response, "📄 **Description:** {v}");
        }
        if e.fields_count > 0 {
            let _ = writeln!(response, "📋 **Champs:** {}", e.fields_count);
        }
        if let Some(n) = e.buttons_count {
            let _ = writeln!(response, "🔘 **Boutons:** {n}");
        }
        let _ = writeln!(response, "🔗 **URL:** {}", e.url);
        let _ = writeln!(response, "📅 **Date:** {}", e.timestamp);
        response.push('\n');
    }

    response.push_str(
        "\n💡 **Utilisez `gestion_embeds {action: \"obtenir\", messageId: ...}` pour voir les détails complets**",
    );
    response.push_str(
        "\n💡 **Utilisez `gestion_embeds {action: \"modifier\", messageId: ..., ...}` pour modifier l'embed**",
    );
    response
}

fn find_embed_source(serialized: &Value, requested_index: usize) -> Option<(&Value, &Value, usize)> {
    if let Some(embeds) = serialized["embeds"].as_array()
        && !embeds.is_empty()
    {
        if let Some(e) = embeds.get(requested_index) {
            return Some((serialized, e, requested_index));
        }
        if let Some(e) = embeds.first() {
            return Some((serialized, e, 0));
        }
    }

    let target = serialized.get("resolvedTarget")?;
    if let Some(embeds) = target["embeds"].as_array()
        && !embeds.is_empty()
    {
        if let Some(e) = embeds.get(requested_index) {
            return Some((target, e, requested_index));
        }
        if let Some(e) = embeds.first() {
            return Some((target, e, 0));
        }
    }
    None
}

fn build_embed_details(resolved: &Value, message: &Value, embed: &Value, embed_index: usize) -> Value {
    let mut details = Map::new();
    details.insert("messageId".into(), message["id"].clone());
    details.insert("channelId".into(), message["channelId"].clone());
    details.insert("embedIndex".into(), json!(embed_index));
    details.insert("messageUrl".into(), message["url"].clone());

    if let Some(v) = embed["title"].as_str().filter(|s| !s.is_empty()) {
        details.insert("title".into(), json!(v));
    }
    if let Some(v) = embed["description"].as_str().filter(|s| !s.is_empty()) {
        details.insert("description".into(), json!(v));
    }
    if let Some(v) = embed["color"].as_str().filter(|s| !s.is_empty()) {
        details.insert("color".into(), json!(v));
    }
    if let Some(v) = embed["url"].as_str().filter(|s| !s.is_empty()) {
        details.insert("url".into(), json!(v));
    }
    if embed["author"].is_object() {
        details.insert("authorName".into(), embed["author"]["name"].clone());
        if let Some(u) = embed["author"]["url"].as_str().filter(|s| !s.is_empty()) {
            details.insert("authorUrl".into(), json!(u));
        }
        if let Some(i) = embed["author"]["iconURL"].as_str().filter(|s| !s.is_empty()) {
            details.insert("authorIcon".into(), json!(i));
        }
    }
    if let Some(u) = embed["thumbnail"]["url"].as_str().filter(|s| !s.is_empty()) {
        details.insert("thumbnail".into(), json!(u));
    }
    if let Some(u) = embed["image"]["url"].as_str().filter(|s| !s.is_empty()) {
        details.insert("image".into(), json!(u));
    }
    if embed["footer"].is_object() {
        details.insert("footerText".into(), embed["footer"]["text"].clone());
        if let Some(i) = embed["footer"]["iconURL"].as_str().filter(|s| !s.is_empty()) {
            details.insert("footerIcon".into(), json!(i));
        }
    }
    if let Some(ts) = embed["timestamp"].as_str().filter(|s| !s.is_empty()) {
        details.insert("timestamp".into(), json!(ts));
    }
    if let Some(fields) = embed["fields"].as_array().filter(|a| !a.is_empty()) {
        let mapped: Vec<Value> = fields
            .iter()
            .map(|f| {
                let mut fm = Map::new();
                fm.insert("name".into(), f["name"].clone());
                fm.insert("value".into(), f["value"].clone());
                if let Some(inl) = f["inline"].as_bool() {
                    fm.insert("inline".into(), json!(inl));
                }
                Value::Object(fm)
            })
            .collect();
        details.insert("fields".into(), Value::Array(mapped));
    }
    if let Some(comps) = message["components"].as_array().filter(|a| !a.is_empty()) {
        details.insert("components".into(), Value::Array(comps.clone()));
    }
    if message["id"] != resolved["id"] {
        details.insert("sourceMessageId".into(), resolved["id"].clone());
        details.insert("sourceChannelId".into(), resolved["channelId"].clone());
        details.insert("resolvedFromReference".into(), json!(true));
    }
    Value::Object(details)
}

fn format_embed_details(details: &Value) -> Result<String> {
    Ok(format!(
        "📋 **DÉTAILS DE L'EMBED**\n\
         Message ID: `{}`\n\
         Message URL: {}\n\n\
         ```json\n{}\n```\n\n\
         💡 **Copiez ces données et modifiez-les, puis utilisez `update_embed` ou `gestion_embeds {{action: \"modifier\", messageId: ..., ...}}` pour appliquer les changements.**\n",
        details["messageId"].as_str().unwrap_or(""),
        details["messageUrl"].as_str().unwrap_or(""),
        serde_json::to_string_pretty(details)?
    ))
}

fn parse_hex_color(s: &str) -> Result<u32> {
    let hex = s.trim().trim_start_matches('#');
    u32::from_str_radix(hex, 16).map_err(|_| format!("Couleur hex invalide: {s}").into())
}

fn build_updated_embed(existing: &Value, args: &Value) -> Result<Value> {
    let mut out = Map::new();

    if let Some(t) = args.get("title").and_then(Value::as_str) {
        out.insert("title".into(), json!(t));
    } else if let Some(t) = existing["title"].as_str().filter(|s| !s.is_empty()) {
        out.insert("title".into(), json!(t));
    }

    if let Some(d) = args.get("description").and_then(Value::as_str) {
        out.insert("description".into(), json!(d));
    } else if let Some(d) = existing["description"].as_str().filter(|s| !s.is_empty()) {
        out.insert("description".into(), json!(d));
    }

    if let Some(c) = args.get("color").and_then(Value::as_str) {
        out.insert("color".into(), json!(parse_hex_color(c)?));
    } else if let Some(c) = existing["color"].as_u64() {
        out.insert("color".into(), json!(c));
    }

    if let Some(u) = args.get("url").and_then(Value::as_str) {
        out.insert("url".into(), json!(u));
    } else if let Some(u) = existing["url"].as_str().filter(|s| !s.is_empty()) {
        out.insert("url".into(), json!(u));
    }

    let has_author_arg = args.get("authorName").is_some_and(|v| !v.is_null())
        || args.get("authorUrl").is_some_and(|v| !v.is_null())
        || args.get("authorIcon").is_some_and(|v| !v.is_null());
    if has_author_arg {
        let mut a = Map::new();
        let name = args["authorName"]
            .as_str()
            .or_else(|| existing["author"]["name"].as_str())
            .unwrap_or("");
        a.insert("name".into(), json!(name));
        if let Some(u) = args["authorUrl"]
            .as_str()
            .or_else(|| existing["author"]["url"].as_str())
            .filter(|s| !s.is_empty())
        {
            a.insert("url".into(), json!(u));
        }
        if let Some(i) = args["authorIcon"]
            .as_str()
            .or_else(|| existing["author"]["icon_url"].as_str())
            .filter(|s| !s.is_empty())
        {
            a.insert("icon_url".into(), json!(i));
        }
        out.insert("author".into(), Value::Object(a));
    } else if existing["author"].is_object() {
        let mut a = Map::new();
        if let Some(n) = existing["author"]["name"].as_str() {
            a.insert("name".into(), json!(n));
        }
        if let Some(u) = existing["author"]["url"].as_str().filter(|s| !s.is_empty()) {
            a.insert("url".into(), json!(u));
        }
        if let Some(i) = existing["author"]["icon_url"].as_str().filter(|s| !s.is_empty()) {
            a.insert("icon_url".into(), json!(i));
        }
        out.insert("author".into(), Value::Object(a));
    }

    if let Some(u) = args.get("thumbnail").and_then(Value::as_str) {
        out.insert("thumbnail".into(), json!({ "url": u }));
    } else if let Some(u) = existing["thumbnail"]["url"].as_str().filter(|s| !s.is_empty()) {
        out.insert("thumbnail".into(), json!({ "url": u }));
    }

    if let Some(u) = args.get("image").and_then(Value::as_str) {
        out.insert("image".into(), json!({ "url": u }));
    } else if let Some(u) = existing["image"]["url"].as_str().filter(|s| !s.is_empty()) {
        out.insert("image".into(), json!({ "url": u }));
    }

    let has_footer_arg = args.get("footerText").is_some_and(|v| !v.is_null())
        || args.get("footerIcon").is_some_and(|v| !v.is_null());
    if has_footer_arg {
        let mut f = Map::new();
        let text = args["footerText"]
            .as_str()
            .or_else(|| existing["footer"]["text"].as_str())
            .unwrap_or("");
        f.insert("text".into(), json!(text));
        if let Some(i) = args["footerIcon"]
            .as_str()
            .or_else(|| existing["footer"]["icon_url"].as_str())
            .filter(|s| !s.is_empty())
        {
            f.insert("icon_url".into(), json!(i));
        }
        out.insert("footer".into(), Value::Object(f));
    } else if existing["footer"].is_object() {
        let mut f = Map::new();
        if let Some(t) = existing["footer"]["text"].as_str() {
            f.insert("text".into(), json!(t));
        }
        if let Some(i) = existing["footer"]["icon_url"].as_str().filter(|s| !s.is_empty()) {
            f.insert("icon_url".into(), json!(i));
        }
        out.insert("footer".into(), Value::Object(f));
    }

    if !js::flag(args, "clearFields") {
        let map_field = |f: &Value| {
            let mut fm = Map::new();
            fm.insert("name".into(), json!(f["name"].as_str().unwrap_or("")));
            fm.insert("value".into(), json!(f["value"].as_str().unwrap_or("")));
            if let Some(inl) = f["inline"].as_bool() {
                fm.insert("inline".into(), json!(inl));
            }
            Value::Object(fm)
        };
        if let Some(fields) = args.get("fields").and_then(Value::as_array) {
            out.insert("fields".into(), Value::Array(fields.iter().map(map_field).collect()));
        } else if let Some(append) = args.get("appendFields").and_then(Value::as_array) {
            let mut merged: Vec<Value> = existing["fields"]
                .as_array()
                .map(|a| a.iter().map(map_field).collect())
                .unwrap_or_default();
            merged.extend(append.iter().map(map_field));
            out.insert("fields".into(), Value::Array(merged));
        } else if let Some(existing_fields) = existing["fields"].as_array().filter(|a| !a.is_empty()) {
            out.insert(
                "fields".into(),
                Value::Array(existing_fields.iter().map(map_field).collect()),
            );
        }
    }

    if js::flag(args, "timestamp") {
        out.insert("timestamp".into(), json!(js::iso_now()));
    } else if let Some(ts) = existing["timestamp"].as_str().filter(|s| !s.is_empty()) {
        out.insert("timestamp".into(), json!(js::iso_from(ts).unwrap_or_else(|| ts.to_string())));
    }

    Ok(Value::Object(out))
}

fn format_update_response(message_id: &str, embed_index: usize, args: &Value) -> String {
    let mut response = format!(
        "✅ **Embed modifié avec succès**\n\n📋 Message ID: `{message_id}`\n📝 Embed index: {embed_index}\n"
    );
    if let Some(t) = js::text(args, "title") {
        let _ = writeln!(response, "📌 Titre: {t}");
    }
    if let Some(d) = js::text(args, "description") {
        let truncated = if js::len(d) > 100 {
            format!("{}...", js::truncate(d, 100))
        } else {
            d.to_string()
        };
        let _ = writeln!(response, "📄 Description: {truncated}");
    }
    if let Some(c) = js::text(args, "color") {
        let _ = writeln!(response, "🎨 Couleur: {c}");
    }
    if let Some(f) = args.get("fields").and_then(Value::as_array) {
        let _ = writeln!(response, "📋 Champs: {}", f.len());
    }
    if let Some(af) = args.get("appendFields").and_then(Value::as_array) {
        let _ = writeln!(response, "➕ Champs ajoutés: {}", af.len());
    }
    if js::flag(args, "clearFields") {
        response.push_str("🗑️ Champs supprimés\n");
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_24_themes() {
        let cat = build_themes_catalog();
        assert!(cat.starts_with("🎨 CATALOGUE DES 24 THEMES D'EMBED\n\n"));
        assert!(cat.contains("• data_report          — Rapport de données (#2F3136)"));
        assert!(cat.contains("• nebula_vision        — Nebula Vision (#8E44AD)"));
    }

    #[test]
    fn selection_embed_avec_fallback_reference() {
        let resolved = json!({
            "id": "1",
            "channelId": "10",
            "embeds": [],
            "embedCount": 0,
            "resolvedTarget": {
                "id": "2",
                "channelId": "20",
                "url": "https://discord.com/channels/9/20/2",
                "embeds": [{ "title": "Cible", "color": "#ff0000", "fields": [] }],
                "embedCount": 1,
                "components": []
            }
        });
        let (msg, emb, idx) = find_embed_source(&resolved, 3).unwrap();
        assert_eq!(msg["id"], "2");
        assert_eq!(emb["title"], "Cible");
        assert_eq!(idx, 0);

        let details = build_embed_details(&resolved, msg, emb, idx);
        assert_eq!(details["sourceMessageId"], "1");
        assert_eq!(details["sourceChannelId"], "10");
        assert_eq!(details["resolvedFromReference"], true);
    }

    #[test]
    fn edition_embed_conserve_et_fusionne_champs() {
        let existing = json!({
            "title": "Ancien",
            "description": "Desc",
            "color": 0x112233,
            "author": { "name": "Auteur", "icon_url": "https://a.png" },
            "fields": [{ "name": "F1", "value": "V1", "inline": false }]
        });
        let args = normalize_modifier_args(&json!({
            "newTitle": "Nouveau",
            "newColor": "#ff00aa",
            "appendFields": [{ "name": "F2", "value": "V2", "inline": true }]
        }));
        let updated = build_updated_embed(&existing, &args).unwrap();
        assert_eq!(updated["title"], "Nouveau");
        assert_eq!(updated["description"], "Desc");
        assert_eq!(updated["color"], 0xff00aa);
        assert_eq!(updated["author"]["icon_url"], "https://a.png");
        assert_eq!(updated["fields"].as_array().unwrap().len(), 2);
        assert_eq!(updated["fields"][1]["name"], "F2");

        let cleared = build_updated_embed(&existing, &json!({ "clearFields": true })).unwrap();
        assert!(cleared.get("fields").is_none());
    }

    #[test]
    fn troncature_utf16_list_et_update() {
        // 51 emojis = 102 unités UTF-16 (> 100), ne doit pas couper une paire de substitution.
        let desc = "🎨".repeat(51);
        let resp = format_update_response("42", 0, &json!({ "description": desc }));
        assert!(resp.contains(&format!("📄 Description: {}...\n", "🎨".repeat(50))));

        let long_desc = "🎨".repeat(101); // 202 unités UTF-16 (> 200)
        let msgs = vec![json!({
            "id": "175928847299117063",
            "embeds": [{ "title": "T", "description": long_desc }]
        })];
        let listed = format_list_embeds(&msgs, "99", Some("88"), 50);
        assert!(listed.contains(&format!("📄 **Description:** {}...\n", "🎨".repeat(100))));
    }
}
