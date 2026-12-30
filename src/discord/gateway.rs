//! Connexion WebSocket : état du bot et réception des interactions (boutons, menus, modals).

use crate::{App, js};
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::Notify;
use twilight_gateway::{Intents, Message, Shard, ShardId, ShardState};

const BACKOFF_BASE: Duration = Duration::from_secs(5);
const BACKOFF_MAX: Duration = Duration::from_secs(30 * 60);
const MAX_FAILURES: u32 = 10;
const BREAKER_FILE: &str = "circuit-breaker.json";

#[derive(Default)]
struct Inner {
    ready_since: Option<Instant>,
    user: Option<Value>,
    guild_order: Vec<String>,
    member_counts: HashMap<String, i64>,
    token_invalid: bool,
    last_error: Option<String>,
}

#[derive(Default)]
pub struct GatewayState {
    inner: Mutex<Inner>,
    reset: Notify,
}

impl GatewayState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn is_ready(&self) -> bool {
        self.lock().ready_since.is_some()
    }
    pub fn token_invalid(&self) -> bool {
        self.lock().token_invalid
    }
    pub fn first_guild(&self) -> Option<String> {
        self.lock().guild_order.first().cloned()
    }
    /// Nombre de membres tenu à jour par la passerelle.
    pub fn member_count(&self, guild: &str) -> Option<i64> {
        self.lock().member_counts.get(guild).copied()
    }
    pub fn user_id(&self) -> Option<String> {
        self.lock().user.as_ref()?["id"].as_str().map(str::to_string)
    }
    /// Efface les blocages et force une reconnexion (`gestion_serveur` / reinitialiser).
    pub fn reset(&self) {
        let mut s = self.lock();
        s.token_invalid = false;
        s.last_error = None;
        drop(s);
        self.reset.notify_one();
    }
}

fn intents() -> Intents {
    Intents::GUILDS
        | Intents::GUILD_MESSAGES
        | Intents::MESSAGE_CONTENT
        | Intents::GUILD_MESSAGE_REACTIONS
        | Intents::GUILD_MEMBERS
        | Intents::GUILD_EMOJIS_AND_STICKERS
        | Intents::GUILD_WEBHOOKS
}

/// Issue d'une session de passerelle.
enum End {
    /// Réinitialisation demandée par l'utilisateur.
    Reset,
    /// Jeton refusé (code 4004) : inutile de réessayer.
    TokenInvalid,
    Failed(String),
}

/// Boucle de vie : reconnexion avec attente exponentielle, puis coupe-circuit.
pub async fn run(app: Arc<App>) {
    let Some(token) = app.config.token.clone() else {
        tracing::warn!("Token Discord absent : passerelle inactive");
        return;
    };
    let breaker = app.store.load(BREAKER_FILE, Value::Null).await.unwrap_or(Value::Null);
    let mut failures = if breaker["tripped"] == true { MAX_FAILURES } else { 0 };

    loop {
        if failures >= MAX_FAILURES || app.gateway.token_invalid() {
            tracing::error!("Passerelle bloquée : utilisez gestion_serveur (reinitialiser) après correction");
            app.gateway.reset.notified().await;
            failures = 0;
            save_breaker(&app, 0).await;
        }
        let end = session(&app, &token).await;
        let was_ready = {
            let mut s = app.gateway.lock();
            let ready = s.ready_since.take().is_some();
            match &end {
                End::TokenInvalid => {
                    s.token_invalid = true;
                    s.last_error = Some("Jeton refusé par Discord".into());
                }
                End::Failed(e) => s.last_error = Some(e.clone()),
                End::Reset => {}
            }
            ready
        };
        save_status(&app).await;
        if was_ready {
            failures = 0;
        }
        match end {
            End::Reset => failures = 0,
            End::TokenInvalid => tracing::error!("Jeton Discord refusé"),
            End::Failed(e) => {
                failures += 1;
                let wait = BACKOFF_BASE.saturating_mul(1 << (failures - 1).min(16)).min(BACKOFF_MAX);
                tracing::error!("Passerelle fermée ({failures}/{MAX_FAILURES}) : {e}. Nouvel essai dans {}s", wait.as_secs());
                if failures >= MAX_FAILURES {
                    save_breaker(&app, failures).await;
                    continue;
                }
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = app.gateway.reset.notified() => failures = 0,
                }
            }
        }
    }
}

