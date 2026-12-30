//! Version simplifiée de création d'embed pour `gestion_embeds(action: "creer")`.

use crate::{
    App, Result,
    app::is_sendable,
    js,
    tools::embeds::{format_error, parse_color, validate_and_truncate_embed},
};
use serde_json::{Map, Value, json};
use std::sync::Arc;

const DEFAULT_BLURPLE: u32 = 0x5865f2;

/// Construit le JSON d'embed et le rapport éventuel de troncation.
fn build_embed(args: &Value) -> (Value, String) {
    let truncation = validate_and_truncate_embed(
        js::text(args, "title"),
        js::text(args, "description"),
        js::text(args, "authorName"),
        js::text(args, "footerText"),
        args.get("fields").and_then(Value::as_array).map(Vec::as_slice),
    );

    if truncation.truncated {
        tracing::info!("[EMBEDS_LITE] 📏 Contenu tronqué: {}", truncation.warnings.join(", "));
    }

    let mut embed = Map::new();
    if let Some(title) = truncation.title {
        embed.insert("title".into(), json!(title));
    }
    if let Some(desc) = truncation.description {
        embed.insert("description".into(), json!(desc));
    }

    let color = args
        .get("color")
        .and_then(|v| parse_color(v, DEFAULT_BLURPLE))
        .unwrap_or(DEFAULT_BLURPLE);
    embed.insert("color".into(), json!(color));

    if let Some(url) = args.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        embed.insert("url".into(), json!(url));
    }

    let author_name = truncation.author_name.filter(|s| !s.trim().is_empty());
    let author_icon = args.get("authorIcon").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let author_url = args.get("authorUrl").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    if author_name.is_some() || author_icon.is_some() {
        let mut author = Map::new();
        author.insert("name".into(), json!(author_name.as_deref().unwrap_or("\u{200b}")));
        if let Some(u) = author_url {
            author.insert("url".into(), json!(u));
        }
        if let Some(i) = author_icon {
            author.insert("icon_url".into(), json!(i));
        }
        embed.insert("author".into(), Value::Object(author));
    }

    let footer_text = truncation.footer_text.filter(|s| !s.trim().is_empty());
    let footer_icon = args.get("footerIcon").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    if footer_text.is_some() || footer_icon.is_some() {
        let mut footer = Map::new();
        footer.insert("text".into(), json!(footer_text.as_deref().unwrap_or("\u{200b}")));
        if let Some(i) = footer_icon {
            footer.insert("icon_url".into(), json!(i));
        }
        embed.insert("footer".into(), Value::Object(footer));
    }

    if let Some(th) = args.get("thumbnail").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        embed.insert("thumbnail".into(), json!({ "url": th }));
    }
    if let Some(img) = args.get("image").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        embed.insert("image".into(), json!({ "url": img }));
    }

    if !truncation.fields.is_empty() {
        let fields: Vec<Value> = truncation
            .fields
            .into_iter()
            .map(|f| json!({ "name": f.name, "value": f.value, "inline": f.inline }))
            .collect();
        embed.insert("fields".into(), Value::Array(fields));
    }

    if args.get("timestamp").and_then(Value::as_bool) != Some(false) {
        embed.insert("timestamp".into(), json!(js::iso_now()));
    }

    (Value::Object(embed), truncation.report)
}

pub async fn create(app: &Arc<App>, args: &Value) -> Result<String> {
    let Some(channel_id) = js::text(args, "channelId") else {
        return Ok("❌ channelId requis pour creer un embed".into());
    };
    if js::text(args, "title").is_none() {
        return Ok("❌ title requis pour creer un embed".into());
    }
    if js::text(args, "description").is_none() {
        return Ok("❌ description requise pour creer un embed".into());
    }

    match create_inner(app, channel_id, args).await {
        Ok(msg) => Ok(msg),
        Err(e) => {
            tracing::error!("❌ [EMBEDS_LITE] {}", e.message);
            Ok(format_error(&e))
        }
    }
}

async fn create_inner(app: &Arc<App>, channel_id: &str, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let channel = app.channel(channel_id).await?;
    if !is_sendable(&channel) {
        return Err("Canal invalide ou inaccessible".into());
    }

    let (embed, truncation_report) = build_embed(args);
    let mut payload = Map::new();
    if let Some(content) = js::text(args, "content") {
        payload.insert("content".into(), json!(content));
    }
    payload.insert("embeds".into(), json!([embed]));

    let message = app.send_message(channel_id, &Value::Object(payload), &[]).await?;
    let id = message["id"].as_str().unwrap_or("");

    let mut response = format!("✅ Embed créé | ID: {id}");
    if !truncation_report.is_empty() {
        response.push_str("\n\n");
        response.push_str(&truncation_report);
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn construction_embed_lite_et_caractere_invisible() {
        let args = json!({
            "channelId": "123",
            "title": "Titre",
            "description": "Desc",
            "color": "green",
            "authorIcon": "https://cdn.discordapp.com/icon.png",
            "footerIcon": "https://cdn.discordapp.com/footer.png",
            "url": "   ",
            "timestamp": false,
            "fields": [{ "name": "K", "value": "V", "inline": true }]
        });
        let (embed, report) = build_embed(&args);
        assert!(report.is_empty());
        assert_eq!(embed["color"], json!(0x2ecc71));
        assert!(embed.get("url").is_none());
        assert!(embed.get("timestamp").is_none());
        assert_eq!(embed["author"]["name"], json!("\u{200b}"));
        assert_eq!(embed["author"]["icon_url"], json!("https://cdn.discordapp.com/icon.png"));
        assert_eq!(embed["footer"]["text"], json!("\u{200b}"));
        assert_eq!(embed["fields"][0]["inline"], json!(true));
    }

    #[test]
    fn couleur_defaut_blurple() {
        let (embed, _) = build_embed(&json!({
            "title": "T",
            "description": "D",
            "timestamp": true
        }));
        assert_eq!(embed["color"], json!(0x5865f2));
        assert!(embed["timestamp"].as_str().is_some());
    }
}
