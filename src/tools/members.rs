//! Outils de gestion des membres et de modération (`discord_members`, `discord_moderation`).

use crate::{App, Result, app::snowflake, discord::channel_type, js};
use chrono::{DateTime, Duration, Utc};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};

static DURATION_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d+)([hmsd])$").expect("regex valide"));

pub async fn members(app: &Arc<App>, args: &Value) -> Result<String> {
    match members_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [discord_members] {e}");
            Ok(format!("❌ Erreur: {e}"))
        }
    }
}

pub async fn moderation(app: &Arc<App>, args: &Value) -> Result<String> {
    match moderation_inner(app, args).await {
        Ok(text) => Ok(text),
        Err(e) => {
            tracing::error!("❌ [discord_moderation] {e}");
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

async fn members_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let Some(guild_id) = resolve_guild_id(app, args).await? else {
        return Ok("❌ Aucun serveur".into());
    };
    let gid = snowflake(&guild_id)?;
    let reason = js::text(args, "reason");

    match args["action"].as_str().unwrap_or_default() {
        "lister" => {
            let members = fetch_all_members(app, gid).await?;
            let include_bots = js::flag(args, "includeBots");
            let search = js::text(args, "search");
            let sort_by = args["sortBy"].as_str().unwrap_or("joined");
            let limit = js::uint(args, "limit").unwrap_or(20) as usize;
            Ok(format_members_list(&members, include_bots, search, sort_by, limit))
        }
        "rechercher" => {
            let Some(query) = js::text(args, "query").or_else(|| js::text(args, "search")) else {
                return Ok("❌ query requis pour rechercher".into());
            };
            let limit = js::uint(args, "limit").filter(|&n| n > 0).unwrap_or(20).min(1000);
            let path = build_search_path(gid, query, limit);
            let data = app.rest.get(&path).await?;
            let list = data.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_members_search(list, query))
        }
        "info" => {
            let Some(user_id) = js::text(args, "userId") else {
                return Ok("❌ userId requis pour info".into());
            };
            let uid = snowflake(user_id)?;
            match app.rest.get(&format!("/guilds/{gid}/members/{uid}")).await {
                Ok(member) => Ok(format_member_info(&member)),
                Err(e) if e.is_not_found() => Ok(format!("❌ Membre {user_id} introuvable")),
                Err(e) => Err(e),
            }
        }
        "surnom" => {
            let Some(user_id) = js::text(args, "userId") else {
                return Ok("❌ userId requis pour surnom".into());
            };
            let uid = snowflake(user_id)?;
            let nick = js::text(args, "nick").or_else(|| js::text(args, "nickname"));
            let body = match nick {
                Some(n) => json!({ "nick": n }),
                None => json!({ "nick": Value::Null }),
            };
            let updated = app.rest.patch(&format!("/guilds/{gid}/members/{uid}"), &body, reason).await?;
            match nick {
                Some(n) => Ok(format!("✅ Surnom modifié en **{n}** pour `{user_id}`")),
                None => Ok(format!("✅ Surnom réinitialisé pour {}", display_name(&updated))),
            }
        }
        "deplacer" => {
            let (Some(user_id), Some(channel_id)) = (js::text(args, "userId"), js::text(args, "channelId")) else {
                return Ok("❌ userId + channelId requis pour move".into());
            };
            let uid = snowflake(user_id)?;
            let cid = snowflake(channel_id)?;
            let member = app.rest.get(&format!("/guilds/{gid}/members/{uid}")).await?;
            let channel = match app.channel(cid).await {
                Ok(c) => c,
                Err(e) if e.is_not_found() => return Ok("❌ Canal vocal introuvable".into()),
                Err(e) => return Err(e),
            };
            let is_voice = matches!(channel["type"].as_u64(), Some(channel_type::VOICE | channel_type::STAGE));
            if !is_voice {
                return Ok("❌ Canal vocal introuvable".into());
            }
            let body = json!({ "channel_id": cid });
            app.rest.patch(&format!("/guilds/{gid}/members/{uid}"), &body, reason).await?;
            let ch_name = channel["name"].as_str().unwrap_or(channel_id);
            Ok(format!("✅ {} déplacé vers {ch_name}", display_name(&member)))
        }
        "ajouter_role" => {
            let (Some(user_id), Some(role_id)) = (js::text(args, "userId"), js::text(args, "roleId")) else {
                return Ok("❌ userId + roleId requis pour role_add".into());
            };
            let uid = snowflake(user_id)?;
            let rid = snowflake(role_id)?;
            let member = app.rest.get(&format!("/guilds/{gid}/members/{uid}")).await?;
            let Some(role_name) = find_role_name(app, gid, rid).await? else {
                return Ok(format!("❌ Rôle {role_id} introuvable"));
            };
            app.rest.put(&format!("/guilds/{gid}/members/{uid}/roles/{rid}"), None, reason).await?;
            Ok(format!("✅ Rôle {role_name} ajouté à {}", display_name(&member)))
        }
        "retirer_role" => {
            let (Some(user_id), Some(role_id)) = (js::text(args, "userId"), js::text(args, "roleId")) else {
                return Ok("❌ userId + roleId requis pour role_remove".into());
            };
            let uid = snowflake(user_id)?;
            let rid = snowflake(role_id)?;
            let member = app.rest.get(&format!("/guilds/{gid}/members/{uid}")).await?;
            let Some(role_name) = find_role_name(app, gid, rid).await? else {
                return Ok(format!("❌ Rôle {role_id} introuvable"));
            };
            app.rest.delete(&format!("/guilds/{gid}/members/{uid}/roles/{rid}"), reason).await?;
            Ok(format!("✅ Rôle {role_name} retiré de {}", display_name(&member)))
        }
        _ => Ok("❌ Action member invalide".into()),
    }
}

async fn moderation_inner(app: &Arc<App>, args: &Value) -> Result<String> {
    app.ensure_connected()?;
    let Some(guild_id) = resolve_guild_id(app, args).await? else {
        return Ok("❌ Aucun serveur".into());
    };
    let gid = snowflake(&guild_id)?;
    let reason = js::text(args, "reason");

    match args["action"].as_str().unwrap_or_default() {
        "expulser" => {
            let Some(user_id) = js::text(args, "userId") else {
                return Ok("❌ userId requis pour expulser".into());
            };
            let uid = snowflake(user_id)?;
            let member = app.rest.get(&format!("/guilds/{gid}/members/{uid}")).await?;
            app.rest.delete(&format!("/guilds/{gid}/members/{uid}"), reason).await?;
            let suffix = reason.map(|r| format!(" | Raison: {r}")).unwrap_or_default();
            Ok(format!("👢 **KICK** {}{suffix}", display_name(&member)))
        }
        "bannir" => {
            let Some(user_id) = js::text(args, "userId") else {
                return Ok("❌ userId requis pour bannir".into());
            };
            let uid = snowflake(user_id)?;
            let days = js::uint(args, "deleteMessagesDays").unwrap_or(0);
            let body = json!({ "delete_message_seconds": days * 86_400 });
            app.rest.put(&format!("/guilds/{gid}/bans/{uid}"), Some(&body), reason).await?;
            let suffix = reason.map(|r| format!(" | Raison: {r}")).unwrap_or_default();
            Ok(format!("🔨 **BAN** {user_id}{suffix}"))
        }
        "debannir" => {
            let Some(user_id) = js::text(args, "userId") else {
                return Ok("❌ userId requis pour debannir".into());
            };
            let uid = snowflake(user_id)?;
            app.rest.delete(&format!("/guilds/{gid}/bans/{uid}"), reason).await?;
            Ok(format!("✅ **UNBAN** {user_id}"))
        }
        "lister_bans" => {
            let limit = js::uint(args, "limit").filter(|&n| n > 0).unwrap_or(50).min(1000);
            let data = app.rest.get(&format!("/guilds/{gid}/bans?limit={limit}")).await?;
            let list = data.as_array().map(Vec::as_slice).unwrap_or(&[]);
            Ok(format_bans_list(list))
        }
        "exclure" | "timeout" => {
            let Some(user_id) = js::text(args, "userId") else {
                return Ok("❌ userId requis pour exclure".into());
            };
            let uid = snowflake(user_id)?;
            let duration = js::text(args, "duration");
            let ms = match duration {
                Some(d) => match parse_duration_ms(d) {
                    Some(v) => Some(v),
                    None => return Ok(format!("❌ Durée invalide « {d} » (ex: 30s, 10m, 1h, 7d)")),
                },
                None => None,
            };
            let until = ms.map(|m| Value::String(js::iso(Utc::now() + Duration::milliseconds(m)))).unwrap_or(Value::Null);
            let body = json!({ "communication_disabled_until": until });
            let updated = app.rest.patch(&format!("/guilds/{gid}/members/{uid}"), &body, reason).await?;
            let name = display_name(&updated);
            match (ms, duration) {
                (Some(_), Some(dur)) => Ok(format!("✅ Timeout {dur} appliqué à {name}")),
                _ => Ok(format!("✅ Timeout retiré pour {name}")),
            }
        }
        "retirer_exclusion" => {
            let Some(user_id) = js::text(args, "userId") else {
                return Ok("❌ userId requis pour retirer_exclusion".into());
            };
            let uid = snowflake(user_id)?;
            let body = json!({ "communication_disabled_until": Value::Null });
            let updated = app.rest.patch(&format!("/guilds/{gid}/members/{uid}"), &body, reason).await?;
            Ok(format!("✅ Exclusion retirée pour {}", display_name(&updated)))
        }
        "avertir" => {
            let (Some(user_id), Some(reason)) = (js::text(args, "userId"), reason) else {
                return Ok("❌ userId + reason requis pour avertir".into());
            };
            let uid = snowflake(user_id)?;
            let member = app.rest.get(&format!("/guilds/{gid}/members/{uid}")).await?;
            let sev = js::uint(args, "severity").filter(|&s| s > 0).unwrap_or(1);
            Ok(format_warn(display_name(&member), sev, reason))
        }
        _ => Ok("❌ Action modération invalide".into()),
    }
}

async fn fetch_all_members(app: &App, gid: &str) -> Result<Vec<Value>> {
    let mut all = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..10 {
        let path = match &after {
            Some(id) => format!("/guilds/{gid}/members?limit=1000&after={id}"),
            None => format!("/guilds/{gid}/members?limit=1000"),
        };
        let page = app.rest.get(&path).await?;
        let Some(items) = page.as_array() else { break };
        let count = items.len();
        after = items.last().and_then(|m| m["user"]["id"].as_str().map(str::to_string));
        all.extend(items.iter().cloned());
        if count < 1000 || after.is_none() {
            break;
        }
    }
    Ok(all)
}

async fn find_role_name(app: &App, gid: &str, role_id: &str) -> Result<Option<String>> {
    let roles = app.rest.get(&format!("/guilds/{gid}/roles")).await?;
    Ok(roles
        .as_array()
        .and_then(|a| a.iter().find(|r| r["id"] == role_id))
        .and_then(|r| r["name"].as_str())
        .map(str::to_string))
}

fn build_search_path(gid: &str, query: &str, limit: u64) -> String {
    let encoded = utf8_percent_encode(query.trim(), NON_ALPHANUMERIC);
    format!("/guilds/{gid}/members/search?query={encoded}&limit={limit}")
}

fn display_name(member: &Value) -> &str {
    member["nick"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| member["user"]["global_name"].as_str().filter(|s| !s.is_empty()))
        .or_else(|| member["user"]["username"].as_str())
        .unwrap_or_default()
}

fn parse_duration_ms(s: &str) -> Option<i64> {
    let caps = DURATION_RE.captures(s)?;
    let val: i64 = caps[1].parse().ok()?;
    let mult: i64 = match &caps[2] {
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        _ => return None,
    };
    val.checked_mul(mult)
}

fn joined_ms(member: &Value) -> i64 {
    member["joined_at"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn format_members_list(
    all: &[Value],
    include_bots: bool,
    search: Option<&str>,
    sort_by: &str,
    limit: usize,
) -> String {
    let search_lower = search.map(str::to_lowercase);
    let mut members: Vec<&Value> = all
        .iter()
        .filter(|m| include_bots || m["user"]["bot"] != true)
        .filter(|m| match &search_lower {
            Some(s) => {
                let u = m["user"]["username"].as_str().unwrap_or_default().to_lowercase();
                let d = display_name(m).to_lowercase();
                u.contains(s) || d.contains(s)
            }
            None => true,
        })
        .collect();

    members.sort_by(|a, b| match sort_by {
        "name" => js::locale_cmp(display_name(a), display_name(b)),
        "id" => js::locale_cmp(
            a["user"]["id"].as_str().unwrap_or_default(),
            b["user"]["id"].as_str().unwrap_or_default(),
        ),
        _ => joined_ms(a).cmp(&joined_ms(b)),
    });
    members.truncate(limit);

    let list = members
        .iter()
        .map(|m| {
            let emoji = match m["presence"]["status"].as_str().unwrap_or("offline") {
                "online" => "🟢",
                "idle" => "🌙",
                "dnd" => "🔴",
                _ => "⚫",
            };
            let dname = display_name(m);
            let username = m["user"]["username"].as_str().unwrap_or_default();
            let bot = if m["user"]["bot"] == true { " [🤖]" } else { "" };
            format!("{emoji} **{dname}** ({username}){bot}")
        })
        .collect::<Vec<_>>()
        .join("\n");

    format!("📋 **{} membres**:\n\n{list}", members.len())
}

fn format_members_search(members: &[Value], query: &str) -> String {
    if members.is_empty() {
        return format!("🔍 Aucun membre trouvé pour « {query} ».");
    }
    let list = members
        .iter()
        .map(|m| {
            let dname = display_name(m);
            let username = m["user"]["username"].as_str().unwrap_or_default();
            let uid = m["user"]["id"].as_str().unwrap_or_default();
            let bot = if m["user"]["bot"] == true { " [🤖]" } else { "" };
            format!("• **{dname}** ({username}) [`{uid}`]{bot}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("🔍 **{} résultat(s)** pour « {query} »:\n\n{list}", members.len())
}

fn format_bans_list(bans: &[Value]) -> String {
    if bans.is_empty() {
        return "🔨 Aucun utilisateur banni sur ce serveur.".into();
    }
    let list = bans
        .iter()
        .map(|b| {
            let username = b["user"]["username"].as_str().unwrap_or_default();
            let uid = b["user"]["id"].as_str().unwrap_or_default();
            let reason = b["reason"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|r| format!(" — Raison: {r}"))
                .unwrap_or_default();
            format!("• **{username}** (`{uid}`){reason}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("🔨 **{} bannissement(s)**:\n\n{list}", bans.len())
}

fn format_member_info(member: &Value) -> String {
    let dname = display_name(member);
    let username = member["user"]["username"].as_str().unwrap_or_default();
    let uid = member["user"]["id"].as_str().unwrap_or_default();
    let bot = if member["user"]["bot"] == true { "Oui" } else { "Non" };
    let joined = member["joined_at"]
        .as_str()
        .and_then(js::iso_from)
        .unwrap_or_else(|| "Inconnu".into());
    let created = js::snowflake_time(uid).map(js::iso).unwrap_or_default();
    format!(
        "👤 **{dname}**\nUsername: {username}\nID: {uid}\nBot: {bot}\nRejoint: {joined}\nCompte créé: {created}"
    )
}

fn format_warn(name: &str, severity: u64, reason: &str) -> String {
    let emoji = if severity <= 3 {
        "⚠️"
    } else if severity <= 6 {
        "🔶"
    } else {
        "🔴"
    };
    format!("{emoji} **WARN [{severity}/10]** {name}\nRaison: {reason}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing_durees() {
        assert_eq!(parse_duration_ms("30s"), Some(30_000));
        assert_eq!(parse_duration_ms("15m"), Some(900_000));
        assert_eq!(parse_duration_ms("1h"), Some(3_600_000));
        assert_eq!(parse_duration_ms("7d"), Some(604_800_000));
        assert_eq!(parse_duration_ms("2w"), None);
        assert_eq!(parse_duration_ms("abc"), None);
    }

    #[test]
    fn liste_membres_filtre_et_tri() {
        let members = vec![
            json!({"nick": "Zorro", "joined_at": "2025-01-02T00:00:00+00:00", "user": {"id": "2", "username": "z_user"}}),
            json!({"joined_at": "2025-01-01T00:00:00+00:00", "user": {"id": "1", "username": "alice", "global_name": "Alice"}}),
            json!({"joined_at": "2025-01-03T00:00:00+00:00", "user": {"id": "3", "username": "mybot", "bot": true}}),
        ];
        assert_eq!(
            format_members_list(&members, false, None, "name", 20),
            "📋 **2 membres**:\n\n⚫ **Alice** (alice)\n⚫ **Zorro** (z_user)"
        );
        assert_eq!(
            format_members_list(&members, true, Some("bot"), "joined", 20),
            "📋 **1 membres**:\n\n⚫ **mybot** (mybot) [🤖]"
        );
    }

    #[test]
    fn info_et_avertissement() {
        let m = json!({
            "nick": "Bob",
            "joined_at": "2026-01-02T03:04:05.678901+00:00",
            "user": {"id": "175928847299117063", "username": "bob_u", "bot": false}
        });
        assert_eq!(
            format_member_info(&m),
            "👤 **Bob**\nUsername: bob_u\nID: 175928847299117063\nBot: Non\nRejoint: 2026-01-02T03:04:05.678Z\nCompte créé: 2016-04-30T11:18:25.796Z"
        );
        assert_eq!(format_warn("Bob", 2, "spam"), "⚠️ **WARN [2/10]** Bob\nRaison: spam");
        assert_eq!(format_warn("Bob", 5, "pub"), "🔶 **WARN [5/10]** Bob\nRaison: pub");
        assert_eq!(format_warn("Bob", 9, "raid"), "🔴 **WARN [9/10]** Bob\nRaison: raid");
    }

    #[test]
    fn recherche_membres_et_liste_bans() {
        assert_eq!(
            build_search_path("999", "alice bob", 15),
            "/guilds/999/members/search?query=alice%20bob&limit=15"
        );
        assert_eq!(format_members_search(&[], "inconnu"), "🔍 Aucun membre trouvé pour « inconnu ».");
        let found = vec![json!({"nick": "Al", "user": {"id": "1", "username": "alice"}})];
        assert_eq!(
            format_members_search(&found, "al"),
            "🔍 **1 résultat(s)** pour « al »:\n\n• **Al** (alice) [`1`]"
        );

        assert_eq!(format_bans_list(&[]), "🔨 Aucun utilisateur banni sur ce serveur.");
        let bans = vec![
            json!({"user": {"id": "10", "username": "troll"}, "reason": "spam"}),
            json!({"user": {"id": "20", "username": "raid"}, "reason": null}),
        ];
        assert_eq!(
            format_bans_list(&bans),
            "🔨 **2 bannissement(s)**:\n\n• **troll** (`10`) — Raison: spam\n• **raid** (`20`)"
        );
    }
}
