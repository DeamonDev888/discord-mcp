//! Outils serveur, canaux, catégories, permissions et rôles.

use crate::{App, Result, app::snowflake, discord::channel_type, js};
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};

static PERMISSIONS: LazyLock<Vec<(&'static str, u32)>> = LazyLock::new(|| {
    include_str!("../discord/permissions.in")
        .lines()
        .filter_map(|line| {
            let s = line.trim().trim_start_matches('(').trim_end_matches("),").trim_end_matches(')');
            let (name, bit) = s.split_once(',')?;
            Some((name.trim().trim_matches('"'), bit.trim().parse().ok()?))
        })
        .collect()
});

pub async fn channels(app: &Arc<App>, args: &Value) -> Result<String> {
    match channels_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [discord_channels] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

pub async fn channel_permissions(app: &Arc<App>, args: &Value) -> Result<String> {
    match channel_permissions_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [discord_channel_permissions] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

pub async fn categories(app: &Arc<App>, args: &Value) -> Result<String> {
    match categories_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [discord_categories] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

pub async fn roles(app: &Arc<App>, args: &Value) -> Result<String> {
    match roles_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [discord_roles] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

pub async fn server(app: &Arc<App>, args: &Value) -> Result<String> {
    match server_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [discord_servers] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

async fn resolve_guild_id(app: &App, args: &Value) -> Result<Option<String>> {
    if let Some(id) = js::text(args, "guildId") {
        return Ok(Some(id.to_string()));
    }
    app.first_guild_id().await
}

async fn channels_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let reason = js::text(args, "reason");

    match args["action"].as_str().unwrap_or_default() {
        "lister" => {
            let Some(guild_id) = resolve_guild_id(app, args).await? else {
                return Ok("❌ Aucun serveur".into());
            };
            let gid = snowflake(&guild_id)?;
            let filter_type = args["filterType"].as_str().unwrap_or("all");
            let data = app.rest.get(&format!("/guilds/{gid}/channels")).await?;
            let list = data.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_channels(list, filter_type))
        }
        "info" => {
            let Some(channel_id) = js::text(args, "channelId") else {
                return Ok("❌ channelId requis pour info channel".into());
            };
            let cid = snowflake(channel_id)?;
            match app.rest.get(&format!("/channels/{cid}")).await {
                Ok(ch) => Ok(format_channel_info(&ch)),
                Err(e) if e.is_not_found() => Ok(format!("❌ Canal {channel_id} introuvable")),
                Err(e) => Err(e),
            }
        }
        "creer" => {
            let Some(guild_id) = resolve_guild_id(app, args).await? else {
                return Ok("❌ Aucun serveur".into());
            };
            let gid = snowflake(&guild_id)?;
            let Some(name) = js::text(args, "name") else {
                return Ok("❌ name requis pour creer channel".into());
            };
            let ch_type = match args["type"].as_str().unwrap_or("text") {
                "voice" => channel_type::VOICE,
                "category" => channel_type::CATEGORY,
                "stage" => channel_type::STAGE,
                "forum" => channel_type::FORUM,
                "media" => channel_type::MEDIA,
                _ => channel_type::TEXT,
            };
            let mut body = Map::new();
            body.insert("name".into(), json!(name));
            body.insert("type".into(), json!(ch_type));
            if let Some(cat) = js::text(args, "parentId").or_else(|| js::text(args, "categoryId")) {
                body.insert("parent_id".into(), json!(snowflake(cat)?));
            }
            if let Some(topic) = js::text(args, "topic") {
                body.insert("topic".into(), json!(topic));
            }
            if let Some(nsfw) = args.get("nsfw").and_then(Value::as_bool) {
                body.insert("nsfw".into(), json!(nsfw));
            }
            if let Some(rate) = js::uint(args, "rateLimitPerUser") {
                body.insert("rate_limit_per_user".into(), json!(rate));
            }
            if let Some(pos) = args.get("position").and_then(Value::as_i64) {
                body.insert("position".into(), json!(pos));
            }
            let ch = app.rest.post(&format!("/guilds/{gid}/channels"), &Value::Object(body), reason).await?;
            let created_name = ch["name"].as_str().unwrap_or(name);
            let created_id = ch["id"].as_str().unwrap_or_default();
            Ok(format!("✅ Canal **{created_name}** créé (ID: {created_id})"))
        }
        "modifier" => {
            let Some(channel_id) = js::text(args, "channelId") else {
                return Ok("❌ channelId requis pour edit channel".into());
            };
            let cid = snowflake(channel_id)?;
            let body = build_channel_patch_body(args)?;
            match app.rest.patch(&format!("/channels/{cid}"), &body, reason).await {
                Ok(_) => Ok("✅ Canal modifié".into()),
                Err(e) if e.is_not_found() => Ok(format!("❌ Canal {channel_id} introuvable")),
                Err(e) => Err(e),
            }
        }
        "supprimer" => {
            let Some(channel_id) = js::text(args, "channelId") else {
                return Ok("❌ channelId requis pour delete channel".into());
            };
            let cid = snowflake(channel_id)?;
            match app.rest.delete(&format!("/channels/{cid}"), reason).await {
                Ok(_) => Ok("✅ Canal supprimé".into()),
                Err(e) if e.is_not_found() => Ok(format!("❌ Canal {channel_id} introuvable")),
                Err(e) => Err(e),
            }
        }
        "permissions" => apply_channel_permissions(app, args, reason).await,
        _ => Ok("❌ Action channel invalide".into()),
    }
}

async fn channel_permissions_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let reason = js::text(args, "reason");

    match args["action"].as_str().unwrap_or_default() {
        "lister" => {
            let Some(channel_id) = js::text(args, "channelId") else {
                return Ok("❌ channelId requis pour lister les permissions".into());
            };
            let cid = snowflake(channel_id)?;
            match app.rest.get(&format!("/channels/{cid}")).await {
                Ok(ch) => Ok(format_channel_permissions(&ch)),
                Err(e) if e.is_not_found() => Ok(format!("❌ Canal {channel_id} introuvable")),
                Err(e) => Err(e),
            }
        }
        "definir" => apply_channel_permissions(app, args, reason).await,
        "supprimer" => {
            let Some(channel_id) = js::text(args, "channelId") else {
                return Ok("❌ channelId requis pour supprimer une permission".into());
            };
            let Some(target_id) = js::text(args, "targetId").or_else(|| js::text(args, "id")) else {
                return Ok("❌ targetId requis pour supprimer une permission".into());
            };
            let cid = snowflake(channel_id)?;
            let tid = snowflake(target_id)?;
            match app.rest.delete(&format!("/channels/{cid}/permissions/{tid}"), reason).await {
                Ok(_) => Ok(format!("✅ Surcharge de permission supprimée pour `{target_id}`")),
                Err(e) if e.is_not_found() => Ok(format!("❌ Canal {channel_id} ou cible {target_id} introuvable")),
                Err(e) => Err(e),
            }
        }
        _ => Ok("❌ Action channel_permissions invalide".into()),
    }
}

async fn apply_channel_permissions(app: &App, args: &Value, reason: Option<&str>) -> Result<String> {
    let Some(channel_id) = js::text(args, "channelId") else {
        return Ok("❌ channelId + permissions requis".into());
    };
    let cid = snowflake(channel_id)?;

    let entries: Vec<Value> = if let Some(perms) = args["permissions"].as_array() {
        perms.clone()
    } else if let Some(target_id) = js::text(args, "targetId").or_else(|| js::text(args, "id")) {
        let target_type = js::text(args, "targetType").or_else(|| js::text(args, "type")).unwrap_or("role");
        vec![json!({
            "id": target_id,
            "type": target_type,
            "allow": args.get("allow").cloned().unwrap_or_else(|| json!([])),
            "deny": args.get("deny").cloned().unwrap_or_else(|| json!([])),
        })]
    } else {
        return Ok("❌ channelId + permissions requis".into());
    };

    for perm in &entries {
        let Some(target_id) = js::text(perm, "id") else { continue };
        let tid = snowflake(target_id)?;
        let target_type = if perm["type"].as_str() == Some("member") { 1 } else { 0 };
        let allow = perm["allow"].as_array().map(|a| parse_permissions(a)).unwrap_or(0);
        let deny = perm["deny"].as_array().map(|a| parse_permissions(a)).unwrap_or(0);
        let body = json!({
            "allow": allow.to_string(),
            "deny": deny.to_string(),
            "type": target_type,
        });
        match app.rest.put(&format!("/channels/{cid}/permissions/{tid}"), Some(&body), reason).await {
            Ok(_) => {}
            Err(e) if e.is_not_found() => return Ok(format!("❌ Canal {channel_id} introuvable")),
            Err(e) => return Err(e),
        }
    }
    Ok("✅ Permissions mises à jour".into())
}

async fn categories_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let reason = js::text(args, "reason");

    match args["action"].as_str().unwrap_or_default() {
        "lister" => {
            let Some(guild_id) = resolve_guild_id(app, args).await? else {
                return Ok("❌ Aucun serveur".into());
            };
            let gid = snowflake(&guild_id)?;
            let data = app.rest.get(&format!("/guilds/{gid}/channels")).await?;
            let list = data.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_categories_list(list))
        }
        "trouver" => {
            let Some(guild_id) = resolve_guild_id(app, args).await? else {
                return Ok("❌ Aucun serveur".into());
            };
            let Some(query) = js::text(args, "name")
                .or_else(|| js::text(args, "query"))
                .or_else(|| js::text(args, "categoryName"))
            else {
                return Ok("❌ name requis pour trouver une catégorie".into());
            };
            let gid = snowflake(&guild_id)?;
            let data = app.rest.get(&format!("/guilds/{gid}/channels")).await?;
            let list = data.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_category_find(list, query))
        }
        "creer" => {
            let Some(guild_id) = resolve_guild_id(app, args).await? else {
                return Ok("❌ Aucun serveur".into());
            };
            let Some(name) = js::text(args, "name") else {
                return Ok("❌ name requis pour créer une catégorie".into());
            };
            let gid = snowflake(&guild_id)?;
            let mut body = Map::new();
            body.insert("name".into(), json!(name));
            body.insert("type".into(), json!(channel_type::CATEGORY));
            if let Some(pos) = args.get("position").and_then(Value::as_i64) {
                body.insert("position".into(), json!(pos));
            }
            let cat = app.rest.post(&format!("/guilds/{gid}/channels"), &Value::Object(body), reason).await?;
            let created_name = cat["name"].as_str().unwrap_or(name);
            let created_id = cat["id"].as_str().unwrap_or_default();
            Ok(format!("✅ Catégorie **{created_name}** créée (ID: {created_id})"))
        }
        "modifier" => {
            let Some(cat_id) = js::text(args, "categoryId").or_else(|| js::text(args, "channelId")) else {
                return Ok("❌ categoryId requis pour modifier une catégorie".into());
            };
            let cid = snowflake(cat_id)?;
            let mut body = Map::new();
            if let Some(name) = js::text(args, "name").or_else(|| js::text(args, "newName")) {
                body.insert("name".into(), json!(name));
            }
            if let Some(pos) = args.get("position").and_then(Value::as_i64) {
                body.insert("position".into(), json!(pos));
            }
            match app.rest.patch(&format!("/channels/{cid}"), &Value::Object(body), reason).await {
                Ok(cat) => Ok(format!("✅ Catégorie **{}** modifiée", cat["name"].as_str().unwrap_or(cat_id))),
                Err(e) if e.is_not_found() => Ok(format!("❌ Catégorie {cat_id} introuvable")),
                Err(e) => Err(e),
            }
        }
        "supprimer" => {
            let Some(cat_id) = js::text(args, "categoryId").or_else(|| js::text(args, "channelId")) else {
                return Ok("❌ categoryId requis pour supprimer une catégorie".into());
            };
            let cid = snowflake(cat_id)?;
            match app.rest.delete(&format!("/channels/{cid}"), reason).await {
                Ok(_) => Ok("✅ Catégorie supprimée".into()),
                Err(e) if e.is_not_found() => Ok(format!("❌ Catégorie {cat_id} introuvable")),
                Err(e) => Err(e),
            }
        }
        _ => Ok("❌ Action catégorie invalide".into()),
    }
}

