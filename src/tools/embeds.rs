//! Outil `creer_embed` et boucle de mise à jour automatique des embeds.

use crate::{
    App, Error, Result,
    app::is_sendable,
    discord::FilePart,
    js,
    logos::{crypto_info, is_local_logo_url},
    store::{CUSTOM_BUTTONS, PERSISTENT_BUTTONS, PERSISTENT_MENUS},
};
use chrono::{Datelike, Local, Weekday};
use regex::Regex;
use resvg::{tiny_skia, usvg};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::{Arc, LazyLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{fs, sync::Mutex, time::sleep};

// ============================================================================
// CONSTANTES & LIMITES DISCORD
// ============================================================================

pub const TITLE_MAX: usize = 256;
pub const DESCRIPTION_MAX: usize = 4096;
pub const FIELD_NAME_MAX: usize = 256;
pub const FIELD_VALUE_MAX: usize = 1024;
pub const FOOTER_TEXT_MAX: usize = 2048;
pub const AUTHOR_NAME_MAX: usize = 256;
pub const TOTAL_EMBED_CHARS: usize = 2000;
pub const FIELDS_MAX: usize = 25;

const MAX_SEND_RETRIES: u32 = 3;
const SEND_RETRY_DELAY_MS: u64 = 1000;

pub const VALID_THEMES: &[&str] = &[
    "data_report",
    "status_update",
    "product_showcase",
    "leaderboard",
    "tech_announcement",
    "social_feed",
    "dashboard",
    "noel",
    "minimal",
    "cyber_code",
    "cyberpunk",
    "gaming",
    "corporate",
    "sunset",
    "ocean",
    "halloween",
    "vector_pg",
    "claude_code",
    "mcp",
    "sentinel_alpha",
    "deep_logic",
    "matrix_rain",
    "trading_master",
    "nebula_vision",
];

static RE_MARKDOWN_IMG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)!\[.*?\]\(.*?\)|\[Image:.*?\]").expect("regex valide"));
static RE_IMG_EXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\.(jpg|jpeg|png|gif|webp)").expect("regex valide"));
static RE_FIXUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(fixupx\.com|vxtwitter\.com|fxtwitter\.com)").expect("regex valide"));
static RE_MENTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[@!&][^>]+>").expect("regex valide"));
static RE_VALID_USER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<@!?\d+>$").expect("regex valide"));
static RE_VALID_CHAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<#\d+>$").expect("regex valide"));
static RE_VALID_ROLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<@&\d+>$").expect("regex valide"));
static RE_SPOILER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{spoiler:([^}]+)\}").expect("regex valide"));
static RE_SAFE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9_-]+$").expect("regex valide"));
static RE_CUSTOM_EMOJI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^<(a?):([^:]+):(\d+)>$").expect("regex valide"));

// ============================================================================
// ÉTAT EN MÉMOIRE (AUTO-UPDATE & ANALYTICS)
// ============================================================================

#[derive(Clone)]
struct AutoUpdateEntry {
    message_id: String,
    channel_id: String,
    embed_data: Value,
    interval_secs: u64,
    last_update: Instant,
    update_count: u64,
}

static AUTO_UPDATE_EMBEDS: LazyLock<Mutex<HashMap<String, AutoUpdateEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

// ============================================================================
// TRONCATION INTELLIGENTE (PARTAGÉE AVEC embed_lite)
// ============================================================================

#[derive(Debug, Clone)]
pub(crate) struct TruncatedField {
    pub name: String,
    pub value: String,
    pub inline: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct TruncationResult {
    pub title: Option<String>,
    pub description: Option<String>,
    pub author_name: Option<String>,
    pub footer_text: Option<String>,
    pub fields: Vec<TruncatedField>,
    pub truncated: bool,
    pub warnings: Vec<String>,
    pub report: String,
}

pub(crate) fn truncate_string(s: &str, max_length: usize) -> String {
    if js::len(s) <= max_length {
        return s.to_string();
    }
    format!("{}...", js::truncate(s, max_length.saturating_sub(3)))
}

fn smart_truncate_field(content: &str, max_length: usize, field_name: &str) -> (String, bool, Option<String>) {
    if content.is_empty() {
        return (String::new(), false, None);
    }
    let orig_len = js::len(content);
    if orig_len <= max_length {
        return (content.to_string(), false, None);
    }
    let truncated = truncate_string(content, max_length);
    let warning = format!(
        "⚠️ [{field_name}] Tronqué: {orig_len} → {max_length} chars. Utilisez pagination ou réduisez le contenu."
    );
    (truncated, true, Some(warning))
}

pub(crate) fn validate_and_truncate_embed(
    title: Option<&str>,
    description: Option<&str>,
    author_name: Option<&str>,
    footer_text: Option<&str>,
    fields: Option<&[Value]>,
) -> TruncationResult {
    let mut warnings = Vec::new();
    let mut truncated_fields = Vec::new();

    let title = title.map(|t| {
        let (c, tr, w) = smart_truncate_field(t, TITLE_MAX, "title");
        if tr {
            if let Some(w) = w {
                warnings.push(w);
            }
            truncated_fields.push("title".to_string());
        }
        c
    });

    let description = description.map(|d| {
        let (c, tr, w) = smart_truncate_field(d, DESCRIPTION_MAX, "description");
        if tr {
            if let Some(w) = w {
                warnings.push(w);
            }
            truncated_fields.push("description".to_string());
        }
        c
    });

    let author_name = author_name.map(|a| {
        let (c, tr, w) = smart_truncate_field(a, AUTHOR_NAME_MAX, "authorName");
        if tr {
            if let Some(w) = w {
                warnings.push(w);
            }
            truncated_fields.push("authorName".to_string());
        }
        c
    });

    let footer_text = footer_text.map(|f| {
        let (c, tr, w) = smart_truncate_field(f, FOOTER_TEXT_MAX, "footerText");
        if tr {
            if let Some(w) = w {
                warnings.push(w);
            }
            truncated_fields.push("footerText".to_string());
        }
        c
    });

    let mut out_fields = Vec::new();
    if let Some(list) = fields {
        for (i, f) in list.iter().enumerate() {
            let raw_name = f["name"].as_str().unwrap_or("");
            let raw_val = f["value"].as_str().unwrap_or("");
            let inline = f["inline"].as_bool().unwrap_or(false);
            let (name, tn, _) = smart_truncate_field(raw_name, FIELD_NAME_MAX, &format!("fields[{i}].name"));
            let (value, tv, _) = smart_truncate_field(raw_val, FIELD_VALUE_MAX, &format!("fields[{i}].value"));
            if tn || tv {
                truncated_fields.push(format!("field[{i}]"));
            }
            out_fields.push(TruncatedField { name, value, inline });
        }
    }

    let report = if !truncated_fields.is_empty() {
        format!(
            "📝 **CONTENU TRONQUÉ** (limites Discord {TOTAL_EMBED_CHARS} chars/embed):\n\
             Champs affectés: {}\n\
             \n💡 **INSTRUCTIONS POUR L'AGENT:**\n\
             1. Réduisez la description ou utilisez le paramètre 'pagination'\n\
             2. Splittez les champs en plusieurs embeds\n\
             3. Ou envoyez le contenu via le paramètre 'content' (hors embed)\n",
            truncated_fields.join(", ")
        )
    } else {
        String::new()
    };

    TruncationResult {
        title,
        description,
        author_name,
        footer_text,
        fields: out_fields,
        truncated: !truncated_fields.is_empty(),
        warnings,
        report,
    }
}

// ============================================================================
// COULEURS & ERREURS (PARTAGÉS AVEC embed_lite)
// ============================================================================

pub(crate) fn format_error(e: &Error) -> String {
    match e.code {
        Some(code) => format!("❌ Erreur: {} (Code: {code})", e.message),
        None => format!("❌ Erreur: {}", e.message),
    }
}

pub(crate) fn parse_color(val: &Value, default_color: u32) -> Option<u32> {
    if let Some(n) = val.as_u64() {
        return Some((n as u32) & 0x00FF_FFFF);
    }
    let s = val.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(hex) = s.strip_prefix('#').or_else(|| s.strip_prefix("0x")).or_else(|| s.strip_prefix("0X")) {
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let expanded: String = hex.chars().flat_map(|c| [c, c]).collect();
            return u32::from_str_radix(&expanded, 16).ok().map(|c| c & 0x00FF_FFFF);
        }
        return u32::from_str_radix(hex, 16).ok().map(|c| c & 0x00FF_FFFF);
    }
    let upper = s.to_uppercase().replace(' ', "_");
    let mapped = match upper.as_str() {
        "RED" => 0xe74c3c,
        "CRIMSON" => 0xdc143c,
        "GREEN" => 0x2ecc71,
        "EMERALD" => 0x10b981,
        "MINT" => 0x3eb489,
        "BLUE" => 0x3498db,
        "INDIGO" => 0x6366f1,
        "YELLOW" => 0xf1c40f,
        "GOLD" => 0xf59e0b,
        "AMBER" => 0xd97706,
        "PURPLE" => 0x9b59b6,
        "ORANGE" => 0xe67e22,
        "AQUA" | "TEAL" => 0x1abc9c,
        "CYAN" | "NEON" => 0x00f5ff,
        "PINK" | "ROSE" => 0xf43f5e,
        "CYBERPUNK" => 0xff00ff,
        "SLATE" => 0x64748b,
        "WHITE" => 0xffffff,
        "BLACK" => 0x000000,
        "BLURPLE" | "DISCORD" => 0x5865f2,
        _ => default_color,
    };
    Some(mapped)
}

// ============================================================================
// UTILITAIRES PURS (MENTIONS, VARIABLES, TABLEAUX, GRAPHIQUES, THÈMES)
// ============================================================================

fn validate_discord_mentions(text: &str) -> Result<(), String> {
    let mut users = Vec::new();
    let mut channels = Vec::new();
    let mut roles = Vec::new();
    let mut other = Vec::new();

    for m in RE_MENTION.find_iter(text) {
        let s = m.as_str();
        if RE_VALID_USER.is_match(s) || RE_VALID_CHAN.is_match(s) || RE_VALID_ROLE.is_match(s) {
            continue;
        }
        if s.starts_with("<@&") {
            roles.push(s);
        } else if s.starts_with("<@") {
            users.push(s);
        } else if s.starts_with("<#") {
            channels.push(s);
        } else {
            other.push(s);
        }
    }

    if users.is_empty() && channels.is_empty() && roles.is_empty() && other.is_empty() {
        return Ok(());
    }
    let mut parts = Vec::new();
    if !users.is_empty() {
        parts.push(format!("**Utilisateurs:** {}", users.join(", ")));
    }
    if !channels.is_empty() {
        parts.push(format!("**Canaux:** {}", channels.join(", ")));
    }
    if !roles.is_empty() {
        parts.push(format!("**Rôles:** {}", roles.join(", ")));
    }
    if !other.is_empty() {
        parts.push(format!("**Inconnus:** {}", other.join(", ")));
    }
    Err(parts.join("\n"))
}

fn mention_error_message(details: &str, field_name: &str) -> String {
    format!(
        "❌ **Format de mention invalide détecté dans {field_name} !**\n\n\
         {details}\n\n💡 Utilisez les IDs réels de Discord !"
    )
}

fn replace_variables(text: &str, variables: Option<&Map<String, Value>>) -> String {
    if text.is_empty() {
        return String::new();
    }
    let now = Local::now();
    let mut result = text
        .replace("{timestamp}", &now.format("%d/%m/%Y %H:%M:%S").to_string())
        .replace("{date}", &now.format("%d/%m/%Y").to_string())
        .replace("{time}", &now.format("%H:%M:%S").to_string())
        .replace("{year}", &now.format("%Y").to_string());

    if let Some(vars) = variables {
        for (k, v) in vars {
            let val = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
            result = result.replace(&format!("{{{k}}}"), &val);
        }
    }

    result = result.replace("\\n", "\n");
    RE_SPOILER.replace_all(&result, "|| $1 ||").into_owned()
}

fn replace_variables_auto(text: &str, variables: Option<&Map<String, Value>>) -> String {
    let now = Local::now();
    let weekday = match now.weekday() {
        Weekday::Mon => "lundi",
        Weekday::Tue => "mardi",
        Weekday::Wed => "mercredi",
        Weekday::Thu => "jeudi",
        Weekday::Fri => "vendredi",
        Weekday::Sat => "samedi",
        Weekday::Sun => "dimanche",
    };
    let mut result = text
        .replace("{timestamp}", &now.format("%d/%m/%Y %H:%M:%S").to_string())
        .replace("{date}", &now.format("%d/%m/%Y").to_string())
        .replace("{time}", &now.format("%H:%M:%S").to_string())
        .replace("{year}", &now.format("%Y").to_string())
        .replace("{month}", &now.month().to_string())
        .replace("{day}", &now.day().to_string())
        .replace("{weekday}", weekday);

    if let Some(vars) = variables {
        for (k, v) in vars {
            let val = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
            result = result.replace(&format!("{{{k}}}"), &val);
        }
    }
    result
}

