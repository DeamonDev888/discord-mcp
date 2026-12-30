//! Outils de composants interactifs (`gestion_sondages`, `gestion_boutons`, `gestion_menus`).

use crate::js;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

static CUSTOM_EMOJI_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^<(a?):([^:]+):(\d+)>$").expect("regex valide"));

pub fn poll(args: &Value) -> String {
    if args["action"].as_str() == Some("creer") {
        let question = args["question"].as_str().unwrap_or("undefined");
        return format!("📊 Sondage créé: {question}");
    }
    let idx = args
        .get("optionIndex")
        .and_then(Value::as_f64)
        .map(js::num)
        .unwrap_or_else(|| "undefined".into());
    format!("🗳️ Vote enregistré pour l'option {idx}")
}

pub fn button(args: &Value) -> String {
    if args["action"].as_str() != Some("creer") {
        return "✅ Bouton enregistré".into();
    }

    let style = match args["style"].as_str().unwrap_or("primary").to_ascii_lowercase().as_str() {
        "secondary" => 2,
        "success" => 3,
        "danger" => 4,
        "link" => 5,
        _ => 1,
    };

    let mut btn = Map::new();
    btn.insert("type".into(), json!(2));
    btn.insert("label".into(), json!(js::text(args, "label").unwrap_or("Button")));
    btn.insert("style".into(), json!(style));
    btn.insert("disabled".into(), json!(js::flag(args, "disabled")));
    if let Some(emoji) = js::text(args, "emoji") {
        btn.insert("emoji".into(), parse_emoji(emoji));
    }
    if let Some(url) = js::text(args, "url") {
        btn.insert("url".into(), json!(url));
    }
    if let Some(custom_id) = js::text(args, "customId") {
        btn.insert("custom_id".into(), json!(custom_id));
    }

    let pretty = serde_json::to_string_pretty(&Value::Object(btn)).unwrap_or_default();
    format!("🔘 Bouton créé:\n```json\n{pretty}\n```")
}

pub fn menu(args: &Value) -> String {
    let Some(options) = args["options"].as_array().filter(|a| !a.is_empty()) else {
        return "❌ options requis pour create menu".into();
    };

    let mapped: Vec<Value> = options
        .iter()
        .map(|opt| {
            let mut item = Map::new();
            item.insert("label".into(), json!(opt["label"].as_str().unwrap_or_default()));
            item.insert("value".into(), json!(opt["value"].as_str().unwrap_or_default()));
            if let Some(desc) = js::text(opt, "description") {
                item.insert("description".into(), json!(desc));
            }
            if let Some(emoji) = js::text(opt, "emoji") {
                item.insert("emoji".into(), parse_emoji(emoji));
            }
            if let Some(def) = opt.get("default").and_then(Value::as_bool) {
                item.insert("default".into(), json!(def));
            }
            Value::Object(item)
        })
        .collect();

    let mut select = Map::new();
    select.insert("type".into(), json!(3));
    if let Some(custom_id) = js::text(args, "customId") {
        select.insert("custom_id".into(), json!(custom_id));
    }
    select.insert("placeholder".into(), json!(js::text(args, "placeholder").unwrap_or("Sélectionner...")));
    select.insert("min_values".into(), json!(js::uint(args, "minValues").filter(|&n| n > 0).unwrap_or(1)));
    select.insert("max_values".into(), json!(js::uint(args, "maxValues").filter(|&n| n > 0).unwrap_or(1)));
    select.insert("options".into(), Value::Array(mapped));

    let pretty = serde_json::to_string_pretty(&Value::Object(select)).unwrap_or_default();
    format!("📋 Menu créé:\n```json\n{pretty}\n```")
}

fn parse_emoji(raw: &str) -> Value {
    if let Some(caps) = CUSTOM_EMOJI_RE.captures(raw) {
        json!({
            "animated": !caps[1].is_empty(),
            "name": &caps[2],
            "id": &caps[3],
        })
    } else {
        json!({ "name": raw })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sondages() {
        assert_eq!(poll(&json!({"action": "creer", "question": "Café ?"})), "📊 Sondage créé: Café ?");
        assert_eq!(poll(&json!({"action": "voter", "optionIndex": 2})), "🗳️ Vote enregistré pour l'option 2");
    }

    #[test]
    fn boutons() {
        let out = button(&json!({
            "action": "creer",
            "label": "Go",
            "style": "success",
            "emoji": "👍",
            "customId": "btn_go",
            "disabled": false
        }));
        assert!(out.starts_with("🔘 Bouton créé:\n```json\n"));
        assert!(out.contains("\"style\": 3"));
        assert!(out.contains("\"custom_id\": \"btn_go\""));
        assert!(out.contains("\"name\": \"👍\""));
        assert_eq!(button(&json!({"action": "enregistrer"})), "✅ Bouton enregistré");
    }

    #[test]
    fn menus() {
        assert_eq!(menu(&json!({"action": "creer"})), "❌ options requis pour create menu");
        let out = menu(&json!({
            "action": "creer",
            "customId": "m1",
            "placeholder": "Choisir",
            "options": [{"label": "A", "value": "a", "emoji": "<a:spin:12345>", "default": true}]
        }));
        assert!(out.starts_with("📋 Menu créé:\n```json\n"));
        assert!(out.contains("\"custom_id\": \"m1\""));
        assert!(out.contains("\"animated\": true"));
        assert!(out.contains("\"id\": \"12345\""));
    }
}