async fn roles_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let Some(guild_id) = resolve_guild_id(app, args).await? else {
        return Ok("❌ Aucun serveur".into());
    };
    let gid = snowflake(&guild_id)?;

    match args["action"].as_str().unwrap_or_default() {
        "lister" => {
            let include_perms = js::flag(args, "includePermissions");
            let data = app.rest.get(&format!("/guilds/{gid}/roles")).await?;
            let list = data.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_roles(list, include_perms))
        }
        "creer" => {
            let Some(name) = js::text(args, "name") else {
                return Ok("❌ name requis pour creer role".into());
            };
            let mut body = Map::new();
            body.insert("name".into(), json!(name));
            body.insert("hoist".into(), json!(js::flag(args, "hoist")));
            body.insert("mentionable".into(), json!(js::flag(args, "mentionable")));
            if let Some(hex) = js::text(args, "color").and_then(parse_hex_color) {
                body.insert("color".into(), json!(hex));
            }
            if let Some(perms) = args["permissions"].as_array() {
                body.insert("permissions".into(), json!(parse_permissions(perms).to_string()));
            }
            let role = app.rest.post(&format!("/guilds/{gid}/roles"), &Value::Object(body), None).await?;
            let created_name = role["name"].as_str().unwrap_or(name);
            let created_id = role["id"].as_str().unwrap_or_default();
            Ok(format!("✅ Rôle **{created_name}** créé (ID: {created_id})"))
        }
        "modifier" => {
            let Some(role_id) = js::text(args, "roleId") else {
                return Ok("❌ roleId requis pour edit role".into());
            };
            let rid = snowflake(role_id)?;
            let mut body = Map::new();
            if let Some(new_name) = js::text(args, "newName").or_else(|| js::text(args, "name")) {
                body.insert("name".into(), json!(new_name));
            }
            if let Some(hex) = js::text(args, "color").and_then(parse_hex_color) {
                body.insert("color".into(), json!(hex));
            }
            if let Some(hoist) = args.get("hoist").and_then(Value::as_bool) {
                body.insert("hoist".into(), json!(hoist));
            }
            if let Some(mentionable) = args.get("mentionable").and_then(Value::as_bool) {
                body.insert("mentionable".into(), json!(mentionable));
            }
            match app.rest.patch(&format!("/guilds/{gid}/roles/{rid}"), &Value::Object(body), None).await {
                Ok(role) => Ok(format!("✅ Rôle **{}** modifié", role["name"].as_str().unwrap_or_default())),
                Err(e) if e.is_not_found() => Ok(format!("❌ Rôle {role_id} introuvable")),
                Err(e) => Err(e),
            }
        }
        "supprimer" => {
            let Some(role_id) = js::text(args, "roleId") else {
                return Ok("❌ roleId requis pour delete role".into());
            };
            let rid = snowflake(role_id)?;
            match app.rest.delete(&format!("/guilds/{gid}/roles/{rid}"), None).await {
                Ok(_) => Ok("✅ Rôle supprimé".into()),
                Err(e) if e.is_not_found() => Ok(format!("❌ Rôle {role_id} introuvable")),
                Err(e) => Err(e),
            }
        }
        "permissions" => {
            let allow = args["allow"].as_array();
            let deny = args["deny"].as_array();
            let Some(role_id) = js::text(args, "roleId") else {
                return Ok("❌ roleId + allow/deny requis".into());
            };
            if allow.is_none() && deny.is_none() {
                return Ok("❌ roleId + allow/deny requis".into());
            }
            let rid = snowflake(role_id)?;
            let roles = app.rest.get(&format!("/guilds/{gid}/roles")).await?;
            let Some(role) = roles.as_array().and_then(|a| a.iter().find(|r| r["id"] == role_id)) else {
                return Ok(format!("❌ Rôle {role_id} introuvable"));
            };
            let current = role["permissions"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let allow_bits = allow.map(|a| parse_permissions(a)).unwrap_or(0);
            let deny_bits = deny.map(|d| parse_permissions(d)).unwrap_or(0);
            let updated = (current | allow_bits) & !deny_bits;
            let body = json!({ "permissions": updated.to_string() });
            app.rest.patch(&format!("/guilds/{gid}/roles/{rid}"), &body, None).await?;
            Ok("✅ Permissions du rôle mises à jour".into())
        }
        _ => Ok("❌ Action role invalide".into()),
    }
}

