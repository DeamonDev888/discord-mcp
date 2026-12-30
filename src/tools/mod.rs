//! Aiguillage des 25 outils MCP `discord_*`.

pub mod admin;
pub mod code_preview;
pub mod components;
pub mod embed_edit;
pub mod embed_lite;
pub mod embeds;
pub mod files;
pub mod forums;
pub mod guild;
pub mod images;
pub mod members;
pub mod messages;
pub mod resolve;
pub mod webhooks;

use crate::{App, Result};
use serde_json::Value;
use std::sync::Arc;

/// Exécute un outil. Les arguments sont déjà validés et complétés par leurs défauts.
pub async fn call(app: &Arc<App>, name: &str, args: Value) -> Result<String> {
    match name {
        // Serveur & administration
        "discord_servers" => guild::server(app, &args).await,
        "discord_audit_log" => admin::audit_log(app, &args).await,
        "discord_events" => admin::events(app, &args).await,
        // Canaux & catégories
        "discord_channels" => guild::channels(app, &args).await,
        "discord_channel_permissions" => guild::channel_permissions(app, &args).await,
        "discord_categories" => guild::categories(app, &args).await,
        // Messages & réactions
        "discord_send_message" => messages::send(app, &args).await,
        "discord_read_messages" => messages::read(app, &args).await,
        "discord_manage_message" => messages::manage(app, &args).await,
        "discord_reactions" => messages::reactions(app, &args).await,
        "discord_code_preview" => code_preview::run(app, &args).await,
        // Embeds & médias
        "discord_embed_create" => embeds::creer_embed(app, &args).await,
        "discord_embed_manage" => embed_edit::manage(app, &args).await,
        "discord_list_images" => images::list_images(&args),
        // Forums & threads
        "discord_forums" => forums::forums(app, &args).await,
        "discord_threads" => forums::threads(app, &args).await,
        // Webhooks
        "discord_webhooks" => webhooks::run(app, &args).await,
        // Fichiers
        "discord_upload_file" => files::upload(app, &args).await,
        "discord_download_file" => files::download(app, &args).await,
        // Membres, modération & rôles
        "discord_members" => members::members(app, &args).await,
        "discord_moderation" => members::moderation(app, &args).await,
        "discord_roles" => guild::roles(app, &args).await,
        // Composants interactifs
        "discord_polls" => Ok(components::poll(&args)),
        "discord_buttons" => Ok(components::button(&args)),
        "discord_menus" => Ok(components::menu(&args)),
        _ => Err(format!("Unknown tool: {name}").into()),
    }
}

/// Tâches de fond (mise à jour automatique des embeds).
pub async fn background(app: Arc<App>) {
    embeds::auto_update_loop(app).await;
}