/// Formate un tableau Markdown `| A | B |` en bloc de code (utilisé par auto-update).
fn parse_table_formatted(table_text: &str) -> String {
    let lines: Vec<&str> = table_text.trim().lines().collect();
    if lines.len() < 2 {
        return table_text.to_string();
    }
    let rows: Vec<Vec<&str>> = lines
        .iter()
        .map(|line| line.split('|').map(str::trim).filter(|c| !c.is_empty()).collect())
        .collect();
    if rows.len() < 2 || rows[0].is_empty() {
        return table_text.to_string();
    }
    let cols = rows[0].len();
    let col_widths: Vec<usize> = (0..cols)
        .map(|col| rows.iter().map(|r| r.get(col).map_or(0, |c| js::len(c))).max().unwrap_or(0))
        .collect();

    let mut out = String::from("```\n");
    let header: Vec<String> =
        rows[0].iter().enumerate().map(|(i, c)| js::pad_end(c, col_widths[i])).collect();
    out.push_str(&header.join(" │ "));
    out.push('\n');
    let sep: Vec<String> = col_widths.iter().map(|&w| "─".repeat(w)).collect();
    out.push_str(&sep.join("─┼─"));
    out.push('\n');
    for row in &rows[1..] {
        let cells: Vec<String> = (0..cols)
            .map(|j| js::pad_end(row.get(j).copied().unwrap_or(""), col_widths[j]))
            .collect();
        out.push_str(&cells.join(" │ "));
        out.push('\n');
    }
    out.push_str("```");
    out
}

fn generate_theme_progress_bar(percent: f64, length: usize) -> String {
    let clamped = percent.clamp(0.0, 100.0);
    let filled = ((length as f64 * clamped) / 100.0).round() as usize;
    let filled = filled.min(length);
    format!("`{}{}` **{}%**", "█".repeat(filled), "░".repeat(length - filled), js::num(percent))
}

fn create_progress_bar(value: f64, max: f64, length: usize) -> String {
    let pct = if max <= 0.0 { 0.0 } else { ((value / max) * 100.0).clamp(0.0, 100.0) };
    let filled = ((pct / 100.0) * length as f64).round() as usize;
    let filled = filled.min(length);
    format!("{}{}", "█".repeat(filled), "░".repeat(length - filled))
}