async fn server_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    match args["action"].as_str().unwrap_or_default() {
        "lister" => {
            app.ensure_connected()?;
            let data = app.rest.get("/users/@me/guilds").await?;
            let list = data.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_guilds_list(list))
        }
        "info" => {
            app.ensure_connected()?;
            let Some(guild_id) = resolve_guild_id(app, args).await? else {
                return Ok("❌ Aucun serveur disponible".into());
            };
            let gid = snowflake(&guild_id)?;
            let guild = app.rest.get(&format!("/guilds/{gid}?with_counts=true")).await?;
            let channels = app.rest.get(&format!("/guilds/{gid}/channels")).await?;
            let channel_count = channels.as_array().map_or(0, Vec::len);
            let member_count = app
                .gateway
                .member_count(&guild_id)
                .or_else(|| guild["approximate_member_count"].as_i64())
                .unwrap_or(0);
            Ok(format_server_info(&guild, &guild_id, member_count, channel_count))
        }
        "statut" => Ok(format_server_status(app)),
        "reinitialiser" => {
            app.gateway.reset();
            app.ensure_connected()?;
            Ok("✅ Connexion Discord réinitialisée".into())
        }
        _ => Ok("❌ Action invalide".into()),
    }
}

fn build_channel_patch_body(args: &Value) -> Result<Value> {
    let mut body = Map::new();
    if let Some(name) = js::text(args, "name").or_else(|| js::text(args, "newName")) {
        body.insert("name".into(), json!(name));
    }
    if let Some(topic) = args.get("topic").and_then(Value::as_str) {
        body.insert("topic".into(), json!(topic));
    }
    if let Some(nsfw) = args.get("nsfw").and_then(Value::as_bool) {
        body.insert("nsfw".into(), json!(nsfw));
    }
    if let Some(rate) = js::uint(args, "rateLimitPerUser") {
        body.insert("rate_limit_per_user".into(), json!(rate));
    }
    if matches!(args.get("parentId"), Some(Value::Null)) {
        body.insert("parent_id".into(), Value::Null);
    } else if let Some(cat) = js::text(args, "parentId").or_else(|| js::text(args, "categoryId")) {
        body.insert("parent_id".into(), json!(snowflake(cat)?));
    }
    if let Some(pos) = args.get("position").and_then(Value::as_i64) {
        body.insert("position".into(), json!(pos));
    }
    Ok(Value::Object(body))
}

