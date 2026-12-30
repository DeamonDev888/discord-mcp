//! État partagé et accès Discord de haut niveau.

use crate::{
    Config, Error, Result,
    discord::{FilePart, Rest, gateway::GatewayState},
    store::Store,
};
use reqwest::Method;
use serde_json::Value;
use std::sync::Arc;

pub struct App {
    pub config: Config,
    pub rest: Rest,
    pub store: Store,
    pub gateway: GatewayState,
}

/// Refuse tout identifiant non numérique avant qu'il n'entre dans un chemin d'API.
pub fn snowflake(id: &str) -> Result<&str> {
    if (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()) {
        Ok(id)
    } else {
        Err(format!("Invalid Form Body\nid[NUMBER_TYPE_COERCE]: Value \"{id}\" is not snowflake.").into())
    }
}

impl App {
    pub fn new(config: Config) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            rest: Rest::new(&config.api_base, config.token.as_deref())?,
            store: Store::new(config.home.join("data")),
            gateway: GatewayState::default(),
            config,
        }))
    }

    /// À appeler avant toute action Discord : jeton présent et non rejeté.
    pub fn ensure_connected(&self) -> Result<()> {
        if self.config.token.is_none() {
            return Err("Token Discord non configuré ou invalide".into());
        }
        if self.gateway.token_invalid() {
            return Err("TokenInvalid: Discord token is flagged as invalid. Use gestion_serveur (reinitialiser) to retry.".into());
        }
        Ok(())
    }

    /// `guilds.cache.first()` : premier serveur annoncé par la passerelle, sinon par REST.
    pub async fn first_guild_id(&self) -> Result<Option<String>> {
        if let Some(id) = self.gateway.first_guild() {
            return Ok(Some(id));
        }
        let guilds = self.rest.get("/users/@me/guilds?limit=1").await?;
        Ok(guilds[0]["id"].as_str().map(str::to_string))
    }

    pub async fn channel(&self, id: &str) -> Result<Value> {
        self.rest.get(&format!("/channels/{}", snowflake(id)?)).await
    }

    pub async fn message(&self, channel: &str, id: &str) -> Result<Value> {
        self.rest.get(&format!("/channels/{}/messages/{}", snowflake(channel)?, snowflake(id)?)).await
    }

    pub async fn send_message(&self, channel: &str, payload: &Value, files: &[FilePart]) -> Result<Value> {
        let path = format!("/channels/{}/messages", snowflake(channel)?);
        self.rest.send(Method::POST, &path, Some(payload), None, files).await
    }

    pub async fn edit_message(&self, channel: &str, id: &str, payload: &Value, files: &[FilePart]) -> Result<Value> {
        let path = format!("/channels/{}/messages/{}", snowflake(channel)?, snowflake(id)?);
        self.rest.send(Method::PATCH, &path, Some(payload), None, files).await
    }

    pub async fn delete_message(&self, channel: &str, id: &str, reason: Option<&str>) -> Result<()> {
        let path = format!("/channels/{}/messages/{}", snowflake(channel)?, snowflake(id)?);
        self.rest.delete(&path, reason).await.map(drop)
    }
}

/// Un canal dans lequel on peut écrire (`'send' in channel`) : ni catégorie, ni forum.
pub fn is_sendable(channel: &Value) -> bool {
    use crate::discord::channel_type::{CATEGORY, FORUM, MEDIA};
    channel["type"].as_u64().is_some_and(|t| ![CATEGORY, FORUM, MEDIA, 14].contains(&t))
}

impl Error {
    /// La ressource n'existe pas (HTTP 404).
    pub fn is_not_found(&self) -> bool {
        self.status == Some(404)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiants() {
        assert!(snowflake("1460428956518846466").is_ok());
        for bad in ["", "1/../../users/@me", "abc", "1?x=1"] {
            assert!(snowflake(bad).is_err(), "{bad}");
        }
    }
}