fn format_tags(tags: Option<&[Value]>) -> String {
    let Some(list) = tags else { return String::new() };
    if list.is_empty() {
        return String::new();
    }
    list.iter()
        .filter_map(Value::as_str)
        .map(|t| format!("`[{}]`", t.to_uppercase()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn generate_ascii_chart(chart_type: &str, data: &[f64], labels: &[String]) -> String {
    if data.is_empty() {
        return "```\n\n```".to_string();
    }
    let blocks: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let max = data.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min = data.iter().copied().fold(f64::INFINITY, f64::min);
    let range = max - min;
    match chart_type {
        "sparkline" => {
            let points: String = data
                .iter()
                .map(|&v| {
                    let idx = if range == 0.0 { 0 } else { (((v - min) / range) * 7.0).round().clamp(0.0, 7.0) as usize };
                    blocks[idx]
                })
                .collect();
            format!("```\n{points}\n```")
        }
        "line" => {
            let points: String = data
                .iter()
                .map(|&v| {
                    let idx = if range == 0.0 { 3 } else { (((v - min) / range) * 7.0).round().clamp(0.0, 7.0) as usize };
                    blocks[idx]
                })
                .collect();
            let delta = data.last().copied().unwrap_or(0.0) - data.first().copied().unwrap_or(0.0);
            let sign = if delta >= 0.0 { "+" } else { "" };
            format!("```\n{points}\nmin: {} | max: {} | Δ {sign}{}\n```", js::num(min), js::num(max), js::num(delta))
        }
        "bar" => {
            let label_w = data
                .iter()
                .enumerate()
                .map(|(i, _)| labels.get(i).map_or(2, |l| js::len(l)).min(16))
                .max()
                .unwrap_or(2);
            let denom = if max <= 0.0 { 1.0 } else { max };
            let rows: Vec<String> = data
                .iter()
                .enumerate()
                .map(|(i, &v)| {
                    let lbl = labels.get(i).map(String::as_str).unwrap_or("-");
                    let lbl = js::pad_end(js::truncate(lbl, 16), label_w);
                    let bar = create_progress_bar(v.max(0.0), denom, 12);
                    format!("{lbl} │ {bar} {}", js::num(v))
                })
                .collect();
            format!("```\n{}\n```", rows.join("\n"))
        }
        "pie" => {
            let total: f64 = data.iter().copied().filter(|v| *v > 0.0).sum();
            let denom = if total <= 0.0 { 1.0 } else { total };
            let rows: Vec<String> = data
                .iter()
                .enumerate()
                .map(|(i, &v)| {
                    let lbl = labels.get(i).map(String::as_str).unwrap_or("Item");
                    let pct = (v.max(0.0) / denom) * 100.0;
                    format!("• {lbl}: {pct:.1}% ({})", js::num(v))
                })
                .collect();
            format!("```\n{}\n```", rows.join("\n"))
        }
        _ => "Graphique non supporté".to_string(),
    }
}

fn adapt_link_for_user(link: &Value, user_id: &str) -> String {
    let label = link["label"].as_str().unwrap_or("");
    let url = link["url"].as_str().unwrap_or("");
    let adapted = if js::flag(link, "userSpecific") {
        format!("{url}?user={user_id}&ref=discord")
    } else {
        url.to_string()
    };
    format!("[{label}]({adapted})")
}

fn status_preset(status: &str) -> Option<(&'static str, u32)> {
    match status.to_lowercase().as_str() {
        "live" => Some(("🟢 LIVE", 0x22c55e)),
        "success" => Some(("✅ SUCCÈS", 0x10b981)),
        "warning" => Some(("🟡 ALERTE", 0xf59e0b)),
        "error" => Some(("🔴 ERREUR", 0xef4444)),
        "info" => Some(("🔵 INFO", 0x3b82f6)),
        "maintenance" => Some(("🛠️ MAINTENANCE", 0x8b5cf6)),
        _ => None,
    }
}

fn build_metric_fields(metrics: &[Value]) -> Vec<Value> {
    metrics
        .iter()
        .filter_map(|m| {
            let label = m["label"].as_str()?.trim();
            let value = m["value"].as_str().map(str::to_string).unwrap_or_else(|| m["value"].to_string());
            if label.is_empty() {
                return None;
            }
            let badge = match m["trend"].as_str().unwrap_or("").to_lowercase().as_str() {
                "up" => "🟢 ▲",
                "down" => "🔴 ▼",
                "neutral" => "⚪ •",
                _ => "",
            };
            let delta = m["delta"].as_str().map(str::trim).filter(|s| !s.is_empty());
            let line2 = match (badge.is_empty(), delta) {
                (false, Some(d)) => format!("\n{badge} `{d}`"),
                (false, None) => format!("\n{badge}"),
                (true, Some(d)) => format!("\n`{d}`"),
                (true, None) => String::new(),
            };
            let inline = m.get("inline").and_then(Value::as_bool).unwrap_or(true);
            Some(json!({
                "name": label,
                "value": format!("**`{value}`**{line2}"),
                "inline": inline
            }))
        })
        .collect()
}

fn build_checklist_field(items: &[Value], title: Option<&str>) -> Option<Value> {
    if items.is_empty() {
        return None;
    }
    let total = items.len();
    let done_count = items.iter().filter(|i| js::flag(i, "done")).count();
    let bar = create_progress_bar(done_count as f64, total as f64, 12);
    let pct = ((done_count as f64 / total as f64) * 100.0).round() as usize;
    let mut lines = Vec::with_capacity(total + 2);
    lines.push(format!("`{bar}` **{pct}%** ({done_count}/{total})"));
    for item in items {
        let icon = if js::flag(item, "done") { "✅" } else { "⬜" };
        let lbl = item["label"].as_str().unwrap_or("");
        let note = item["note"].as_str().map(str::trim).filter(|s| !s.is_empty());
        match note {
            Some(n) => lines.push(format!("{icon} {lbl} — *{n}*")),
            None => lines.push(format!("{icon} {lbl}")),
        }
    }
    Some(json!({
        "name": title.unwrap_or("☑️ Checklist"),
        "value": lines.join("\n"),
        "inline": false
    }))
}

fn parse_emoji(raw: &str) -> Value {
    if let Some(caps) = RE_CUSTOM_EMOJI.captures(raw.trim()) {
        let animated = !caps.get(1).map_or("", |m| m.as_str()).is_empty();
        let name = caps.get(2).map_or("", |m| m.as_str());
        let id = caps.get(3).map_or("", |m| m.as_str());
        json!({ "name": name, "id": id, "animated": animated })
    } else {
        json!({ "name": raw })
    }
}

fn is_svg_url(url: &str) -> bool {
    let lower = url.to_lowercase();
    lower.ends_with(".svg")
        || lower.contains(".svg?")
        || lower.contains("simpleicons.org")
        || lower.contains("cdn.jsdelivr.net/gh/devicons/devicon")
}

fn generate_guidance_message(url_type: &str, provided_url: &str) -> String {
    let (size, ideal, position) = match url_type {
        "thumbnail" => ("80x80px (petit)", "logos, avatars, badges", "haut-droite"),
        "image" => ("400x250px (GRAND)", "illustrations, screenshots, photos", "bas"),
        "authorIcon" => ("16x16px (TRÈS petit)", "logos tiny, avatars mini", "haut-gauche"),
        "footerIcon" => ("16x16px (TRÈS petit)", "icônes tiny", "bas-gauche"),
        _ => ("inconnue", "logos ou illustrations", "dans l'embed"),
    };
    format!(
        "❌ **URL externe non autorisée pour `{url_type}`**\n\n\
         📍 Position: {position} | Taille Discord: {size}\n\
         💡 Usage idéal: {ideal}\n\n\
         🔗 URL fournie: `{provided_url}`\n\n\
         ✅ **SOLUTIONS:**\n\n\
         1. **Utilisez list_images()** pour obtenir une URL valide:\n\
            ```\n\
            list_images({{symbols: ['BTC', 'ETH']}})  // Crypto\n\
            list_images({{symbols: 'AAPL'}})           // Actions\n\
            list_images({{symbols: 'DISCORD'}})        // Services\n\
            list_images({{symbols: 'VERCEL'}})         // Tech\n\
            ```\n\n\
         2. **Domaines autorisés** (automatique si vous utilisez list_images):\n\
            • cdn.simpleicons.org, simpleicons.org (icônes)\n\
            • cdn.discordapp.com, media.discordapp.net\n\
            • images.unsplash.com (photos)\n\
            • assets.coingecko.com (crypto logos)\n\
            • Et 500+ logos dans la base locale\n\n\
         3. **Pour authorIcon/footerIcon**: utilisez une image très petite (16x16)\n\
            ListImages retourne des images optimisées pour cette taille."
    )
}

fn validate_field_length(fields: &[Value], title: Option<&str>, desc: Option<&str>, footer: Option<&str>) -> Vec<String> {
    let mut total = title.map_or(0, js::len) + desc.map_or(0, js::len) + footer.map_or(0, js::len);
    let mut warnings = Vec::new();
    for (i, f) in fields.iter().enumerate() {
        let nl = f["name"].as_str().map_or(0, js::len);
        let vl = f["value"].as_str().map_or(0, js::len);
        total += nl + vl;
        if nl > 256 {
            warnings.push(format!("⚠️ Champ #{}: Nom trop long", i + 1));
        }
        if vl > 1024 {
            warnings.push(format!("⚠️ Champ #{}: Valeur trop long", i + 1));
        }
    }
    if total > 6000 {
        warnings.push("🛑 TOTAL: > 6000 caractères".to_string());
    }
    warnings
}

fn apply_theme(theme: &str, args: &Value) -> Map<String, Value> {
    let mut themed = args.as_object().cloned().unwrap_or_default();
    let opts = args.get("themeOptions").and_then(Value::as_object);
    let is_compact = opts.and_then(|o| o.get("compact")).and_then(Value::as_bool) == Some(true);
    let opt_str = |k: &str| opts.and_then(|o| o.get(k)).and_then(Value::as_str);
    let opt_bool = |k: &str| opts.and_then(|o| o.get(k)).and_then(Value::as_bool).unwrap_or(false);
    let opt_f64 = |k: &str| opts.and_then(|o| o.get(k)).and_then(Value::as_f64);
    let opt_tags = opts.and_then(|o| o.get("tags")).and_then(Value::as_array).map(Vec::as_slice);

    if !themed.contains_key("fields") {
        themed.insert("fields".into(), json!([]));
    }
    let cur_title = themed.get("title").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let cur_desc = themed.get("description").and_then(Value::as_str).unwrap_or("").to_string();
    let fields_empty = themed.get("fields").and_then(Value::as_array).is_none_or(Vec::is_empty);

    match theme {
        "cyber_code" => {
            themed.insert("color".into(), json!(0x00ff00));
            themed.insert("title".into(), json!(cur_title.unwrap_or_else(|| "⚡ CYBER_CORE_V3".into())));
            themed.insert("authorName".into(), json!("⚡ NEURAL_LINK_ESTABLISHED"));
            themed.insert("footerText".into(), json!("💾 [KERNEL_V3.1] -- SECURE_SYNC"));
            let mut cyber_desc = if opt_bool("terminal") && !is_compact {
                let p = opt_f64("progress").map_or_else(|| "100".into(), js::num);
                format!("```ansi\n [1;32m[0.00s] [0m Booting... OK\n [1;32m[0.05s] [0m Sync... [1;34m{p}% [0m\n```\n")
            } else {
                String::new()
            };
            if let Some(code) = opt_str("code").filter(|s| !s.is_empty()) {
                let lang = opt_str("language").unwrap_or("typescript");
                let fence = if opt_bool("diff") { "diff\n".to_string() } else { format!("{lang}\n") };
                cyber_desc.push_str(&format!("**💻 SOURCE:**\n```{fence}{code}```"));
            }
            if let Some(p) = opt_f64("progress") {
                cyber_desc.push_str(&format!("\n**LOAD:** {}", generate_theme_progress_bar(p, 10)));
            }
            let d = format!("{}\n{cyber_desc}\n{cur_desc}", format_tags(opt_tags));
            themed.insert("description".into(), json!(d.trim()));
        }
        "sentinel_alpha" => {
            themed.insert("color".into(), json!(0xffd700));
            themed.insert("title".into(), json!(cur_title.unwrap_or_else(|| "🚨 SENTINEL_ALPHA_SIGNAL".into())));
            themed.insert("authorName".into(), json!("🚨 PREDICTIVE_ENGINE"));
            themed.insert("footerText".into(), json!("⚠️ FINANCIAL_ALPHA -- RATIO: 1:3.5"));
            let symbol = opt_str("symbol").unwrap_or("GLOBAL");
            let vol = if opt_str("priority") == Some("critical") { "🚨 EXTREME" } else { "✅ STABLE" };
            let analyse = if cur_desc.is_empty() { "Breakout imminent." } else { &cur_desc };
            let prog = opt_f64("progress")
                .map(|p| format!("**CONVICTION:** {}", generate_theme_progress_bar(p, 10)))
                .unwrap_or_default();
            let d = format!(
                "{}\n# 📉 SIGNAL: {symbol}\n```ansi\n [1;33m[ALPHA] High conviction detected [0m\n \
                 [1;35m[VOLATILITY] {vol} [0m\n```\n**ANALYSE:** {analyse}\n{prog}",
                format_tags(opt_tags)
            );
            themed.insert("description".into(), json!(d.trim()));
        }
        "deep_logic" => {
            themed.insert("color".into(), json!(0x2c3e50));
            themed.insert("title".into(), json!(cur_title.unwrap_or_else(|| "🧠 NEURAL_LOGIC_CHAIN".into())));
            themed.insert("authorName".into(), json!("🧠 COGNITIVE_ENGINE"));
            themed.insert("footerText".into(), json!("⚙️ LOGIC_STRICT -- VERIFIED"));
            let logic = opt_str("code")
                .filter(|s| !s.is_empty())
                .map(|c| format!("**THOUGHTS:**\n```ansi\n [1;34m<thinking> [0m\n{c}\n [1;34m</thinking> [0m\n```\n"))
                .unwrap_or_default();
            let concl = if cur_desc.is_empty() { "Logic solved." } else { &cur_desc };
            let prog = opt_f64("progress").map(|p| generate_theme_progress_bar(p, 15)).unwrap_or_default();
            let d = format!("{}\n{logic}\n**CONCLUSION:** {concl}\n{prog}", format_tags(opt_tags));
            themed.insert("description".into(), json!(d.trim()));
        }
        "matrix_rain" => {
            themed.insert("color".into(), json!(0x00ff41));
            themed.insert("title".into(), json!(cur_title.unwrap_or_else(|| "🕶️ AGENT_TERMINAL".into())));
            themed.insert("authorName".into(), json!("🕶️ SYSTEM_ARCHITECT"));
            themed.insert("footerText".into(), json!("🐇 FOLLOW_THE_WHITE_RABBIT"));
            let chars: Vec<char> = "日한㐗01アイウエオカキクケコサシスセソタチツテト".chars().collect();
            let count = if is_compact { 10 } else { 20 };
            let rain = || {
                (0..count)
                    .map(|_| chars[rand::random_range(0..chars.len())].to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let msg = if cur_desc.is_empty() { "Wake up..." } else { &cur_desc };
            let code_block = opt_str("code")
                .filter(|s| !s.is_empty())
                .map(|c| format!("```{}\n{c}\n```", opt_str("language").unwrap_or("text")))
                .unwrap_or_default();
            let d = format!(
                "{}\n```ansi\n [1;32m{} [0m\n [1;32m> {msg} [0m\n [1;32m{} [0m\n```\n{code_block}",
                format_tags(opt_tags),
                rain(),
                rain()
            );
            themed.insert("description".into(), json!(d.trim()));
        }
        "trading_master" => {
            themed.insert("color".into(), json!(0x00ffa3));
            themed.insert("title".into(), json!(cur_title.unwrap_or_else(|| "📊 QUANT_TRADING_HUB".into())));
            themed.insert("authorName".into(), json!("💰 LIQUIDITY_SCANNER"));
            themed.insert("footerText".into(), json!(format!("📊 {} -- BULLISH", opt_str("symbol").unwrap_or("MARKET"))));
            let mom = if cur_desc.is_empty() { "Bullish flow detected." } else { &cur_desc };
            let prog = opt_f64("progress")
                .map(|p| format!("**PRESSURE:** {}", generate_theme_progress_bar(p, 10)))
                .unwrap_or_default();
            let d = format!(
                "{}\n# 💰 OPPORTUNITY: {}\n**MOMENTUM:** {mom}\n{prog}",
                format_tags(opt_tags),
                opt_str("symbol").unwrap_or("ASSET")
            );
            themed.insert("description".into(), json!(d.trim()));
            if !is_compact && fields_empty {
                themed.insert(
                    "fields".into(),
                    json!([
                        { "name": "🚀 Entry", "value": "Market", "inline": true },
                        { "name": "🎯 Target", "value": "$XXX", "inline": true },
                        { "name": "🛡️ Stop", "value": "$YYY", "inline": true }
                    ]),
                );
            }
        }
        "mcp" => {
            themed.insert("color".into(), json!(0x0ea5e9));
            themed.insert("title".into(), json!(cur_title.unwrap_or_else(|| "🔌 MCP_STATION_ACTIVE".into())));
            themed.insert("footerText".into(), json!("🛠️ HANDSHAKE_OK -- 12ms"));
            let mcp_log = opt_str("code")
                .filter(|s| !s.is_empty())
                .map(|c| format!("**STREAM:**\n```json\n{c}\n```"))
                .unwrap_or_else(|| "```ansi\n [1;34m[BRIDGE] Connected [0m\n```".into());
            let p = opt_f64("progress").map_or_else(|| "100".into(), js::num);
            let d = format!("{}\n{mcp_log}\n**RAG:** 🟢 Online ({p}%)", format_tags(opt_tags));
            themed.insert("description".into(), json!(d.trim()));
        }
        "claude_code" => {
            themed.insert("color".into(), json!(0xd97757));
            themed.insert("authorName".into(), json!("🤖 Claude v3.5 Sonnet"));
            themed.insert("footerText".into(), json!("💻 High performance Engineering"));
            let body = if let Some(code) = opt_str("code").filter(|s| !s.is_empty()) {
                format!("I have implemented it:\n```{}\n{code}\n```", opt_str("language").unwrap_or("typescript"))
            } else if cur_desc.is_empty() {
                "Ready.".to_string()
            } else {
                cur_desc.clone()
            };
            let d = format!("{}\n{body}", format_tags(opt_tags));
            themed.insert("description".into(), json!(d.trim()));
        }
        "nebula_vision" => {
            themed.insert("color".into(), json!(0x8e44ad));
            themed.insert("authorName".into(), json!("🌌 COSMIC_AI"));
            themed.insert("footerText".into(), json!("✨ BEYOND_THE_VOID"));
            let body = if cur_desc.is_empty() { "Latent structures emerging." } else { &cur_desc };
            let prog = opt_f64("progress").map(|p| generate_theme_progress_bar(p, 10)).unwrap_or_default();
            themed.insert("description".into(), json!(format!("## ✨ Exploration Nebula\n{body}\n{prog}").trim()));
        }
        "data_report" => {
            themed.insert("color".into(), json!(0x27ae60));
            themed.insert("authorName".into(), json!("📊 DATA_SERVER"));
            themed.insert("footerText".into(), json!("📈 SYNC_COMPLETE"));
            let body = if cur_desc.is_empty() { "Metrics analysis." } else { &cur_desc };
            let prog = opt_f64("progress").map(|p| generate_theme_progress_bar(p, 10)).unwrap_or_default();
            themed.insert("description".into(), json!(format!("## 📈 Report\n{body}\n{prog}").trim()));
            if !is_compact && fields_empty {
                themed.insert(
                    "fields".into(),
                    json!([
                        { "name": "Status", "value": "Stable", "inline": true },
                        { "name": "Load", "value": "45%", "inline": true }
                    ]),
                );
            }
        }
        "status_update" => {
            let color = match opt_str("status") {
                Some("online") => 0x2ecc71,
                Some("offline") => 0xe74c3c,
                Some("maintenance") => 0xf1c40f,
                _ => 0x3498db,
            };
            themed.insert("color".into(), json!(color));
            themed.insert("authorName".into(), json!("🔄 HEALTH_MONITOR"));
            themed.insert("footerText".into(), json!("📍 NODE_ALPHA_01"));
            let dot = if opt_str("status") == Some("online") { "🟢" } else { "🔴" };
            let body = opt_str("code")
                .filter(|s| !s.is_empty())
                .map(|c| format!("```bash\n{c}\n```"))
                .unwrap_or_else(|| "✅ Operational.".into());
            themed.insert("description".into(), json!(format!("### {dot} System Status\n{body}").trim()));
        }
        "halloween" => {
            themed.insert("color".into(), json!(0xd35400));
            themed.insert("authorName".into(), json!("🎃 SPIRIT_GATE"));
            themed.insert("footerText".into(), json!("⚰️ THE_GRAVE_OPENTS"));
            let p = opt_f64("progress").map_or_else(|| "66".into(), js::num);
            let body = if cur_desc.is_empty() { "Shadows rising." } else { &cur_desc };
            let d = format!(
                "```ansi\n [1;31m[BLOOD] Corruption: {p}% [0m\n [1;33m[ENTITY] 🧛 💀 ⚰️ [0m\n```\n{body}"
            );
            themed.insert("description".into(), json!(d.trim()));
        }
        "minimal" => {
            themed.insert("color".into(), json!(0x2c3e50));
            themed.insert("authorName".into(), json!("▫️ MINIMAL"));
            if let Some(code) = opt_str("code").filter(|s| !s.is_empty()) {
                themed.insert("description".into(), json!(format!("```{}\n{code}\n```", opt_str("language").unwrap_or("text"))));
            }
        }
        _ => {}
    }

    // Préservation de la description utilisateur si le thème l'a écrasée
    let user_desc = args.get("description").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let final_desc = themed.get("description").and_then(Value::as_str).unwrap_or("");
    if !user_desc.is_empty() && !final_desc.contains(user_desc) {
        let sep = if final_desc.is_empty() { "" } else { "\n\n" };
        themed.insert("description".into(), json!(format!("{final_desc}{sep}**[USER_NOTE]** {user_desc}")));
    }

    themed
}

// ============================================================================
// GUIDE INTERACTIF & VALIDATION INTELLIGENTE (embedHelper.ts)
// ============================================================================

fn suggest_theme(params: &Value) -> Option<&'static str> {
    let title = params["title"].as_str().unwrap_or("").to_lowercase();
    let desc = params["description"].as_str().unwrap_or("").to_lowercase();

    if title.contains("rapport") || title.contains("stat") || desc.contains("données") {
        return Some("💡 Suggestion: Utilisez theme: \"data_report\" pour un rapport avec indicateurs");
    }
    if title.contains("statut") || title.contains("état") || desc.contains("opérationnel") {
        return Some("💡 Suggestion: Utilisez theme: \"status_update\" pour afficher un statut système");
    }
    if title.contains("produit") || title.contains("nouveau") || desc.contains("fonctionnalité") {
        return Some("💡 Suggestion: Utilisez theme: \"product_showcase\" pour présenter un produit");
    }
    if title.contains("classement") || title.contains("top") || desc.contains("score") {
        return Some("💡 Suggestion: Utilisez theme: \"leaderboard\" pour un classement");
    }
    if title.contains("dashboard") || desc.contains("métriques") {
        return Some("💡 Suggestion: Utilisez theme: \"dashboard\" pour un tableau de bord temps réel");
    }
    if title.contains("tech") || title.contains("fonctionnalité") || desc.contains("update") {
        return Some("💡 Suggestion: Utilisez theme: \"tech_announcement\" pour une annonce technique");
    }
    if title.contains("actualités") || title.contains("news") || desc.contains("social") {
        return Some("💡 Suggestion: Utilisez theme: \"social_feed\" pour un contenu social");
    }
    None
}

fn generate_help_response(params: &Value) -> String {
    let mut guide = Vec::new();
    guide.push("📚 **GUIDE RAPIDE - creer_embed()**\n".to_string());

    guide.push("✅ **ÉTAPE 1: Paramètres obligatoires**".to_string());
    guide.push(format!(
        "• channelId: {}",
        if js::text(params, "channelId").is_some() { "✅ Configuré" } else { "❌ Manquant - OBLIGATOIRE" }
    ));
    guide.push(format!(
        "• title: {}",
        if js::text(params, "title").is_some() { "✅ Configuré" } else { "❌ Manquant - OBLIGATOIRE" }
    ));
    guide.push(format!(
        "• description: {}\n",
        if js::text(params, "description").is_some() { "✅ Configurée" } else { "❌ Manquante - OBLIGATOIRE" }
    ));

    guide.push("✅ **ÉTAPE 2: Thème (recommandé)**".to_string());
    if let Some(theme) = js::text(params, "theme") {
        guide.push(format!("• theme: ✅ \"{theme}\" appliqué"));
    } else {
        guide.push("• theme: ❌ Non défini".to_string());
        guide.push("  💡 Utilisez un thème pour accélérer la création:".to_string());
        guide.push("  → data_report (rapports)".to_string());
        guide.push("  → status_update (statuts)".to_string());
        guide.push("  → product_showcase (produits)".to_string());
        guide.push("  → leaderboard (classements)".to_string());
        guide.push("  → cyberpunk (futuriste)".to_string());
        guide.push("  → cyber_code (terminal & code)".to_string());
        guide.push("  → sentinel_alpha (🚨 trading signals)".to_string());
        guide.push("  → deep_logic (🧠 reasoning & analysis)".to_string());
        guide.push("  → matrix_rain (🕶️ hacker styles)".to_string());
        guide.push("  → trading_master (💰 finance hub)".to_string());
        guide.push("  → nebula_vision (🌌 AI vision)".to_string());
        guide.push("  → dashboard (métriques)\n".to_string());
    }

    guide.push("✅ **ÉTAPE 3: Images (optionnel)**".to_string());
    guide.push(format!(
        "• image: {}",
        if js::text(params, "image").is_some() { "✅ Configurée" } else { "❌ Non définie - Grande image en bas" }
    ));
    guide.push(format!(
        "• thumbnail: {}",
        if js::text(params, "thumbnail").is_some() {
            "✅ Configurée"
        } else {
            "❌ Non définie - Petite image haut-droite"
        }
    ));
    guide.push(format!(
        "• authorIcon: {}\n",
        if js::text(params, "authorIcon").is_some() {
            "✅ Configurée"
        } else {
            "❌ Non définie - Icône auteur haut-gauche"
        }
    ));

    guide.push("✅ **ÉTAPE 4: Interactivité (optionnel)**".to_string());
    let btn_len = params["buttons"].as_array().map_or(0, Vec::len);
    if btn_len > 0 {
        guide.push(format!("• buttons: ✅ {btn_len} bouton(s) configuré(s)"));
    } else {
        guide.push("• buttons: ❌ Aucun bouton - Embed non interactif".to_string());
        guide.push("  💡 Ajoutez des boutons pour l'engagement".to_string());
    }
    let menu_len = params["selectMenus"].as_array().map_or(0, Vec::len);
    if menu_len > 0 {
        guide.push(format!("• selectMenus: ✅ {menu_len} menu(s) configuré(s)"));
    }

    guide.push("\n✅ **ÉTAPE 5: Fonctionnalités avancées (optionnel)**".to_string());
    if params["autoUpdate"]["enabled"].as_bool() == Some(true) {
        guide.push("• autoUpdate: ✅ Mise à jour automatique activée".to_string());
    }
    let pb_len = params["progressBars"].as_array().map_or(0, Vec::len);
    if pb_len > 0 {
        guide.push(format!("• progressBars: ✅ {pb_len} barre(s) de progression"));
    }
    let chart_len = params["charts"].as_array().map_or(0, Vec::len);
    if chart_len > 0 {
        guide.push(format!("• charts: ✅ {chart_len} graphique(s) ASCII"));
    }

    guide.push("\n💡 **CONSEILS CONTEXTUELS:**".to_string());
    if let Some(s) = suggest_theme(params) {
        guide.push(s.to_string());
    }
    let title_low = params["title"].as_str().unwrap_or("").to_lowercase();
    if title_low.contains("rapport") || title_low.contains("stat") {
        guide.push("💡 Astuce image: Ajoutez thumbnail avec un emoji ou une icône (ex: 📊, 📈)".to_string());
    }
    if title_low.contains("produit") {
        guide.push("💡 Astuce image: Ajoutez image avec une capture d'écran du produit".to_string());
    }
    if title_low.contains("classement") {
        guide.push("💡 Astuce image: Ajoutez thumbnail avec 🏆 ou 🥇".to_string());
    }
    if js::text(params, "image").is_none() && js::text(params, "thumbnail").is_none() {
        guide.push("💡 Astuce: Ajoutez image ou thumbnail pour rendre l'embed plus visuel".to_string());
    }
    if title_low.contains("rapport") || title_low.contains("dashboard") {
        guide.push("💡 Suggestion: Ajoutez un bouton \"🔄 Actualiser\" pour rafraîchir les données".to_string());
    }
    if title_low.contains("produit") {
        guide.push("💡 Suggestion: Ajoutez des boutons \"🛒 Acheter\" et \"📖 En savoir plus\"".to_string());
    }
    if title_low.contains("sondage") || title_low.contains("vote") {
        guide.push("💡 Suggestion: Ajoutez des boutons de vote (Option A, Option B, Option C)".to_string());
    }
    if btn_len == 0 {
        guide.push("💡 Astuce: Ajoutez des boutons pour rendre l'embed interactif".to_string());
    }

    guide.push("\n🚀 **PHASE 1 ENHANCEMENT (automatique):**".to_string());
    guide.push("• Cache local d'images activé".to_string());
    guide.push("• Fallback intelligent activé".to_string());
    guide.push("• Validation URL activée".to_string());
    guide.push("• Optimisation Discord activée".to_string());

    let example = match js::text(params, "theme") {
        Some("data_report") => {
            "creer_embed({\n  channelId: 'VOTRE_ID',\n  theme: 'data_report',\n  title: '📊 Rapport de Données',\n  \
             description: 'Résultats et analyses:',\n  fields: [\n    \
             { name: '📈 Indicateur 1', value: '1,234 (↑ 12%)', inline: true },\n    \
             { name: '📉 Indicateur 2', value: '567 (↓ 3%)', inline: true },\n    \
             { name: '📋 Détails', value: 'Analyse complète...', inline: false }\n  ]\n});"
        }
        Some("status_update") => {
            "creer_embed({\n  channelId: 'VOTRE_ID',\n  theme: 'status_update',\n  title: '🔄 Mise à jour de Statut',\n  \
             description: 'État actuel du système:',\n  fields: [\n    \
             { name: '🟢 Service A', value: 'OPÉRATIONNEL', inline: true },\n    \
             { name: '🟢 Service B', value: 'OPÉRATIONNEL', inline: true },\n    \
             { name: '📝 Notes', value: 'Dernière MAJ: {timestamp}', inline: false }\n  ],\n  \
             buttons: [\n    { label: '🔄 Actualiser', style: 'Primary', action: 'refresh' }\n  ]\n});"
        }
        Some("cyberpunk") => {
            "creer_embed({\n  channelId: 'VOTRE_ID',\n  theme: 'cyberpunk',\n  title: '🌆 Terminal Cyberpunk',\n  \
             description: 'Procotole Alpha-1 activé. Analyse de la matrice...',\n  charts: [\n    \
             { title: 'Signal Stabilité', type: 'sparkline', data: [10, 20, 15, 30, 25, 40] }\n  ],\n  \
             buttons: [\n    { label: '🔮 Décoder', style: 'Primary', action: 'custom', custom_id: 'btn_decode' }\n  ]\n});"
        }
        Some("cyber_code") => {
            "creer_embed({\n  channelId: 'VOTRE_ID',\n  theme: 'cyber_code',\n  title: '💻 SYSTEM CORE',\n  \
             themeOptions: {\n    terminal: true,\n    code: 'const access = \"granted\";\\nconsole.log(access);',\n    \
             language: 'typescript'\n  }\n});"
        }
        _ => {
            "creer_embed({\n  channelId: 'VOTRE_ID',\n  theme: 'minimal',\n  title: '📝 Mon Titre',\n  \
             description: 'Description principale ici...',\n  fields: [\n    \
             { name: 'Info 1', value: 'Donnée 1', inline: true },\n    \
             { name: 'Info 2', value: 'Donnée 2', inline: true }\n  ]\n});"
        }
    };

    format!(
        "{}\n\n💻 **EXEMPLE DE CODE:**\n```typescript\n{example}\n```\n\n\
         📚 **DOCUMENTATION COMPLÈTE:**\nVoir GUIDE_CREER_EMBED_INTUITIF.md pour tous les exemples !",
        guide.join("\n")
    )
}

fn validate_intelligent(params: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    if js::text(params, "channelId").is_none() {
        errors.push("❌ ERREUR: channelId manquant".to_string());
        errors.push("💡 SOLUTION: Ajoutez channelId avec l'ID de votre canal Discord".to_string());
    }
    if js::text(params, "title").is_none() {
        errors.push("❌ ERREUR: title manquant".to_string());
        errors.push("💡 SOLUTION: Ajoutez un title (titre) à votre embed".to_string());
    }
    if js::text(params, "description").is_none() {
        errors.push("❌ ERREUR: description manquante".to_string());
        errors.push("💡 SOLUTION: Ajoutez une description (texte principal)".to_string());
    }
    errors
}

// ============================================================================
// GÉNÉRATEUR DE CODE TYPESCRIPT (generateCode: true)
// ============================================================================

fn random_base36(len: usize) -> String {
    const ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    (0..len).map(|_| ALPHABET[rand::random_range(0..ALPHABET.len())] as char).collect()
}

fn now_millis() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
}

fn generate_typescript_code(args: &Value) -> String {
    let params = match js::text(args, "theme") {
        Some(t) => Value::Object(apply_theme(t, args)),
        None => args.clone(),
    };

    let mut buttons = params["buttons"].as_array().cloned().unwrap_or_default();
    if js::text(args, "theme") == Some("noel") && buttons.is_empty() {
        buttons.push(json!({
            "label": "🎁 Cadeau",
            "style": "Success",
            "emoji": "🎁",
            "action": "custom",
            "customData": {
                "embed": {
                    "title": "🎁 Votre Cadeau de Noël !",
                    "description": "✨ Voici votre récompense spéciale !\\n\\n🎄 Image de Noël 4K : [Cliquez ici](https://unsplash.com/s/photos/christmas-4k)\\n\\n🌟 Joyeuses fêtes !",
                    "color": 0x00ff00
                }
            }
        }));
    }

    let mut code = Vec::new();
    code.push(
        "// ============================================================================\n\
         // EMBED DISCORD - CODE GÉNÉRÉ AUTOMATIQUEMENT\n\
         // ============================================================================"
            .to_string(),
    );
    code.push(format!("// Date de génération: {}", Local::now().format("%d/%m/%Y %H:%M:%S")));
    code.push(format!("// Thème: {}", js::text(args, "theme").unwrap_or("custom")));
    code.push("//".to_string());
    code.push("// Utilisation: Copiez ce code dans votre fichier TypeScript".to_string());
    code.push("// Imports nécessaires:".to_string());
    code.push("// import { EmbedBuilder, ActionRowBuilder, ButtonBuilder, ButtonStyle } from 'discord.js';".to_string());
    code.push("// import { Client } from 'discord.js';".to_string());
    if buttons.iter().any(|b| b["action"].as_str() == Some("modal")) {
        code.push("// import { ModalBuilder, TextInputBuilder, TextInputStyle } from 'discord.js';".to_string());
    }
    code.push(String::new());
    code.push("// ============================================================================".to_string());
    code.push(String::new());

    let channel_id = js::text(&params, "channelId").unwrap_or("YOUR_CHANNEL_ID");
    let embed_id = format!("embed_{}_{}", now_millis(), random_base36(9));

    if let Some(theme) = js::text(args, "theme") {
        code.push(format!("// 🎨 Thème appliqué: {theme}"));
        code.push(String::new());
    }

    code.push(
        "// ============================================================================\n\
         // FONCTION DE CRÉATION DE L'EMBED\n\
         // ============================================================================"
            .to_string(),
    );
    code.push(String::new());
    code.push("async function createEmbed(channelId: string, client: Client) {".to_string());
    code.push("  const embed = new EmbedBuilder();".to_string());
    code.push("  ".to_string());

    if let Some(t) = js::text(&params, "title") {
        code.push("  // Titre de l'embed".to_string());
        code.push(format!("  embed.setTitle('{t}');"));
        code.push("  ".to_string());
    }
    if let Some(d) = js::text(&params, "description") {
        let esc = d.replace('`', "\\`").replace('\n', "\\n");
        code.push("  // Description principale".to_string());
        code.push(format!("  embed.setDescription(`{esc}`);"));
        code.push("  ".to_string());
    }
    if let Some(c) = params.get("color").filter(|v| js::truthy(v)) {
        code.push("  // Couleur de l'embed".to_string());
        let s = c.as_str().map(str::to_string).unwrap_or_else(|| c.to_string());
        code.push(format!("  embed.setColor('{s}');"));
        code.push("  ".to_string());
    }
    if let Some(an) = js::text(&params, "authorName") {
        code.push("  // Auteur (haut-gauche avec icône PETITE)".to_string());
        code.push("  embed.setAuthor({".to_string());
        code.push(format!("    name: '{an}',"));
        if let Some(u) = js::text(&params, "authorUrl") {
            code.push(format!("    url: '{u}',"));
        }
        if let Some(i) = js::text(&params, "authorIcon") {
            code.push(format!("    iconURL: '{i}',"));
        }
        code.push("  });".to_string());
        code.push("  ".to_string());
    }
    if let Some(th) = js::text(&params, "thumbnail") {
        code.push("  // Thumbnail (haut-droite - image MOYENNE)".to_string());
        code.push(format!("  embed.setThumbnail('{th}');"));
        code.push("  ".to_string());
    }
    if let Some(img) = js::text(&params, "image") {
        code.push("  // Image principale (bas - image GRANDE)".to_string());
        code.push(format!("  embed.setImage('{img}');"));
        code.push("  ".to_string());
    }
    if let Some(ft) = js::text(&params, "footerText") {
        code.push("  // Footer (bas-gauche avec icône PETITE)".to_string());
        code.push("  embed.setFooter({".to_string());
        code.push(format!("    text: '{ft}',"));
        if let Some(fi) = js::text(&params, "footerIcon") {
            code.push(format!("    iconURL: '{fi}',"));
        }
        code.push("  });".to_string());
        code.push("  ".to_string());
    }
    if params.get("timestamp").and_then(Value::as_bool) != Some(false) {
        code.push("  // Timestamp actuel".to_string());
        code.push("  embed.setTimestamp();".to_string());
        code.push("  ".to_string());
    }
    if let Some(u) = js::text(&params, "url") {
        code.push("  // URL cliquable".to_string());
        code.push(format!("  embed.setURL('{u}');"));
        code.push("  ".to_string());
    }
    if let Some(fields) = params["fields"].as_array().filter(|a| !a.is_empty()) {
        code.push("  // Champs additionnels".to_string());
        code.push("  embed.addFields(".to_string());
        for f in fields {
            let inline = if js::flag(f, "inline") { ", inline: true" } else { "" };
            let name = f["name"].as_str().unwrap_or("");
            let val = f["value"].as_str().unwrap_or("").replace('`', "\\`").replace('\n', "\\n");
            code.push(format!("    {{ name: '{name}', value: `{val}`{inline} }},"));
        }
        code.push("  );".to_string());
        code.push("  ".to_string());
    }
    if !buttons.is_empty() {
        code.push("  // ============================================================================".to_string());
        code.push("  // BOUTONS".to_string());
        code.push("  // ============================================================================".to_string());
        code.push("  ".to_string());
        code.push("  const components: ActionRowBuilder<ButtonBuilder>[] = [];".to_string());
        code.push("  const row = new ActionRowBuilder<ButtonBuilder>();".to_string());
        code.push("  ".to_string());
        code.push(format!("  const buttonId = '{embed_id}';"));
        code.push("  ".to_string());
        for (idx, btn) in buttons.iter().enumerate() {
            let label = btn["label"].as_str().unwrap_or("");
            let style = match btn["style"].as_str().unwrap_or("Primary") {
                "Secondary" => "ButtonStyle.Secondary",
                "Success" => "ButtonStyle.Success",
                "Danger" => "ButtonStyle.Danger",
                _ => "ButtonStyle.Primary",
            };
            let emoji = js::text(btn, "emoji").map(|e| format!(".setEmoji('{e}')")).unwrap_or_default();
            code.push(format!("  // Bouton {}: {label}", idx + 1));
            code.push(format!("  const button{} = new ButtonBuilder()", idx + 1));
            code.push(format!("    .setCustomId(buttonId + '_{idx}')"));
            code.push(format!("    .setLabel('{label}')"));
            code.push(format!("    .setStyle({style}){emoji});"));
            code.push(format!("  row.addComponents(button{});", idx + 1));
            code.push("  ".to_string());
        }
        code.push("  components.push(row);".to_string());
        code.push("  ".to_string());
    }

    code.push("  // Envoi de l'embed".to_string());
    code.push("  const channel = await client.channels.fetch(channelId);".to_string());
    code.push("  if (!channel || !('send' in channel)) {".to_string());
    code.push("    throw new Error('Canal invalide');".to_string());
    code.push("  }".to_string());
    code.push("  ".to_string());
    code.push("  const message = await channel.send({".to_string());
    let content_expr = js::text(&params, "content").map(|c| format!("'{c}'")).unwrap_or_else(|| "undefined".into());
    code.push(format!("    content: {content_expr},"));
    code.push("    embeds: [embed],".to_string());
    code.push(format!("    components: {},", if buttons.is_empty() { "undefined" } else { "components" }));
    code.push("  });".to_string());
    code.push("  ".to_string());
    code.push("  Logger.info(`✅ Embed créé | ID: ${message.id}`);".to_string());
    code.push("  return message;".to_string());
    code.push("}".to_string());
    code.push(String::new());
    code.push("// ============================================================================".to_string());
    code.push("// APPEL DE LA FONCTION".to_string());
    code.push("// ============================================================================".to_string());
    code.push(String::new());
    code.push(format!("// Pour utiliser: await createEmbed('{channel_id}', client);"));
    code.push(String::new());
    code.join("\n")
}

// ============================================================================
// CONVERSION SVG → PNG VIA RESVG + CACHE LOCAL
// ============================================================================

fn render_svg_to_png(svg_bytes: &[u8], size: u32) -> Result<Vec<u8>> {
    let opt = usvg::Options::default();
    let resolvers = usvg::Resolvers::default();
    let tree = usvg::Tree::from_data(svg_bytes, &opt, &resolvers)
        .map_err(|e| format!("Échec décodage SVG : {e}"))?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size).ok_or("Taille de pixmap invalide")?;
    let tree_size = tree.size();
    let scale = (size as f32 / tree_size.width()).min(size as f32 / tree_size.height());
    let tx = (size as f32 - tree_size.width() * scale) / 2.0;
    let ty = (size as f32 - tree_size.height() * scale) / 2.0;
    let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap.encode_png().map_err(|e| format!("Échec encodage PNG : {e}").into())
}

async fn convert_svg_url_to_png(app: &App, svg_url: &str, size: u32) -> Result<(String, Vec<u8>)> {
    let mut hasher = DefaultHasher::new();
    svg_url.hash(&mut hasher);
    let filename = format!("{:016x}.png", hasher.finish());
    let cache_dir = app.config.home.join("cache").join("svg-png");
    let cache_path = cache_dir.join(&filename);

    if let Ok(cached) = fs::read(&cache_path).await {
        tracing::debug!("[SVG Converter] Cache hit pour {svg_url}");
        return Ok((filename, cached));
    }

    tracing::info!("[SVG Converter] Conversion de {svg_url} en PNG...");
    let resp = app.rest.fetch(svg_url).await?;
    if !resp.status().is_success() {
        return Err(format!("Failed to download: {}", resp.status()).into());
    }
    let svg_bytes = resp.bytes().await?;
    let png_bytes = render_svg_to_png(&svg_bytes, size)?;

    if fs::create_dir_all(&cache_dir).await.is_ok() {
        let _ = fs::write(&cache_path, &png_bytes).await;
    }
    Ok((filename, png_bytes))
}

// ============================================================================
// TEMPLATES & ACTIONS PERSISTANTES
// ============================================================================

async fn load_template(app: &App, name: &str) -> Option<Value> {
    let path = app.config.home.join("embed-templates.json");
    let raw = fs::read_to_string(path).await.ok()?;
    let json: Value = serde_json::from_str(&raw).ok()?;
    json.get(name).cloned()
}

async fn save_template(app: &App, name: &str, embed_data: &Value) -> Result<()> {
    let path = app.config.home.join("embed-templates.json");
    let mut templates = fs::read_to_string(&path)
        .await
        .ok()
        .and_then(|s| serde_json::from_str::<Map<String, Value>>(&s).ok())
        .unwrap_or_default();
    templates.insert(name.to_string(), embed_data.clone());
    fs::write(&path, serde_json::to_string_pretty(&Value::Object(templates))?).await?;
    Ok(())
}

fn build_button_action(btn: &Value) -> Value {
    let label = btn["label"].as_str().unwrap_or("");
    let cd = btn.get("customData");
    let ephemeral = cd.and_then(|c| c.get("ephemeral")).and_then(Value::as_bool) != Some(false);
    let msg_content = || {
        cd.and_then(|c| js::text(c, "message"))
            .or_else(|| js::text(btn, "value"))
            .map(str::to_string)
            .unwrap_or_else(|| format!("{label} cliqué !"))
    };

    match btn["action"].as_str().unwrap_or("none") {
        "link" => match js::text(btn, "value") {
            Some(url) => json!({ "type": "link", "url": url }),
            None => json!({ "type": "message", "content": "Lien non configuré", "ephemeral": true }),
        },
        "delete" => json!({ "type": "delete" }),
        "edit" => json!({ "type": "edit", "newEmbed": cd.and_then(|c| c.get("embed")).cloned().unwrap_or(Value::Null) }),
        "refresh" => json!({ "type": "refresh" }),
        "role" => match js::text(btn, "roleId") {
            Some(role_id) => json!({ "type": "role", "roleId": role_id }),
            None => json!({ "type": "message", "content": "Rôle non configuré", "ephemeral": true }),
        },
        "message" => json!({ "type": "message", "content": msg_content(), "ephemeral": ephemeral }),
        "embed" => json!({
            "type": "embed",
            "embed": cd.and_then(|c| c.get("embed")).cloned().unwrap_or(Value::Null),
            "ephemeral": ephemeral
        }),
        "custom" => {
            if let Some(emb) = cd.and_then(|c| c.get("embed")).filter(|v| !v.is_null()) {
                json!({ "type": "embed", "embed": emb, "ephemeral": ephemeral })
            } else {
                json!({ "type": "message", "content": msg_content(), "ephemeral": ephemeral })
            }
        }
        _ => json!({ "type": "message", "content": format!("{label} cliqué !"), "ephemeral": true }),
    }
}

fn build_menu_action(menu: &Value) -> Value {
    let cd = menu.get("customData");
    let action = menu["action"].as_str().unwrap_or("message");
    match action {
        "link" => match js::text(menu, "url") {
            Some(url) => {
                let mut o = Map::new();
                o.insert("type".into(), json!("link"));
                o.insert("url".into(), json!(url));
                if let Some(t) = js::text(menu, "template") {
                    o.insert("template".into(), json!(t));
                }
                Value::Object(o)
            }
            None => json!({ "type": "message", "content": "Lien non configuré", "ephemeral": true }),
        },
        "delete" => json!({ "type": "delete" }),
        "edit" => json!({ "type": "edit", "newEmbed": cd.and_then(|c| c.get("embed")).cloned().unwrap_or(Value::Null) }),
        "refresh" => json!({ "type": "refresh" }),
        "role" => match js::text(menu, "roleId") {
            Some(role_id) => json!({ "type": "role", "roleId": role_id }),
            None => json!({ "type": "message", "content": "Rôle non configuré", "ephemeral": true }),
        },
        "embed" => match cd.and_then(|c| c.get("embed")).filter(|v| !v.is_null()) {
            Some(emb) => json!({ "type": "embed", "embed": emb, "ephemeral": true }),
            None => json!({ "type": "message", "content": "Embed non configuré", "ephemeral": true }),
        },
        "modal" => match cd.and_then(|c| js::text(c, "modalId")) {
            Some(id) => json!({ "type": "modal", "modalId": id }),
            None => json!({ "type": "message", "content": "Modal non configuré", "ephemeral": true }),
        },
        "custom" => json!({
            "type": "custom",
            "handler": cd.and_then(|c| js::text(c, "handler")).unwrap_or("customHandler")
        }),
        _ => {
            let mut o = Map::new();
            o.insert("type".into(), json!("message"));
            o.insert(
                "content".into(),
                json!(js::text(menu, "content").map(str::to_string).unwrap_or_else(|| format!("Sélection: {action}"))),
            );
            if let Some(t) = js::text(menu, "template") {
                o.insert("template".into(), json!(t));
            }
            o.insert("ephemeral".into(), json!(true));
            Value::Object(o)
        }
    }
}

// ============================================================================
// POINT D'ENTRÉE PRINCIPAL : creer_embed
// ============================================================================

pub async fn creer_embed(app: &Arc<App>, args: &Value) -> Result<String> {
    if js::flag(args, "lite") {
        return crate::tools::embed_lite::create(app, args).await;
    }

    if js::flag(args, "help") {
        return Ok(generate_help_response(args));
    }

    if js::text(args, "channelId").is_none() {
        return Ok("❌ **ERREUR: channelId est requis**\n\nUtilisez `help: true` pour voir la documentation.".into());
    }

    let errors = validate_intelligent(args);
    if !errors.is_empty() {
        return Ok(format!(
            "❌ **ERREURS À CORRIGER:**\n\n{}\n\n⚠️ **Donnez-moi uniquement les informations manquantes, pas de guide.**",
            errors.join("\n")
        ));
    }

    if js::flag(args, "generateCode") {
        return Ok(generate_typescript_code(args));
    }

    match creer_embed_inner(app, args).await {
        Ok(msg) => Ok(msg),
        Err(e) => {
            tracing::error!("❌ [creer_embed] {}", e.message);
            Ok(format_error(&e))
        }
    }
}

fn validate_content_safety(data: &Map<String, Value>) -> Result<()> {
    let check_fixup = |text: Option<&str>, field_name: &str| -> Result<()> {
        if let Some(t) = text
            && RE_FIXUP.is_match(t)
        {
            return Err(format!(
                "❌ **PROBLÈME DÉTECTÉ DANS {}**\n\n\
                 Les liens de type \"fixupx.com\" ou \"vxtwitter.com\" ne fonctionnent PAS correctement à l'intérieur d'un embed Discord (pas d'aperçu/player).\n\n\
                 ✅ **SOLUTION OBLIGATOIRE:**\n\
                 Déplacez ce lien dans le paramètre `content` de creer_embed (qui est hors de l'embed visuel) pour qu'il s'affiche correctement.",
                field_name.to_uppercase()
            )
            .into());
        }
        Ok(())
    };

    let check_md_img = |text: Option<&str>, field_name: &str| -> Result<()> {
        if let Some(t) = text
            && RE_MARKDOWN_IMG.is_match(t)
            && RE_IMG_EXT.is_match(t)
        {
            return Err(format!(
                "⛔ SÉCURITÉ: Vous essayez d'insérer une image via le texte dans '{field_name}'.\n\
                 DISCORD NE RENDERISE PAS LES IMAGES MARKDOWN DANS LES EMBEDS.\n\
                 ❌ INTERDIT: ![img](url) ou [Image: url]\n\
                 ✅ SOLUTION: Utilisez les paramètres 'image' (grande image bas) ou 'thumbnail' (petite image haut-droite)."
            )
            .into());
        }
        Ok(())
    };

    let get_s = |k: &str| data.get(k).and_then(Value::as_str);
    for key in ["title", "description", "authorName", "footerText"] {
        check_fixup(get_s(key), key)?;
    }
    if let Some(fields) = data.get("fields").and_then(Value::as_array) {
        for (i, f) in fields.iter().enumerate() {
            check_fixup(f["name"].as_str(), &format!("field[{i}].name"))?;
            check_fixup(f["value"].as_str(), &format!("field[{i}].value"))?;
        }
    }

    for key in ["title", "description", "authorName", "footerText"] {
        check_md_img(get_s(key), key)?;
    }
    if let Some(fields) = data.get("fields").and_then(Value::as_array) {
        for (i, f) in fields.iter().enumerate() {
            check_md_img(f["name"].as_str(), &format!("fields[{i}].name"))?;
            check_md_img(f["value"].as_str(), &format!("fields[{i}].value"))?;
        }
    }
    Ok(())
}

async fn creer_embed_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;

    let orig_channel_id = js::text(args, "channelId").ok_or("channelId manquant")?;
    let mut final_channel_id = orig_channel_id.to_string();

    // Override canal Sentinel
    if let Some(an) = js::text(args, "authorName")
        && an.to_uppercase().contains("SENTINEL")
    {
        tracing::info!("🚨 [SENTINEL] Détection Sentinel (Author) - Force Canal: {}", app.config.sentinel_channel_id);
        final_channel_id = app.config.sentinel_channel_id.clone();
    } else if let Some(t) = js::text(args, "title")
        && t.contains("ALERTE DE CAPITULATION")
    {
        tracing::info!("🚨 [SENTINEL] Détection Sentinel (Titre) - Force Canal: {}", app.config.sentinel_channel_id);
        final_channel_id = app.config.sentinel_channel_id.clone();
    }

    let channel = app.channel(&final_channel_id).await?;
    if !is_sendable(&channel) {
        return Err("Canal invalide ou inaccessible".into());
    }

    // Template + Thème + Args
    let mut embed_data = Map::new();
    if let Some(tpl_name) = js::text(args, "templateName") {
        let Some(tpl) = load_template(app, tpl_name).await else {
            return Ok(format!("❌ Template '{tpl_name}' non trouvé"));
        };
        if let Some(obj) = tpl.as_object() {
            embed_data = obj.clone();
        }
    }

    if let Some(theme) = js::text(args, "theme") {
        if !VALID_THEMES.contains(&theme) {
            tracing::warn!("[EMBEDS] Thème invalide '{theme}' - Fallback vers custom");
        } else {
            for (k, v) in apply_theme(theme, args) {
                embed_data.insert(k, v);
            }
        }
    }

    let mut data_to_use = embed_data;
    if let Some(obj) = args.as_object() {
        for (k, v) in obj {
            if !v.is_null() {
                data_to_use.insert(k.clone(), v.clone());
            }
        }
    }

    // Troncation intelligente
    let truncation = validate_and_truncate_embed(
        data_to_use.get("title").and_then(Value::as_str),
        data_to_use.get("description").and_then(Value::as_str),
        data_to_use.get("authorName").and_then(Value::as_str),
        data_to_use.get("footerText").and_then(Value::as_str),
        data_to_use.get("fields").and_then(Value::as_array).map(Vec::as_slice),
    );
    if truncation.truncated {
        if let Some(ref t) = truncation.title {
            data_to_use.insert("title".into(), json!(t));
        }
        if let Some(ref d) = truncation.description {
            data_to_use.insert("description".into(), json!(d));
        }
        if let Some(ref a) = truncation.author_name {
            data_to_use.insert("authorName".into(), json!(a));
        }
        if let Some(ref f) = truncation.footer_text {
            data_to_use.insert("footerText".into(), json!(f));
        }
        if data_to_use.contains_key("fields") {
            let fs: Vec<Value> = truncation
                .fields
                .iter()
                .map(|f| json!({ "name": f.name, "value": f.value, "inline": f.inline }))
                .collect();
            data_to_use.insert("fields".into(), Value::Array(fs));
        }
        tracing::info!("[EMBEDS] 📏 Contenu tronqué: {}", truncation.warnings.join(", "));
    }

    // Garde-fous de sécurité contenu
    validate_content_safety(&data_to_use)?;

    // Validation des mentions Discord
    if let Some(t) = data_to_use.get("title").and_then(Value::as_str).filter(|s| !s.is_empty())
        && let Err(details) = validate_discord_mentions(t)
    {
        return Ok(mention_error_message(&details, "le titre"));
    }
    if let Some(d) = data_to_use.get("description").and_then(Value::as_str).filter(|s| !s.is_empty())
        && let Err(details) = validate_discord_mentions(d)
    {
        return Ok(mention_error_message(&details, "la description"));
    }

    let variables = args.get("variables").and_then(Value::as_object);
    let auto_table = args.get("autoTable").and_then(Value::as_bool).unwrap_or(true);
    let mut warnings: Vec<String> = Vec::new();
    let mut embed = Map::new();

    // Preset statut (badge + couleur par défaut si aucune couleur/thème)
    if let Some(status_str) = js::text(args, "status")
        && let Some((badge, status_color)) = status_preset(status_str)
    {
        if let Some(t) = data_to_use.get("title").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string) {
            if !t.contains(badge) {
                data_to_use.insert("title".into(), json!(format!("{badge} │ {t}")));
            }
        } else {
            data_to_use.insert("title".into(), json!(badge));
        }
        if data_to_use.get("color").is_none_or(|v| !js::truthy(v)) {
            data_to_use.insert("color".into(), json!(status_color));
        }
    }

    if let Some(t) = data_to_use.get("title").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        embed.insert("title".into(), json!(replace_variables(t, variables)));
    }
    if let Some(d) = data_to_use.get("description").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        embed.insert("description".into(), json!(replace_variables(d, variables)));
    }

    if let Some(color_val) = data_to_use.get("color").filter(|v| js::truthy(v)) {
        let color = if let Some(start) = args.get("gradient").and_then(|g| g.get("start")) {
            parse_color(start, 0x000000)
        } else {
            parse_color(color_val, 0x000000)
        };
        if let Some(c) = color {
            embed.insert("color".into(), json!(c));
        }
    }

    if let Some(u) = data_to_use.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        embed.insert("url".into(), json!(u));
    }

    // Images (thumbnail, image) — validation stricte domaine de confiance + conversion SVG → PNG (256px)
    let mut attachments: Vec<FilePart> = Vec::new();
    for (field, size) in [("thumbnail", 256_u32), ("image", 256_u32)] {
        if let Some(raw_url) = data_to_use.get(field).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string) {
            if !is_local_logo_url(&raw_url) {
                return Ok(generate_guidance_message(field, &raw_url));
            }
            if is_svg_url(&raw_url) {
                match convert_svg_url_to_png(app, &raw_url, size).await {
                    Ok((name, bytes)) => {
                        embed.insert(field.into(), json!({ "url": format!("attachment://{name}") }));
                        attachments.push(FilePart { name, bytes });
                    }
                    Err(e) => tracing::warn!("[EMBED] Échec conversion SVG {field}, ignoré: {e}"),
                }
            } else {
                embed.insert(field.into(), json!({ "url": raw_url }));
            }
        }
    }

    // Raccourci cryptoLogo (accepte "btc" ou { symbol, position, format })
    let crypto_logo_spec = match args.get("cryptoLogo") {
        Some(Value::String(s)) if !s.trim().is_empty() => Some((s.trim(), "thumbnail", "png")),
        Some(Value::Object(cl)) => cl.get("symbol").and_then(Value::as_str).map(|s| {
            (
                s,
                cl.get("position").and_then(Value::as_str).unwrap_or("thumbnail"),
                cl.get("format").and_then(Value::as_str).unwrap_or("png"),
            )
        }),
        _ => None,
    };
    if let Some((sym, position, fmt)) = crypto_logo_spec
        && let Some(info) = crypto_info(sym)
    {
        let raw_logo_url = if fmt == "svg" { info.logo.replace(".png", ".svg") } else { info.logo };
        let logo_url = if is_svg_url(&raw_logo_url) {
            let px = if matches!(position, "author" | "footer") { 64 } else { 256 };
            match convert_svg_url_to_png(app, &raw_logo_url, px).await {
                Ok((name, bytes)) => {
                    attachments.push(FilePart { name: name.clone(), bytes });
                    format!("attachment://{name}")
                }
                Err(e) => {
                    tracing::warn!("[EMBED] Échec conversion SVG cryptoLogo: {e}");
                    raw_logo_url
                }
            }
        } else {
            raw_logo_url
        };
        match position {
            "thumbnail" => {
                embed.insert("thumbnail".into(), json!({ "url": logo_url }));
            }
            "image" => {
                embed.insert("image".into(), json!({ "url": logo_url }));
            }
            "author" => {
                if data_to_use.get("authorName").and_then(Value::as_str).is_none_or(str::is_empty) {
                    data_to_use.insert("authorName".into(), json!(format!("{} - {}", info.symbol.to_uppercase(), info.name)));
                }
                data_to_use.insert("authorIcon".into(), json!(logo_url));
            }
            "footer" => {
                if data_to_use.get("footerText").and_then(Value::as_str).is_none_or(str::is_empty) {
                    data_to_use.insert("footerText".into(), json!(format!("{} | cryptologos.cc", info.symbol.to_uppercase())));
                }
                data_to_use.insert("footerIcon".into(), json!(logo_url));
            }
            _ => {}
        }
    }

    // Conversion automatique SVG → PNG pour authorIcon & footerIcon
    for key in ["authorIcon", "footerIcon"] {
        if let Some(url) = data_to_use.get(key).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string)
            && is_svg_url(&url)
        {
            match convert_svg_url_to_png(app, &url, 64).await {
                Ok((name, bytes)) => {
                    data_to_use.insert(key.into(), json!(format!("attachment://{name}")));
                    attachments.push(FilePart { name, bytes });
                }
                Err(e) => {
                    tracing::error!("[EMBED] Échec conversion SVG {key}, ignoré: {e}");
                    data_to_use.remove(key);
                }
            }
        }
    }

    // Avertissements domaine non fiable pour authorIcon & footerIcon
    for key in ["authorIcon", "footerIcon"] {
        if let Some(url) = data_to_use.get(key).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
            && !is_local_logo_url(url)
            && !url.starts_with("attachment://")
        {
            warnings.push(generate_guidance_message(key, url));
            tracing::warn!("[EMBED] URL non fiable pour {key}: {url}. Acceptée avec avertissement.");
        }
    }

    // Author
    let has_author_icon = data_to_use.get("authorIcon").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
    if has_author_icon && data_to_use.get("authorName").and_then(Value::as_str).is_none_or(str::is_empty) {
        data_to_use.insert("authorName".into(), json!("\u{200b}"));
    }
    if let Some(an) = data_to_use.get("authorName").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        let mut author = Map::new();
        author.insert("name".into(), json!(replace_variables(an, variables)));
        if let Some(u) = data_to_use.get("authorUrl").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            author.insert("url".into(), json!(u));
        }
        if let Some(i) = data_to_use.get("authorIcon").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            author.insert("icon_url".into(), json!(i));
        }
        embed.insert("author".into(), Value::Object(author));
    }

    // Footer
    let has_footer_icon = data_to_use.get("footerIcon").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
    if has_footer_icon && data_to_use.get("footerText").and_then(Value::as_str).is_none_or(str::is_empty) {
        data_to_use.insert("footerText".into(), json!("\u{200b}"));
    }
    if let Some(ft) = data_to_use.get("footerText").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        let mut text = replace_variables(ft, variables);
        if let Some(g) = args.get("gradient").and_then(Value::as_object) {
            let start = g.get("start").and_then(Value::as_str).unwrap_or("");
            let end = g.get("end").and_then(Value::as_str).unwrap_or("");
            text.push_str(&format!(" | Gradient: {start} → {end}"));
        }
        let mut footer = Map::new();
        footer.insert("text".into(), json!(text));
        if let Some(fi) = data_to_use.get("footerIcon").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            footer.insert("icon_url".into(), json!(fi));
        }
        embed.insert("footer".into(), Value::Object(footer));
    }

    // Fields + metrics + checklist + charts + adaptiveLinks + progressBars + cryptoList
    let mut processed_fields = data_to_use.get("fields").and_then(Value::as_array).cloned().unwrap_or_default();

    if let Some(metrics) = args.get("metrics").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        processed_fields.extend(build_metric_fields(metrics));
    }

    if let Some(items) = args.get("checklist").and_then(Value::as_array).filter(|a| !a.is_empty())
        && let Some(field) = build_checklist_field(items, js::text(args, "checklistTitle"))
    {
        processed_fields.push(field);
    }

    if let Some(charts) = args.get("charts").and_then(Value::as_array) {
        for chart in charts {
            let ctype = chart["type"].as_str().unwrap_or("");
            let title = chart["title"].as_str().unwrap_or("");
            let data: Vec<f64> =
                chart["data"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
            let labels: Vec<String> = chart["labels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            let ascii = generate_ascii_chart(ctype, &data, &labels);
            processed_fields.push(json!({
                "name": format!("📊 {title}"),
                "value": ascii,
                "inline": chart["size"].as_str() == Some("small")
            }));
        }
    }

    if let Some(links) = args.get("adaptiveLinks").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        let text = links.iter().map(|l| adapt_link_for_user(l, "USER_ID")).collect::<Vec<_>>().join("\n");
        processed_fields.push(json!({ "name": "🔗 Liens", "value": text, "inline": false }));
    }

    if let Some(bars) = args.get("progressBars").and_then(Value::as_array) {
        for pb in bars {
            let label = pb["label"].as_str().unwrap_or("");
            let value = pb["value"].as_f64().unwrap_or(0.0);
            let max = pb["max"].as_f64().unwrap_or(100.0);
            let length = js::uint(pb, "length").unwrap_or(10) as usize;
            let bar = create_progress_bar(value, max, length);
            let pct = if max <= 0.0 { 0 } else { ((value / max) * 100.0).round() as i64 };
            processed_fields.push(json!({
                "name": label,
                "value": format!("{bar} {pct}% ({}/{})", js::num(value), js::num(max)),
                "inline": false
            }));
        }
    }

    for field in &mut processed_fields {
        let name = truncate_string(&replace_variables(field["name"].as_str().unwrap_or(""), variables), FIELD_NAME_MAX);
        let raw_val = field["value"].as_str().unwrap_or("");
        let resolved = replace_variables(raw_val, variables);
        let value = if auto_table && resolved.contains('|') {
            parse_table_formatted(&resolved)
        } else {
            resolved
        };
        let value = truncate_string(&value, FIELD_VALUE_MAX);
        let inline = field["inline"].as_bool().unwrap_or(false);
        *field = json!({ "name": name, "value": value, "inline": inline });
    }

    if let Some(cryptos) = args.get("cryptoList").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        let mut lines = Vec::new();
        for (i, c) in cryptos.iter().enumerate() {
            let sym = c["symbol"].as_str().unwrap_or("");
            let info = crypto_info(sym);
            let display = js::text(c, "name")
                .map(str::to_string)
                .or_else(|| info.as_ref().map(|x| x.name.clone()))
                .unwrap_or_else(|| sym.to_string());
            let mut chars = display.chars();
            let cap = match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            };
            let logo_link = info.as_ref().map(|x| format!("[Logo]({})", x.logo)).unwrap_or_default();
            let val = js::text(c, "value").map(|v| format!(" - {v}")).unwrap_or_default();
            let show_logo = c.get("showLogo").and_then(Value::as_bool) != Some(false);
            let line2 = if show_logo { format!("   {logo_link}") } else { String::new() };
            lines.push(format!("{}. **{cap}** ({}){val}\n{line2}", i + 1, sym.to_uppercase()));
        }
        processed_fields.push(json!({ "name": "🪙 Crypto-monnaies", "value": lines.join("\n"), "inline": false }));
    }

    if processed_fields.len() > FIELDS_MAX {
        processed_fields.truncate(FIELDS_MAX);
        warnings.push(format!("⚠️ Champs limités à {FIELDS_MAX} (limite Discord)."));
    }
    if !processed_fields.is_empty() {
        embed.insert("fields".into(), Value::Array(processed_fields.clone()));
    }

    if data_to_use.get("timestamp").and_then(Value::as_bool) != Some(false) {
        embed.insert("timestamp".into(), json!(js::iso_now()));
    }

    if args.get("strictValidation").and_then(Value::as_bool).unwrap_or(true) {
        let len_warnings = validate_field_length(
            &processed_fields,
            data_to_use.get("title").and_then(Value::as_str),
            data_to_use.get("description").and_then(Value::as_str),
            data_to_use.get("footerText").and_then(Value::as_str),
        );
        if !len_warnings.is_empty() {
            tracing::warn!("⚠️ Avertissements: {:?}", len_warnings);
        }
    }

    let embed_val = Value::Object(embed);
    if let Some(tpl_name) = js::text(args, "saveAsTemplate") {
        save_template(app, tpl_name, &embed_val).await?;
        tracing::info!("💾 Template '{tpl_name}' sauvegardé");
    }

    let embed_id = format!("embed_{}_{}", now_millis(), random_base36(9));

    // Composants (boutons, selectMenus, adaptiveLinks)
    let mut components: Vec<Value> = Vec::new();
    let mut standard_button_ids: Vec<String> = Vec::new();
    let mut persistent_button_ids: Vec<String> = Vec::new();

    if let Some(buttons) = args.get("buttons").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        let mut row_components = Vec::new();
        for (idx, raw_btn) in buttons.iter().enumerate() {
            let mut btn = raw_btn.clone();
            let label = btn["label"].as_str().unwrap_or("").to_string();
            let action = btn["action"].as_str().unwrap_or("none").to_string();
            let persistent = js::flag(&btn, "persistent");

            // Garde-fous
            if let Some(cid) = js::text(&btn, "custom_id") {
                if !RE_SAFE_ID.is_match(cid) {
                    return Err(format!(
                        "🛡️ GARDE-FOU: L'ID '{cid}' est invalide. Utilisez uniquement lettres, chiffres, tirets (-) et underscores (_)."
                    )
                    .into());
                }
                if js::len(cid) > 50 {
                    return Err(format!("🛡️ GARDE-FOU: L'ID '{cid}' est trop long (max 50 caractères).").into());
                }
            }
            if action == "link" {
                let val = js::text(&btn, "value").unwrap_or("");
                if !val.starts_with("http") && !val.starts_with("discord://") {
                    return Err(format!(
                        "🛡️ GARDE-FOU: Le bouton '{label}' (link) nécessite une URL valide dans 'value' (http... ou discord://...)."
                    )
                    .into());
                }
            }
            if action == "role" && js::text(&btn, "roleId").is_none() {
                return Err(format!("🛡️ GARDE-FOU: Le bouton '{label}' (role) nécessite un 'roleId' valide.").into());
            }
            if action == "message" || action == "custom" {
                let has_content = btn.get("customData").and_then(|c| js::text(c, "message")).is_some()
                    || js::text(&btn, "value").is_some()
                    || btn.get("customData").and_then(|c| c.get("embed")).is_some_and(|v| !v.is_null());
                if !has_content {
                    if !btn["customData"].is_object() {
                        btn["customData"] = json!({});
                    }
                    btn["customData"]["message"] = json!(format!("Action {label} effectuée ✅"));
                }
            }

            let button_id = if let Some(cid) = js::text(&btn, "custom_id") {
                cid.to_string()
            } else if persistent {
                format!("pb_TEMP_{idx}_{}", now_millis())
            } else {
                format!("embedv2_{embed_id}_{action}_{}_{}", now_millis(), random_base36(5))
            };

            let mut comp = Map::new();
            comp.insert("type".into(), json!(2));
            comp.insert("label".into(), json!(label));
            if action == "link"
                && let Some(url) = js::text(&btn, "value")
            {
                comp.insert("style".into(), json!(5));
                comp.insert("url".into(), json!(url));
            } else {
                let style = match btn["style"].as_str().unwrap_or("Primary").to_lowercase().as_str() {
                    "secondary" => 2,
                    "success" => 3,
                    "danger" => 4,
                    "link" => 5,
                    _ => 1,
                };
                comp.insert("style".into(), json!(style));
                comp.insert("custom_id".into(), json!(button_id));
            }
            if let Some(emoji) = js::text(&btn, "emoji") {
                comp.insert("emoji".into(), parse_emoji(emoji));
            }
            row_components.push(Value::Object(comp));

            if persistent {
                let mut item = json!({
                    "id": button_id,
                    "messageId": "",
                    "channelId": orig_channel_id,
                    "label": label,
                    "style": btn["style"].as_str().unwrap_or("Primary"),
                    "action": build_button_action(&btn),
                    "createdAt": js::iso_now(),
                });
                if let Some(e) = js::text(&btn, "emoji") {
                    item["emoji"] = json!(e);
                }
                app.store.upsert(PERSISTENT_BUTTONS, item).await?;
                if app.store.find(PERSISTENT_BUTTONS, &button_id).await?.is_none() {
                    return Err(format!(
                        "⛔ CRITIQUE: Le bouton '{label}' a été créé mais la persistance a échoué lors de la vérification. Le fichier JSON est peut-être verrouillé."
                    )
                    .into());
                }
                persistent_button_ids.push(button_id);
            } else {
                let mut data_obj = btn.get("customData").and_then(Value::as_object).cloned().unwrap_or_default();
                if let Some(v) = js::text(&btn, "value") {
                    data_obj.insert("value".into(), json!(v));
                }
                if let Some(e) = js::text(&btn, "emoji") {
                    data_obj.insert("emoji".into(), json!(e));
                }
                let item = json!({
                    "id": button_id,
                    "messageId": "",
                    "channelId": orig_channel_id,
                    "label": label,
                    "action": { "type": action, "data": Value::Object(data_obj) },
                    "createdAt": js::iso_now(),
                });
                app.store.upsert(CUSTOM_BUTTONS, item).await?;
                standard_button_ids.push(button_id);
            }
        }
        components.push(json!({ "type": 1, "components": row_components }));
    }

    let mut persistent_menu_ids: Vec<String> = Vec::new();
    if let Some(menus) = args.get("selectMenus").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        for (idx, menu) in menus.iter().enumerate() {
            let mtype = menu["type"].as_str().unwrap_or("string");
            let action = menu["action"].as_str().unwrap_or("message");
            let persistent = js::flag(menu, "persistent");
            let menu_id = if let Some(cid) = js::text(menu, "custom_id") {
                cid.to_string()
            } else if persistent {
                format!("pm_TEMP_{idx}_{}", now_millis())
            } else {
                format!("embedv2_menu_{embed_id}_{action}_{}_{}", now_millis(), random_base36(5))
            };

            let comp_type = match mtype {
                "user" => 5,
                "role" => 6,
                "mentionable" => 7,
                "channel" => 8,
                _ => 3,
            };
            let default_ph = if mtype == "string" { "Sélectionnez une option" } else { "Sélectionnez" };
            let mut comp = json!({
                "type": comp_type,
                "custom_id": menu_id,
                "placeholder": js::text(menu, "placeholder").unwrap_or(default_ph),
                "min_values": js::uint(menu, "minValues").unwrap_or(1),
                "max_values": js::uint(menu, "maxValues").unwrap_or(1),
            });
            if comp_type == 3
                && let Some(opts) = menu.get("options").and_then(Value::as_array).filter(|a| !a.is_empty())
            {
                let built: Vec<Value> = opts
                    .iter()
                    .map(|o| {
                        let mut opt = json!({
                            "label": o["label"].as_str().unwrap_or(""),
                            "value": o["value"].as_str().unwrap_or(""),
                        });
                        if let Some(d) = js::text(o, "description") {
                            opt["description"] = json!(d);
                        }
                        if let Some(e) = js::text(o, "emoji") {
                            opt["emoji"] = parse_emoji(e);
                        }
                        opt
                    })
                    .collect();
                comp["options"] = Value::Array(built);
            }
            components.push(json!({ "type": 1, "components": [comp] }));

            if persistent {
                let mut item = json!({
                    "id": menu_id,
                    "messageId": "",
                    "channelId": orig_channel_id,
                    "type": mtype,
                    "minValues": js::uint(menu, "minValues").unwrap_or(1),
                    "maxValues": js::uint(menu, "maxValues").unwrap_or(1),
                    "action": build_menu_action(menu),
                    "createdAt": js::iso_now(),
                });
                if let Some(p) = js::text(menu, "placeholder") {
                    item["placeholder"] = json!(p);
                }
                if let Some(o) = menu.get("options").filter(|v| v.is_array()) {
                    item["options"] = o.clone();
                }
                app.store.upsert(PERSISTENT_MENUS, item).await?;
                persistent_menu_ids.push(menu_id);
            }
        }
    }

    if let Some(links) = args.get("adaptiveLinks").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        let link_btns: Vec<Value> = links
            .iter()
            .take(5)
            .map(|l| {
                let raw_url = l["url"].as_str().unwrap_or("");
                let url = if js::flag(l, "userSpecific") {
                    format!("{raw_url}?user=USER_ID")
                } else {
                    raw_url.to_string()
                };
                json!({
                    "type": 2,
                    "style": 5,
                    "label": l["label"].as_str().unwrap_or(""),
                    "url": url,
                })
            })
            .collect();
        if !link_btns.is_empty() {
            components.push(json!({ "type": 1, "components": link_btns }));
        }
    }

    // Payload d'envoi
    let mut payload = Map::new();
    if let Some(c) = js::text(args, "content") {
        payload.insert("content".into(), json!(c));
    }
    payload.insert("embeds".into(), json!([embed_val]));
    if !components.is_empty() {
        payload.insert("components".into(), Value::Array(components));
    }
    let payload_val = Value::Object(payload);

    // Envoi avec retry
    let mut last_err: Option<Error> = None;
    let mut sent_message = Value::Null;
    for attempt in 1..=MAX_SEND_RETRIES {
        match app.send_message(&final_channel_id, &payload_val, &attachments).await {
            Ok(msg) => {
                sent_message = msg;
                last_err = None;
                break;
            }
            Err(e) => {
                tracing::warn!("[EMBEDS] Tentative {attempt}/{MAX_SEND_RETRIES} échouée: {}", e.message);
                last_err = Some(e);
                if attempt < MAX_SEND_RETRIES {
                    sleep(Duration::from_millis(SEND_RETRY_DELAY_MS * u64::from(attempt))).await;
                }
            }
        }
    }
    if let Some(err) = last_err {
        return Err(err);
    }

    let message_id = sent_message["id"].as_str().unwrap_or("").to_string();

    // Mise à jour des messageId dans la persistance
    if !standard_button_ids.is_empty() {
        let mid = message_id.clone();
        let _ = app
            .store
            .update(CUSTOM_BUTTONS, json!([]), move |data| {
                if let Some(list) = data.as_array_mut() {
                    for item in list.iter_mut() {
                        if item["id"].as_str().is_some_and(|id| standard_button_ids.iter().any(|x| x == id)) {
                            item["messageId"] = json!(mid);
                        }
                    }
                }
            })
            .await;
    }
    if !persistent_button_ids.is_empty() {
        let mid = message_id.clone();
        let _ = app
            .store
            .update(PERSISTENT_BUTTONS, json!([]), move |data| {
                if let Some(list) = data.as_array_mut() {
                    for item in list.iter_mut() {
                        if item["id"].as_str().is_some_and(|id| persistent_button_ids.iter().any(|x| x == id)) {
                            item["messageId"] = json!(mid);
                        }
                    }
                }
            })
            .await;
    }
    if !persistent_menu_ids.is_empty() {
        let mid = message_id.clone();
        let cid = orig_channel_id.to_string();
        let _ = app
            .store
            .update(PERSISTENT_MENUS, json!([]), move |data| {
                if let Some(list) = data.as_array_mut() {
                    for item in list.iter_mut() {
                        let id_str = item["id"].as_str().unwrap_or("").to_string();
                        if id_str.contains("TEMP_") && item["channelId"].as_str() == Some(cid.as_str()) {
                            item["id"] = json!(id_str.replace("TEMP_", &format!("{mid}_")));
                            item["messageId"] = json!(mid);
                        } else if persistent_menu_ids.iter().any(|x| x == &id_str) {
                            item["messageId"] = json!(mid);
                        }
                    }
                }
            })
            .await;
    }

    // Enregistrement auto-update
    let auto_update_enabled = args["autoUpdate"]["enabled"].as_bool() == Some(true);
    if auto_update_enabled {
        let interval_secs = js::uint(&args["autoUpdate"], "interval").unwrap_or(60).max(5);
        AUTO_UPDATE_EMBEDS.lock().await.insert(
            embed_id.clone(),
            AutoUpdateEntry {
                message_id: message_id.clone(),
                channel_id: final_channel_id,
                embed_data: args.clone(),
                interval_secs,
                last_update: Instant::now(),
                update_count: 0,
            },
        );
    }

    let mut final_msg = format!("✅ Embed créé | ID: {message_id} | EmbedId: {embed_id}");
    if auto_update_enabled {
        final_msg.push_str(" | Auto-update: ON");
    }
    if let Some(tpl) = js::text(args, "saveAsTemplate") {
        final_msg.push_str(&format!(" | Template: {tpl}"));
    }
    if !warnings.is_empty() {
        final_msg.push_str(&format!("\n\n⚠️ AVERTISSEMENTS:\n{}", warnings.join("\n\n")));
    }
    if !truncation.report.is_empty() {
        final_msg.push_str(&format!("\n\n{}", truncation.report));
    }

    Ok(final_msg)
}