fn parse_permissions(names: &[Value]) -> u64 {
    let mut bits = 0u64;
    for entry in names {
        let Some(name) = entry.as_str() else { continue };
        if let Some((_, bit)) = PERMISSIONS
            .iter()
            .find(|(n, _)| *n == name)
            .or_else(|| PERMISSIONS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)))
        {
            bits |= 1u64 << bit;
        }
    }
    bits
}

fn permissions_to_names(bits: u64) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut seen = 0u64;
    for &(name, bit) in PERMISSIONS.iter() {
        let mask = 1u64 << bit;
        if bits & mask != 0 && seen & mask == 0 {
            seen |= mask;
            out.push(name);
        }
    }
    out
}

fn parse_hex_color(s: &str) -> Option<u32> {
    u32::from_str_radix(s.trim().trim_start_matches('#'), 16).ok().filter(|&c| c <= 0xFF_FFFF)
}

fn channel_emoji(ch_type: Option<u64>) -> &'static str {
    match ch_type {
        Some(channel_type::TEXT) => "💬",
        Some(channel_type::VOICE) => "🔊",
        Some(channel_type::CATEGORY) => "📁",
        Some(channel_type::STAGE) => "🎙️",
        Some(channel_type::FORUM) => "🗂️",
        Some(channel_type::MEDIA) => "🖼️",
        _ => "📌",
    }
}

