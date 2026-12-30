//! Outils MCP `uploader_fichier` et `telecharger_fichier`.

use crate::{App, Result, app::is_sendable, discord::FilePart, js};
use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{fs, io::AsyncWriteExt};

const LIMIT_IMAGE: u64 = 25 * 1024 * 1024;
const LIMIT_VIDEO: u64 = 100 * 1024 * 1024;
const LIMIT_AUDIO: u64 = 100 * 1024 * 1024;
const LIMIT_DOCUMENT: u64 = 25 * 1024 * 1024;

pub fn get_mime_type_from_extension(extension: &str) -> &'static str {
    match extension.to_lowercase().as_str() {
        ".jpg" | ".jpeg" => "image/jpeg",
        ".png" => "image/png",
        ".gif" => "image/gif",
        ".webp" => "image/webp",
        ".svg" => "image/svg+xml",
        ".mp4" => "video/mp4",
        ".webm" => "video/webm",
        ".mov" => "video/quicktime",
        ".mp3" => "audio/mpeg",
        ".wav" => "audio/wav",
        ".ogg" => "audio/ogg",
        ".pdf" => "application/pdf",
        ".txt" => "text/plain",
        ".json" => "application/json",
        ".doc" => "application/msword",
        ".docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ".xls" => "application/vnd.ms-excel",
        ".xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ".ppt" => "application/vnd.ms-powerpoint",
        ".pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

pub fn get_file_type(mime_type: &str) -> &'static str {
    match mime_type {
        "image/jpeg" | "image/png" | "image/gif" | "image/webp" | "image/svg+xml" => "image",
        "video/mp4" | "video/webm" | "video/quicktime" | "video/x-msvideo" => "video",
        "audio/mpeg" | "audio/wav" | "audio/ogg" | "audio/mp4" => "audio",
        _ => "document",
    }
}

pub fn file_size_limit(file_type: &str) -> u64 {
    match file_type {
        "image" => LIMIT_IMAGE,
        "video" => LIMIT_VIDEO,
        "audio" => LIMIT_AUDIO,
        _ => LIMIT_DOCUMENT,
    }
}

fn extension_with_dot(file_path: &str) -> String {
    Path::new(file_path)
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default()
}

fn validate_file_size(file_path: &str, size: u64) -> std::result::Result<(), String> {
    let ext = extension_with_dot(file_path);
    let mime = get_mime_type_from_extension(&ext);
    let file_type = get_file_type(mime);
    let limit = file_size_limit(file_type);
    if size > limit {
        return Err(format!(
            "Fichier trop volumineux. Limite: {:.1}MB pour ce type de fichier",
            limit as f64 / 1024.0 / 1024.0
        ));
    }
    Ok(())
}

fn resolve_upload_name(file_path: &str, custom_name: Option<&str>, spoiler: bool) -> String {
    let original = custom_name
        .filter(|s| !s.is_empty())
        .or_else(|| file_path.rsplit(['/', '\\']).next().filter(|s| !s.is_empty()))
        .unwrap_or("fichier");
    if spoiler { format!("SPOILER_{original}") } else { original.to_string() }
}

