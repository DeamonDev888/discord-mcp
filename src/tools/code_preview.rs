//! Outil MCP `code_preview` : affichage de code avec coloration syntaxique et découpage auto.

use crate::{App, Result, app::is_sendable, js};
use serde_json::{Value, json};
use std::sync::Arc;

const MAX_TOTAL_LENGTH: usize = 1950;
const SEPARATOR: &str = "\n\n---\n\n";

const SUPPORTED_LANGUAGES: &[(&str, &str)] = &[
    ("javascript", "js"),
    ("js", "js"),
    ("typescript", "ts"),
    ("ts", "ts"),
    ("python", "py"),
    ("py", "py"),
    ("diff", "diff"),
    ("markdown", "md"),
    ("md", "md"),
    ("json", "json"),
    ("yaml", "yaml"),
    ("bash", "bash"),
    ("shell", "bash"),
    ("sh", "bash"),
    ("css", "css"),
    ("html", "html"),
    ("xml", "xml"),
    ("sql", "sql"),
    ("java", "java"),
    ("c", "c"),
    ("cpp", "cpp"),
    ("csharp", "cs"),
    ("cs", "cs"),
    ("php", "php"),
    ("ruby", "rb"),
    ("go", "go"),
    ("rust", "rs"),
    ("kotlin", "kt"),
    ("swift", "swift"),
    ("r", "r"),
    ("scala", "scala"),
    ("perl", "pl"),
    ("lua", "lua"),
    ("vim", "vim"),
    ("dockerfile", "dockerfile"),
    ("makefile", "makefile"),
    ("ini", "ini"),
    ("toml", "toml"),
    ("properties", "properties"),
];

pub fn validate_language(language: &str) -> bool {
    let normalized = language.to_lowercase();
    SUPPORTED_LANGUAGES
        .iter()
        .any(|(k, v)| *k == normalized || *v == normalized)
}

fn language_tag(language: &str) -> String {
    let normalized = language.to_lowercase();
    SUPPORTED_LANGUAGES
        .iter()
        .find(|(k, _)| *k == normalized)
        .map(|(_, v)| (*v).to_string())
        .unwrap_or(normalized)
}

/// Crée un ou plusieurs messages Discord respectant la limite de longueur (UTF-16).
pub fn create_code_preview_messages(code: &str, language: &str) -> Vec<String> {
    let lang_tag = language_tag(language);
    let line_count = code.split('\n').count();
    let display_lang = language.to_uppercase();

    let base_header = format!("📝 **Code Preview** [v2.1-HEX]\nLangage: {display_lang}\nLignes: {line_count}\n\n");
    let code_block_start = format!("```{lang_tag}\n");
    let code_block_end = "\n```";

    let total_with_header =
        js::len(&base_header) + js::len(&code_block_start) + js::len(code) + js::len(code_block_end);

    if total_with_header <= MAX_TOTAL_LENGTH {
        return vec![format!("{base_header}{code_block_start}{code}{code_block_end}")];
    }

    let mut messages = Vec::new();
    let lines: Vec<&str> = code.split('\n').collect();
    let total_lines = lines.len();
    let mut current_line_index = 0;
    let mut part_number = 1usize;

    while current_line_index < total_lines {
        let part_header = if part_number == 1 {
            format!("📝 **Code Preview**\nLangage: {display_lang}\nLignes: {line_count}\n\n")
        } else {
            format!("📝 **Code Preview** (Suite {part_number})\nLangage: {display_lang}\nLignes: {line_count}\n\n")
        };

        let available_length = MAX_TOTAL_LENGTH
            .saturating_sub(js::len(&part_header) + js::len(&code_block_start) + js::len(code_block_end));

        let mut chunk_lines = Vec::new();
        let mut chunk_length = 0usize;

        while current_line_index < total_lines {
            let line = lines[current_line_index];
            let line_length = if chunk_lines.is_empty() { js::len(line) } else { js::len(line) + 1 };

            if chunk_length + line_length > available_length {
                break;
            }
            chunk_lines.push(line);
            chunk_length += line_length;
            current_line_index += 1;
        }

        // Si la première ligne dépasse la limite, on la force pour éviter une boucle infinie.
        if chunk_lines.is_empty() && current_line_index < total_lines {
            chunk_lines.push(lines[current_line_index]);
            current_line_index += 1;
            tracing::warn!("[CODE_PREVIEW] Une ligne dépasse la limite, elle sera coupée");
        }

        let code_chunk = chunk_lines.join("\n");
        let mut part_message = format!("{part_header}{code_block_start}{code_chunk}{code_block_end}");

        if current_line_index < total_lines {
            part_message.push_str(SEPARATOR);
            part_message.push_str("*[Suite dans le message suivant...]*");
        }

        messages.push(part_message);
        part_number += 1;
    }

    tracing::info!(
        "[CODE_PREVIEW] Division: {} message(s) créé(s) pour {} caractères",
        messages.len(),
        js::len(code)
    );
    messages
}