fn channel_type_label(ch_type: Option<u64>) -> &'static str {
    match ch_type {
        Some(channel_type::TEXT) => "Texte",
        Some(channel_type::VOICE) => "Vocal",
        Some(channel_type::CATEGORY) => "Catégorie",
        Some(channel_type::STAGE) => "Conférence",
        Some(channel_type::FORUM) => "Forum",
        Some(channel_type::MEDIA) => "Média",
        _ => "Autre",
    }
}

fn format_channels(all: &[Value], filter_type: &str) -> String {
    let parents: HashMap<&str, &str> = all
        .iter()
        .filter_map(|c| Some((c["id"].as_str()?, c["name"].as_str()?)))
        .collect();

    let wanted = match filter_type {
        "text" => Some(channel_type::TEXT),
        "voice" => Some(channel_type::VOICE),
        "category" => Some(channel_type::CATEGORY),
        _ => None,
    };

    let mut filtered: Vec<&Value> = all
        .iter()
        .filter(|c| wanted.is_none_or(|t| c["type"].as_u64() == Some(t)))
        .collect();
    filtered.sort_by(|a, b| {
        js::locale_cmp(a["name"].as_str().unwrap_or_default(), b["name"].as_str().unwrap_or_default())
    });

    let list = filtered
        .iter()
        .map(|c| {
            let emoji = channel_emoji(c["type"].as_u64());
            let name = c["name"].as_str().unwrap_or_default();
            let id = c["id"].as_str().unwrap_or_default();
            let cat = c["parent_id"]
                .as_str()
                .and_then(|pid| parents.get(pid))
                .map(|p| format!(" ({p})"))
                .unwrap_or_default();
            format!("{emoji} **{name}**{cat} [{id}]")
        })
        .collect::<Vec<_>>()
        .join("\n");

    format!("📋 **{} canaux** ({filter_type}):\n\n{list}", filtered.len())
}

fn format_channel_info(ch: &Value) -> String {
    let name = ch["name"].as_str().unwrap_or_default();
    let id = ch["id"].as_str().unwrap_or_default();
    let ch_type = ch["type"].as_u64();
    let emoji = channel_emoji(ch_type);
    let label = channel_type_label(ch_type);
    let topic = ch["topic"].as_str().filter(|s| !s.is_empty()).unwrap_or("Aucun");
    let nsfw = if ch["nsfw"] == true { "Oui" } else { "Non" };
    let position = ch["position"].as_i64().unwrap_or(0);
    let parent = ch["parent_id"].as_str().unwrap_or("Aucune");
    let slowmode = ch["rate_limit_per_user"].as_u64().unwrap_or(0);
    let overwrites = ch["permission_overwrites"].as_array().map_or(0, Vec::len);
    let created = js::snowflake_time(id).map(js::iso).unwrap_or_default();
    format!(
        "{emoji} **{name}**\nID: {id}\nType: {label}\nSujet: {topic}\nNSFW: {nsfw}\nPosition: {position}\nCatégorie: {parent}\nMode lent: {slowmode}s\nSurcharges permissions: {overwrites}\nCréé le: {created}"
    )
}