async fn save_breaker(app: &App, failures: u32) {
    let v = json!({"tripped": failures > 0, "timestamp": chrono::Utc::now().timestamp_millis(), "failures": failures});
    if let Err(e) = app.store.save(BREAKER_FILE, &v).await {
        tracing::warn!("Coupe-circuit non enregistré : {e}");
    }
}

async fn session(app: &Arc<App>, token: &str) -> End {
    let mut shard = Shard::new(ShardId::ONE, token.to_string(), intents());
    let mut errors = 0;
    loop {
        let item = tokio::select! {
            item = shard.next() => item,
            () = app.gateway.reset.notified() => return End::Reset,
        };
        match item {
            Some(Ok(Message::Text(raw))) => {
                errors = 0;
                match serde_json::from_str::<Value>(&raw) {
                    Ok(mut event) if event["op"] == 0 => {
                        let data = event["d"].take();
                        dispatch(app, event["t"].as_str().unwrap_or_default(), data);
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!("Événement illisible : {e}"),
                }
            }
            Some(Ok(Message::Close(frame))) => {
                let code = frame.as_ref().map(|f| f.code);
                tracing::warn!("Passerelle déconnectée (code {code:?})");
                if shard.state() == ShardState::FatallyClosed {
                    return if code == Some(4004) {
                        End::TokenInvalid
                    } else {
                        End::Failed(format!("fermeture définitive, code {code:?}"))
                    };
                }
            }
            Some(Err(e)) => {
                errors += 1;
                tracing::warn!("Erreur de passerelle : {e}");
                if errors >= 5 {
                    return End::Failed(e.to_string());
                }
            }
            None => return End::Failed("flux terminé".into()),
        }
    }
}

fn dispatch(app: &Arc<App>, kind: &str, data: Value) {
    match kind {
        "READY" => {
            {
                let mut s = app.gateway.lock();
                s.ready_since = Some(Instant::now());
                s.last_error = None;
                s.guild_order = data["guilds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|g| g["id"].as_str().map(str::to_string))
                    .collect();
                s.user = Some(data["user"].clone());
            }
            tracing::info!("Connecté à Discord : {}", data["user"]["username"].as_str().unwrap_or("?"));
            let app = app.clone();
            tokio::spawn(async move { save_status(&app).await });
        }
        "GUILD_CREATE" => {
            let Some(id) = data["id"].as_str() else { return };
            let mut s = app.gateway.lock();
            if !s.guild_order.iter().any(|g| g == id) {
                s.guild_order.push(id.to_string());
            }
            if let Some(n) = data["member_count"].as_i64() {
                s.member_counts.insert(id.to_string(), n);
            }
        }
        // `unavailable` = panne temporaire : le bot est toujours membre du serveur.
        "GUILD_DELETE" if data["unavailable"] != true => {
            let Some(id) = data["id"].as_str() else { return };
            let mut s = app.gateway.lock();
            s.guild_order.retain(|g| g != id);
            s.member_counts.remove(id);
        }
        "GUILD_MEMBER_ADD" | "GUILD_MEMBER_REMOVE" => {
            let delta = if kind.ends_with("ADD") { 1 } else { -1 };
            if let Some(id) = data["guild_id"].as_str()
                && let Some(n) = app.gateway.lock().member_counts.get_mut(id)
            {
                *n += delta;
            }
        }
        "INTERACTION_CREATE" => {
            let app = app.clone();
            tokio::spawn(async move { crate::interactions::handle(app, data).await });
        }
        _ => {}
    }
}

/// `discord-status.json`, lu par des outils externes : mêmes champs que la version Node.
async fn save_status(app: &App) {
    let status = {
        let s = app.gateway.lock();
        let ready = s.ready_since.is_some();
        json!({
            "isConnected": ready,
            "clientReady": ready,
            "lastError": s.last_error,
            "username": s.user.as_ref().map(|u| {
                let name = u["username"].as_str().unwrap_or_default();
                match u["discriminator"].as_str() {
                    Some(d) if d != "0" => format!("{name}#{d}"),
                    _ => name.to_string(),
                }
            }),
            "guilds": s.guild_order.len(),
            "uptime": s.ready_since.map_or(0, |t| t.elapsed().as_millis() as u64),
            "lastUpdate": chrono::Utc::now().timestamp_millis(),
            "lastUpdateIso": js::iso_now(),
        })
    };
    let path = app.config.home.join("discord-status.json");
    if let Err(e) = tokio::fs::write(&path, format!("{status:#}")).await {
        tracing::warn!("Statut non enregistré : {e}");
    }
}