pub async fn run(app: &Arc<App>, args: &Value) -> Result<String> {
    let channel_id = args["channelId"].as_str().unwrap_or_default();
    let code = args["code"].as_str().unwrap_or_default();
    let language = args["language"].as_str().unwrap_or_default();

    match execute(app, channel_id, code, language).await {
        Ok(msg) => Ok(msg),
        Err(e) => {
            tracing::error!("❌ [code_preview] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

async fn execute(app: &Arc<App>, channel_id: &str, code: &str, language: &str) -> Result<String> {
    app.ensure_connected()?;
    let channel = app.channel(channel_id).await?;
    if !is_sendable(&channel) {
        return Err("Canal invalide ou inaccessible".into());
    }

    if !validate_language(language) {
        return Ok(format!("❌ Langage non supporté: {language}"));
    }

    let messages = create_code_preview_messages(code, language);
    let mut sent_ids = Vec::with_capacity(messages.len());
    for content in &messages {
        let sent = app.send_message(channel_id, &json!({ "content": content }), &[]).await?;
        sent_ids.push(sent["id"].as_str().unwrap_or_default().to_string());
    }

    Ok(format!("✅ Code affiché | {} message(s) | IDs: {}", messages.len(), sent_ids.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_langages() {
        assert!(validate_language("rust"));
        assert!(validate_language("RS"));
        assert!(validate_language("TypeScript"));
        assert!(validate_language("rb"));
        assert!(!validate_language("brainfuck"));
    }

    #[test]
    fn message_unique_exact() {
        let msgs = create_code_preview_messages("fn main() {\n    println!(\"ok\");\n}", "rust");
        assert_eq!(msgs.len(), 1);
        assert_eq!(
            msgs[0],
            "📝 **Code Preview** [v2.1-HEX]\nLangage: RUST\nLignes: 3\n\n```rs\nfn main() {\n    println!(\"ok\");\n}\n```"
        );
    }

    #[test]
    fn decoupage_multi_messages_utf16() {
        // Chaque ligne fait 100 unités UTF-16 (50 emojis 🎨 de 2 unités chacun).
        let line = "🎨".repeat(50);
        let code = vec![line.as_str(); 30].join("\n");
        let msgs = create_code_preview_messages(&code, "js");
        assert!(msgs.len() >= 2);
        assert!(msgs[0].starts_with("📝 **Code Preview**\nLangage: JS\nLignes: 30\n\n```js\n"));
        assert!(msgs[0].ends_with("\n\n---\n\n*[Suite dans le message suivant...]*"));
        assert!(msgs[1].starts_with("📝 **Code Preview** (Suite 2)\nLangage: JS\nLignes: 30\n\n```js\n"));
        assert!(!msgs.last().unwrap().ends_with("*[Suite dans le message suivant...]*"));
    }
}