// ============================================================================
// BOUCLE DE MISE À JOUR AUTOMATIQUE
// ============================================================================

pub async fn auto_update_loop(app: Arc<App>) {
    let mut ticker = tokio::time::interval(Duration::from_secs(5));
    ticker.tick().await; // Ignore le premier tick immédiat
    loop {
        ticker.tick().await;
        let due: Vec<(String, AutoUpdateEntry)> = {
            let map = AUTO_UPDATE_EMBEDS.lock().await;
            let now = Instant::now();
            map.iter()
                .filter(|(_, e)| now.duration_since(e.last_update) >= Duration::from_secs(e.interval_secs))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };

        for (embed_id, entry) in due {
            if let Err(e) = update_auto_embed(&app, &embed_id, &entry).await {
                tracing::error!("❌ [Auto-Update] Erreur pour {embed_id}: {e}");
            }
        }
    }
}

async fn update_auto_embed(app: &Arc<App>, embed_id: &str, entry: &AutoUpdateEntry) -> Result<()> {
    app.ensure_connected()?;
    tracing::info!("🔄 [Auto-Update] Mise à jour embed {embed_id} ({})", entry.update_count + 1);

    let channel = match app.channel(&entry.channel_id).await {
        Ok(c) if is_sendable(&c) => c,
        _ => {
            tracing::error!("❌ [Auto-Update] Canal {} invalide", entry.channel_id);
            AUTO_UPDATE_EMBEDS.lock().await.remove(embed_id);
            return Ok(());
        }
    };
    let _ = channel;

    let message = match app.message(&entry.channel_id, &entry.message_id).await {
        Ok(m) => m,
        Err(e) if e.is_not_found() => {
            tracing::error!("❌ [Auto-Update] Message {} introuvable", entry.message_id);
            AUTO_UPDATE_EMBEDS.lock().await.remove(embed_id);
            return Ok(());
        }
        Err(e) => return Err(e),
    };

    let data = &entry.embed_data;
    let vars = data.get("variables").and_then(Value::as_object);
    let auto_table = data.get("autoTable").and_then(Value::as_bool).unwrap_or(true);
    let mut embed = Map::new();

    if let Some(t) = js::text(data, "title") {
        embed.insert("title".into(), json!(replace_variables_auto(t, vars)));
    }
    if let Some(d) = js::text(data, "description") {
        embed.insert("description".into(), json!(replace_variables_auto(d, vars)));
    }
    if let Some(c) = data.get("color").and_then(|v| parse_color(v, 0x000000)) {
        embed.insert("color".into(), json!(c));
    }
    if let Some(u) = js::text(data, "url") {
        embed.insert("url".into(), json!(u));
    }
    if let Some(th) = js::text(data, "thumbnail") {
        embed.insert("thumbnail".into(), json!({ "url": th }));
    }
    if let Some(img) = js::text(data, "image") {
        embed.insert("image".into(), json!({ "url": img }));
    }
    if let Some(an) = js::text(data, "authorName") {
        let mut author = Map::new();
        author.insert("name".into(), json!(an));
        if let Some(u) = js::text(data, "authorUrl") {
            author.insert("url".into(), json!(u));
        }
        if let Some(i) = js::text(data, "authorIcon") {
            author.insert("icon_url".into(), json!(i));
        }
        embed.insert("author".into(), Value::Object(author));
    }
    if let Some(ft) = js::text(data, "footerText") {
        let mut footer = Map::new();
        footer.insert("text".into(), json!(replace_variables_auto(ft, vars)));
        if let Some(fi) = js::text(data, "footerIcon") {
            footer.insert("icon_url".into(), json!(fi));
        }
        embed.insert("footer".into(), Value::Object(footer));
    }
    if let Some(fields) = data.get("fields").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        let built: Vec<Value> = fields
            .iter()
            .map(|f| {
                let name = replace_variables_auto(f["name"].as_str().unwrap_or(""), vars);
                let raw_val = f["value"].as_str().unwrap_or("");
                let value = if auto_table && raw_val.contains('|') {
                    parse_table_formatted(raw_val)
                } else {
                    replace_variables_auto(raw_val, vars)
                };
                json!({ "name": name, "value": value, "inline": f["inline"].as_bool().unwrap_or(false) })
            })
            .collect();
        embed.insert("fields".into(), Value::Array(built));
    }
    embed.insert("timestamp".into(), json!(js::iso_now()));

    let mut payload = json!({
        "content": js::text(data, "content").unwrap_or(""),
        "embeds": [Value::Object(embed)],
    });
    if let Some(comps) = message.get("components").filter(|v| v.is_array()) {
        payload["components"] = comps.clone();
    }

    app.edit_message(&entry.channel_id, &entry.message_id, &payload, &[]).await?;

    if let Some(slot) = AUTO_UPDATE_EMBEDS.lock().await.get_mut(embed_id) {
        slot.last_update = Instant::now();
        slot.update_count += 1;
        tracing::info!("✅ [Auto-Update] Embed {embed_id} mis à jour ({} fois)", slot.update_count);
    }
    Ok(())
}