pub async fn upload(app: &Arc<App>, args: &Value) -> Result<String> {
    match upload_inner(app, args).await {
        Ok(msg) => Ok(msg),
        Err(e) => {
            tracing::error!("❌ [file_upload] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

async fn upload_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    let channel_id = args["channelId"].as_str().unwrap_or_default();
    let file_path = args["filePath"].as_str().unwrap_or_default();
    let file_name = js::text(args, "fileName");
    let message = js::text(args, "message");
    let spoiler = js::flag(args, "spoiler");
    let description = js::text(args, "description");

    app.ensure_connected()?;
    let channel = app.channel(channel_id).await?;
    if !is_sendable(&channel) {
        return Err("Canal invalide ou inaccessible".into());
    }

    let meta = match fs::metadata(file_path).await {
        Ok(m) => m,
        Err(e) => return Ok(format!("❌ Impossible de lire le fichier: {e}")),
    };
    if let Err(err) = validate_file_size(file_path, meta.len()) {
        return Ok(format!("❌ {err}"));
    }

    let bytes = match fs::read(file_path).await {
        Ok(b) => b,
        Err(e) => return Ok(format!("❌ Erreur lors de la création de l'attachment: {e}")),
    };

    let final_name = resolve_upload_name(file_path, file_name, spoiler);
    let mut payload = Map::new();
    if let Some(content) = message {
        payload.insert("content".to_string(), json!(content));
    }
    if let Some(desc) = description {
        payload.insert(
            "attachments".to_string(),
            json!([{ "id": 0, "filename": final_name, "description": desc }]),
        );
    }

    let part = FilePart { name: final_name, bytes };
    let sent = app.send_message(channel_id, &Value::Object(payload), &[part]).await?;
    let attachment_url = sent["attachments"][0]["url"].as_str().unwrap_or("");
    let message_id = sent["id"].as_str().unwrap_or("");

    Ok(format!("✅ Fichier uploadé | URL: {attachment_url} | ID: {message_id}"))
}

pub async fn download(app: &Arc<App>, args: &Value) -> Result<String> {
    match download_inner(app, args).await {
        Ok(msg) => Ok(msg),
        Err(e) => {
            tracing::error!("❌ [download] {e}");
            Ok(format!("❌ Erreur lors du téléchargement: {e}"))
        }
    }
}

async fn download_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    let channel_id = args["channelId"].as_str().unwrap_or_default();
    let message_id = args["messageId"].as_str().unwrap_or_default();
    let raw_index = args
        .get("attachmentIndex")
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        .unwrap_or(0);

    tracing::info!("📥 [download] Début du téléchargement depuis message {message_id}");
    app.ensure_connected()?;
    let channel = app.channel(channel_id).await?;
    if !is_sendable(&channel) {
        return Err("Canal invalide ou inaccessible (doit être un canal textuel)".into());
    }

    let message = app.message(channel_id, message_id).await?;
    let attachments = message["attachments"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if attachments.is_empty() {
        return Ok("❌ Ce message ne contient aucune pièce jointe.".to_string());
    }

    if raw_index < 0 || (raw_index as usize) >= attachments.len() {
        return Ok(format!(
            "❌ Index d'attachment invalide. Le message contient {} fichiers (index 0 à {}).",
            attachments.len(),
            attachments.len() - 1
        ));
    }

    let attachment = &attachments[raw_index as usize];
    let url = attachment["url"].as_str().ok_or("URL de pièce jointe manquante")?;
    let original_name = attachment["filename"].as_str().unwrap_or("fichier");
    let size = attachment["size"].as_u64().unwrap_or(0);

    let final_file_name = js::text(args, "fileName").unwrap_or(original_name);
    let output_dir = match js::text(args, "outputDir") {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_dir()?.join("downloads"),
    };

    fs::create_dir_all(&output_dir).await?;
    let final_path = output_dir.join(final_file_name);

    let response = app.rest.fetch(url).await?;
    if !response.status().is_success() {
        let reason = response.status().canonical_reason().unwrap_or("");
        return Err(format!("Échec du téléchargement: {reason}").into());
    }

    let mut file = fs::File::create(&final_path).await?;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let data = chunk?;
        file.write_all(&data).await?;
    }
    file.flush().await?;

    Ok(format!(
        "✅ Fichier téléchargé avec succès !\n📁 Chemin: `{}`\n📏 Taille: {:.2} MB\n🔗 Source: {url}",
        final_path.display(),
        size as f64 / 1024.0 / 1024.0
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_et_types() {
        assert_eq!(get_mime_type_from_extension(".PNG"), "image/png");
        assert_eq!(get_mime_type_from_extension(".mp4"), "video/mp4");
        assert_eq!(get_mime_type_from_extension(".unknown"), "application/octet-stream");

        assert_eq!(get_file_type("image/png"), "image");
        assert_eq!(get_file_type("video/mp4"), "video");
        assert_eq!(get_file_type("audio/mpeg"), "audio");
        assert_eq!(get_file_type("application/octet-stream"), "document");
    }

    #[test]
    fn validation_taille_par_type() {
        assert!(validate_file_size("photo.png", 25 * 1024 * 1024).is_ok());
        let err = validate_file_size("photo.png", 25 * 1024 * 1024 + 1).unwrap_err();
        assert_eq!(err, "Fichier trop volumineux. Limite: 25.0MB pour ce type de fichier");

        assert!(validate_file_size("clip.mp4", 90 * 1024 * 1024).is_ok());
        let err_vid = validate_file_size("clip.mp4", 101 * 1024 * 1024).unwrap_err();
        assert_eq!(err_vid, "Fichier trop volumineux. Limite: 100.0MB pour ce type de fichier");
    }

    #[test]
    fn nom_upload_et_spoiler() {
        assert_eq!(resolve_upload_name("C:\\tmp\\report.pdf", None, false), "report.pdf");
        assert_eq!(resolve_upload_name("/tmp/a.png", Some("custom.png"), true), "SPOILER_custom.png");
        assert_eq!(resolve_upload_name("/tmp/", None, true), "SPOILER_fichier");
    }
}