fn format_channel_permissions(ch: &Value) -> String {
    let name = ch["name"].as_str().unwrap_or_default();
    let id = ch["id"].as_str().unwrap_or_default();
    let overwrites = ch["permission_overwrites"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if overwrites.is_empty() {
        return format!("🔐 **Permissions de #{name}** (`{id}`): aucune surcharge configurée.");
    }
    let lines: Vec<String> = overwrites
        .iter()
        .map(|o| {
            let tid = o["id"].as_str().unwrap_or_default();
            let kind = if o["type"].as_u64() == Some(1) { "membre" } else { "rôle" };
            let allow_bits = o["allow"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let deny_bits = o["deny"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let allow = permissions_to_names(allow_bits);
            let deny = permissions_to_names(deny_bits);
            let allow_str = if allow.is_empty() { "aucune".into() } else { allow.join(", ") };
            let deny_str = if deny.is_empty() { "aucune".into() } else { deny.join(", ") };
            format!("• `{tid}` ({kind})\n   ✅ Allow: {allow_str}\n   🚫 Deny: {deny_str}")
        })
        .collect();
    format!(
        "🔐 **{} surcharge(s) de permissions sur #{name}** (`{id}`):\n\n{}",
        overwrites.len(),
        lines.join("\n")
    )
}

fn format_categories_list(all: &[Value]) -> String {
    let mut cats: Vec<&Value> = all
        .iter()
        .filter(|c| c["type"].as_u64() == Some(channel_type::CATEGORY))
        .collect();
    if cats.is_empty() {
        return "📁 **0 catégories** sur ce serveur.".into();
    }
    cats.sort_by(|a, b| {
        a["position"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&b["position"].as_i64().unwrap_or(0))
            .then_with(|| {
                js::locale_cmp(a["name"].as_str().unwrap_or_default(), b["name"].as_str().unwrap_or_default())
            })
    });

    let mut counts: HashMap<&str, usize> = HashMap::new();
    for c in all {
        if let Some(pid) = c["parent_id"].as_str() {
            *counts.entry(pid).or_insert(0) += 1;
        }
    }

    let list = cats
        .iter()
        .map(|cat| {
            let id = cat["id"].as_str().unwrap_or_default();
            let name = cat["name"].as_str().unwrap_or_default();
            let count = counts.get(id).copied().unwrap_or(0);
            format!("📁 **{name}** [{id}] — {count} canal(aux)")
        })
        .collect::<Vec<_>>()
        .join("\n");

    format!("📁 **{} catégorie(s)**:\n\n{list}", cats.len())
}

fn format_category_find(all: &[Value], query: &str) -> String {
    let needle = query.trim().to_lowercase();
    let cats: Vec<&Value> = all
        .iter()
        .filter(|c| c["type"].as_u64() == Some(channel_type::CATEGORY))
        .collect();

    let mut matched: Vec<&Value> = cats
        .iter()
        .copied()
        .filter(|c| c["name"].as_str().unwrap_or_default().to_lowercase() == needle)
        .collect();
    if matched.is_empty() {
        matched = cats
            .into_iter()
            .filter(|c| c["name"].as_str().unwrap_or_default().to_lowercase().contains(&needle))
            .collect();
    }

    if matched.is_empty() {
        return format!("❌ Aucune catégorie trouvée pour « {query} »");
    }

    let blocks: Vec<String> = matched
        .iter()
        .map(|cat| {
            let cat_id = cat["id"].as_str().unwrap_or_default();
            let cat_name = cat["name"].as_str().unwrap_or_default();
            let mut children: Vec<&Value> = all
                .iter()
                .filter(|c| c["parent_id"].as_str() == Some(cat_id))
                .collect();
            children.sort_by(|a, b| {
                a["position"]
                    .as_i64()
                    .unwrap_or(0)
                    .cmp(&b["position"].as_i64().unwrap_or(0))
                    .then_with(|| {
                        js::locale_cmp(
                            a["name"].as_str().unwrap_or_default(),
                            b["name"].as_str().unwrap_or_default(),
                        )
                    })
            });
            let child_lines = if children.is_empty() {
                "   (aucun canal)".into()
            } else {
                children
                    .iter()
                    .map(|c| {
                        let emoji = channel_emoji(c["type"].as_u64());
                        let name = c["name"].as_str().unwrap_or_default();
                        let id = c["id"].as_str().unwrap_or_default();
                        format!("   {emoji} **{name}** [{id}]")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            format!("📁 **{cat_name}** [{cat_id}] ({} canal(aux)):\n{child_lines}", children.len())
        })
        .collect();

    blocks.join("\n\n")
}

fn format_roles(all: &[Value], include_permissions: bool) -> String {
    let mut roles: Vec<&Value> = all.iter().filter(|r| r["name"].as_str() != Some("@everyone")).collect();
    roles.sort_by(|a, b| b["position"].as_i64().unwrap_or(0).cmp(&a["position"].as_i64().unwrap_or(0)));

    let list = roles
        .iter()
        .map(|r| {
            let name = r["name"].as_str().unwrap_or_default();
            let id = r["id"].as_str().unwrap_or_default();
            let color = r["color"].as_u64().unwrap_or(0);
            let color_str = if color != 0 { format!(" 🎨 #{color:06x}") } else { String::new() };
            let perms_str = if include_permissions {
                let bits = r["permissions"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                format!("\n   {}", permissions_to_names(bits).join(", "))
            } else {
                String::new()
            };
            format!("• **{name}** ({id}){color_str}{perms_str}")
        })
        .collect::<Vec<_>>()
        .join("\n");

    format!("📋 **{} rôles**:\n\n{list}", roles.len())
}

fn format_guilds_list(guilds: &[Value]) -> String {
    if guilds.is_empty() {
        return "ℹ️ Le bot n'est présent sur aucun serveur.".into();
    }
    let list = guilds
        .iter()
        .map(|g| {
            let name = g["name"].as_str().unwrap_or_default();
            let id = g["id"].as_str().unwrap_or_default();
            let owner = if g["owner"] == true { " 👑 Propriétaire" } else { "" };
            let perms_bits = g["permissions"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let perms_names = permissions_to_names(perms_bits);
            let perms_str = if perms_names.contains(&"Administrator") {
                "Administrator".to_string()
            } else if perms_names.is_empty() {
                "aucune".to_string()
            } else {
                format!("{} permission(s)", perms_names.len())
            };
            let features: Vec<&str> = g["features"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let feat_str = if features.is_empty() {
                String::new()
            } else {
                format!("\n   Fonctionnalités: {}", features.join(", "))
            };
            format!("• **{name}** (`{id}`){owner}\n   Permissions: {perms_str}{feat_str}")
        })
        .collect::<Vec<_>>()
        .join("\n");

    format!("🖥️ **{} serveur(s)**:\n\n{list}", guilds.len())
}

fn format_server_info(guild: &Value, guild_id: &str, member_count: i64, channel_count: usize) -> String {
    let name = guild["name"].as_str().unwrap_or_default();
    let role_count = guild["roles"].as_array().map_or(0, Vec::len);
    let created = js::snowflake_time(guild_id).map(js::iso).unwrap_or_default();
    format!(
        "🖥️ **{name}**\nID: {guild_id}\nMembres: {member_count}\nCanaux: {channel_count}\nRôles: {role_count}\nCréé le: {created}"
    )
}

fn format_server_status(app: &App) -> String {
    let token_ok = app.config.token.is_some();
    let ready = app.gateway.is_ready();
    let invalid = app.gateway.token_invalid();
    let bot_id = app.gateway.user_id().unwrap_or_else(|| "Inconnu".into());
    let guild = app.gateway.first_guild().unwrap_or_else(|| "Aucun".into());
    let state = if invalid {
        "🔴 Token invalide"
    } else if ready {
        "🟢 Connecté"
    } else if token_ok {
        "🟡 Connexion en cours"
    } else {
        "⚫ Token non configuré"
    };
    format!(
        "🤖 **Statut Discord**\nÉtat: {state}\nToken configuré: {}\nPasserelle prête: {}\nBot ID: {bot_id}\nServeur par défaut: {guild}",
        if token_ok { "Oui" } else { "Non" },
        if ready { "Oui" } else { "Non" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_aller_retour() {
        let bits = parse_permissions(&[json!("ViewChannel"), json!("SendMessages"), json!("ManageGuildExpressions")]);
        assert_eq!(bits, (1 << 10) | (1 << 11) | (1 << 30));
        let names = permissions_to_names(bits);
        assert_eq!(names, vec!["ViewChannel", "SendMessages", "ManageEmojisAndStickers"]);
    }

    #[test]
    fn couleurs_hex() {
        assert_eq!(parse_hex_color("#ffd700"), Some(0xffd700));
        assert_eq!(parse_hex_color("5865F2"), Some(0x5865f2));
        assert_eq!(parse_hex_color("invalid"), None);
    }

    #[test]
    fn formatage_canaux_et_filtre() {
        let data = vec![
            json!({"id": "1", "name": "Catégorie", "type": 4}),
            json!({"id": "2", "name": "z-vocal", "type": 2, "parent_id": "1"}),
            json!({"id": "3", "name": "général", "type": 0, "parent_id": "1"}),
        ];
        assert_eq!(
            format_channels(&data, "all"),
            "📋 **3 canaux** (all):\n\n📁 **Catégorie** [1]\n💬 **général** (Catégorie) [3]\n🔊 **z-vocal** (Catégorie) [2]"
        );
        assert_eq!(
            format_channels(&data, "text"),
            "📋 **1 canaux** (text):\n\n💬 **général** (Catégorie) [3]"
        );
    }

    #[test]
    fn formatage_roles_et_serveur() {
        let roles = vec![
            json!({"id": "10", "name": "@everyone", "position": 0, "color": 0, "permissions": "0"}),
            json!({"id": "11", "name": "Membre", "position": 1, "color": 0, "permissions": "1024"}),
            json!({"id": "12", "name": "Admin", "position": 5, "color": 16766720, "permissions": "8"}),
        ];
        assert_eq!(
            format_roles(&roles, true),
            "📋 **2 rôles**:\n\n• **Admin** (12) 🎨 #ffd700\n   Administrator\n• **Membre** (11)\n   ViewChannel"
        );
        let guild = json!({"name": "Mon Serveur", "roles": roles});
        assert_eq!(
            format_server_info(&guild, "175928847299117063", 42, 7),
            "🖥️ **Mon Serveur**\nID: 175928847299117063\nMembres: 42\nCanaux: 7\nRôles: 3\nCréé le: 2016-04-30T11:18:25.796Z"
        );
    }

    #[test]
    fn formatage_liste_serveurs() {
        assert_eq!(format_guilds_list(&[]), "ℹ️ Le bot n'est présent sur aucun serveur.");
        let guilds = vec![
            json!({"id": "100", "name": "Alpha", "owner": true, "permissions": "8", "features": ["COMMUNITY", "NEWS"]}),
            json!({"id": "200", "name": "Beta", "owner": false, "permissions": "1024", "features": []}),
        ];
        let out = format_guilds_list(&guilds);
        assert!(out.starts_with("🖥️ **2 serveur(s)**:\n\n"));
        assert!(out.contains("• **Alpha** (`100`) 👑 Propriétaire\n   Permissions: Administrator\n   Fonctionnalités: COMMUNITY, NEWS"));
        assert!(out.contains("• **Beta** (`200`)\n   Permissions: 1 permission(s)"));
    }

    #[test]
    fn construction_patch_canal() {
        let body = build_channel_patch_body(&json!({
            "name": "annonces",
            "topic": "Infos",
            "nsfw": true,
            "rateLimitPerUser": 15,
            "parentId": "123456",
            "position": 3
        }))
        .unwrap();
        assert_eq!(body["name"], "annonces");
        assert_eq!(body["topic"], "Infos");
        assert_eq!(body["nsfw"], true);
        assert_eq!(body["rate_limit_per_user"], 15);
        assert_eq!(body["parent_id"], "123456");
        assert_eq!(body["position"], 3);

        let cleared = build_channel_patch_body(&json!({ "parentId": null })).unwrap();
        assert!(cleared["parent_id"].is_null());
    }

    #[test]
    fn formatage_permissions_canal() {
        let ch = json!({
            "id": "50",
            "name": "staff",
            "permission_overwrites": [
                {"id": "10", "type": 0, "allow": "1024", "deny": "2048"},
                {"id": "20", "type": 1, "allow": "0", "deny": "0"}
            ]
        });
        let out = format_channel_permissions(&ch);
        assert!(out.contains("2 surcharge(s) de permissions sur #staff"));
        assert!(out.contains("`10` (rôle)\n   ✅ Allow: ViewChannel\n   🚫 Deny: SendMessages"));
        assert!(out.contains("`20` (membre)\n   ✅ Allow: aucune\n   🚫 Deny: aucune"));
    }

    #[test]
    fn formatage_categories_et_recherche() {
        let channels = vec![
            json!({"id": "10", "name": "Communauté", "type": 4, "position": 1}),
            json!({"id": "11", "name": "Staff", "type": 4, "position": 0}),
            json!({"id": "20", "name": "général", "type": 0, "parent_id": "10", "position": 0}),
            json!({"id": "21", "name": "vocal", "type": 2, "parent_id": "10", "position": 1}),
        ];
        let listed = format_categories_list(&channels);
        assert_eq!(
            listed,
            "📁 **2 catégorie(s)**:\n\n📁 **Staff** [11] — 0 canal(aux)\n📁 **Communauté** [10] — 2 canal(aux)"
        );
        let found = format_category_find(&channels, "communauté");
        assert!(found.contains("📁 **Communauté** [10] (2 canal(aux)):"));
        assert!(found.contains("💬 **général** [20]"));
        assert!(found.contains("🔊 **vocal** [21]"));
        assert_eq!(format_category_find(&channels, "inexistante"), "❌ Aucune catégorie trouvée pour « inexistante »");
    }
}