// ============================================================================
// TESTS UNITAIRES
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn couleurs_hex_et_noms() {
        assert_eq!(parse_color(&json!("#ff00aa"), 0), Some(0xff00aa));
        assert_eq!(parse_color(&json!("blurple"), 0), Some(0x5865f2));
        assert_eq!(parse_color(&json!("RED"), 0), Some(0xe74c3c));
        assert_eq!(parse_color(&json!(0x123456), 0), Some(0x123456));
        assert_eq!(parse_color(&json!("inconnue"), 0x5865f2), Some(0x5865f2));
        assert_eq!(parse_color(&json!(""), 0x5865f2), None);
    }

    #[test]
    fn troncature_utf16_et_rapport() {
        // Chaque emoji 🎨 compte 2 unités UTF-16
        let emojis = "🎨".repeat(130); // 260 unités UTF-16 > 256
        let res = validate_and_truncate_embed(Some(&emojis), Some("ok"), None, None, None);
        assert!(res.truncated);
        let t = res.title.unwrap();
        assert!(js::len(&t) <= TITLE_MAX);
        assert!(t.ends_with("..."));
        assert!(res.report.contains("Champs affectés: title"));
    }

    #[test]
    fn variables_et_spoilers() {
        let mut vars = Map::new();
        vars.insert("user".into(), json!("Alice"));
        let out = replace_variables("Salut {user}\\nSecret: {spoiler:42} ({year})", Some(&vars));
        assert!(out.starts_with("Salut Alice\nSecret: || 42 || (20"));
    }

    #[test]
    fn validation_mentions_discord() {
        assert!(validate_discord_mentions("Bonjour <@123456> et <@!789> et <@&999>").is_ok());
        let err = validate_discord_mentions("Mauvais <@alice> et <@&admin>").unwrap_err();
        assert!(err.contains("**Utilisateurs:** <@alice>"));
        assert!(err.contains("**Rôles:** <@&admin>"));
    }

    #[test]
    fn tableau_markdown_utf16() {
        let md = "| Nom | Score |\n| Alice | 100 |\n| 🎨 | 5 |";
        let formatted = parse_table_formatted(md);
        assert!(formatted.starts_with("```\n"));
        assert!(formatted.contains(" │ "));
        assert!(formatted.contains("─┼─"));
        assert!(formatted.ends_with("```"));
    }

    #[test]
    fn sparkline_et_progression() {
        assert_eq!(generate_ascii_chart("sparkline", &[0.0, 5.0, 10.0], &[]), "```\n▁▅█\n```");
        assert_eq!(generate_ascii_chart("sparkline", &[5.0, 5.0, 5.0], &[]), "```\n▁▁▁\n```");
        let bar = generate_ascii_chart("bar", &[50.0, 100.0], &["A".into(), "B".into()]);
        assert!(bar.contains("A │ ██████░░░░░░ 50") && bar.contains("B │ ████████████ 100"), "{bar}");
        let line = generate_ascii_chart("line", &[10.0, 50.0, 90.0], &[]);
        assert!(line.contains("min: 10 | max: 90 | Δ +80"), "{line}");
        let pie = generate_ascii_chart("pie", &[25.0, 75.0], &["X".into(), "Y".into()]);
        assert!(pie.contains("• X: 25.0% (25)") && pie.contains("• Y: 75.0% (75)"), "{pie}");
        assert_eq!(generate_ascii_chart("unknown", &[1.0, 2.0], &[]), "Graphique non supporté");
        assert_eq!(create_progress_bar(50.0, 100.0, 10), "█████░░░░░");
        assert_eq!(create_progress_bar(10.0, 0.0, 5), "░░░░░");
    }

    #[test]
    fn metrics_checklist_et_status() {
        assert_eq!(parse_color(&json!("#f0a"), 0), Some(0xff00aa));
        assert_eq!(parse_color(&json!("0x10b981"), 0), Some(0x10b981));
        assert_eq!(parse_color(&json!("emerald"), 0), Some(0x10b981));
        assert_eq!(status_preset("live"), Some(("🟢 LIVE", 0x22c55e)));

        let kpis = build_metric_fields(&[
            json!({"label": "BTC", "value": "$95,420", "delta": "+4.2%", "trend": "up"}),
            json!({"label": "ETH", "value": "$3,410", "delta": "-0.8%", "trend": "down"}),
        ]);
        assert_eq!(kpis.len(), 2);
        assert!(kpis[0]["value"].as_str().unwrap().contains("🟢 ▲ `+4.2%`"));
        assert!(kpis[1]["value"].as_str().unwrap().contains("🔴 ▼ `-0.8%`"));

        let cl = build_checklist_field(
            &[json!({"label": "Build", "done": true}), json!({"label": "Deploy", "done": false})],
            Some("🚀 Déploiement"),
        )
        .unwrap();
        assert_eq!(cl["name"], "🚀 Déploiement");
        assert!(cl["value"].as_str().unwrap().contains("**50%** (1/2)"));
    }

    #[test]
    fn garde_fous_securite() {
        let mut bad_fixup = Map::new();
        bad_fixup.insert("description".into(), json!("Voir https://fixupx.com/test/status/1"));
        assert!(validate_content_safety(&bad_fixup).is_err());

        let mut bad_img = Map::new();
        bad_img.insert("description".into(), json!("![pic](https://example.com/a.png)"));
        assert!(validate_content_safety(&bad_img).is_err());

        let mut ok = Map::new();
        ok.insert("description".into(), json!("Texte normal avec [lien](https://example.com)"));
        assert!(validate_content_safety(&ok).is_ok());
    }

    #[test]
    fn theme_preserve_description_utilisateur() {
        let args = json!({
            "title": "Test",
            "description": "Message utilisateur important",
            "theme": "status_update",
            "themeOptions": { "status": "online" }
        });
        let themed = apply_theme("status_update", &args);
        let desc = themed["description"].as_str().unwrap();
        assert!(desc.contains("System Status"));
        assert!(desc.contains("**[USER_NOTE]** Message utilisateur important"));
        assert_eq!(themed["color"], json!(0x2ecc71));
    }

    #[test]
    fn rendu_svg_minimal_en_png() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><circle cx="12" cy="12" r="10" fill="red"/></svg>"#;
        let png = render_svg_to_png(svg, 32).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }
}
