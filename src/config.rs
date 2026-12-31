use std::{env, fmt, path::PathBuf};

const DEFAULT_SENTINEL: &str = "1460428956518846466";

#[derive(Clone)]
pub struct Config {
    /// `None` si absent ou laissé à la valeur d'exemple.
    pub token: Option<String>,
    pub admin_user_id: Option<String>,
    pub sentinel_channel_id: String,
    pub host: String,
    pub port: u16,
    pub endpoint: String,
    pub home: PathBuf,
    pub gateway: bool,
    /// Liens de posts X envoyés en fixupx.com, dont Discord affiche l'aperçu. `FIXUP_X_LINKS`, actif par défaut.
    pub fixup_x_links: bool,
    pub api_base: String,
}

/// `Debug` manuel : le jeton ne doit jamais atteindre un journal.
impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("token", &self.token.as_ref().map(|_| "[CONFIDENTIEL]"))
            .field("host", &self.host)
            .field("port", &self.port)
            .field("endpoint", &self.endpoint)
            .field("home", &self.home)
            .field("gateway", &self.gateway)
            .finish_non_exhaustive()
    }
}

fn var(name: &str) -> Option<String> {
    env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

impl Config {
    /// Lit l'environnement (après chargement éventuel d'un `.env` par `main`).
    pub fn from_env() -> crate::Result<Self> {
        let port = var("FASTMCP_PORT").unwrap_or_else(|| "3141".into());
        Ok(Self {
            token: var("DISCORD_BOT_TOKEN")
                .or_else(|| var("DISCORD_TOKEN"))
                .filter(|t| t != "YOUR_BOT_TOKEN"),
            admin_user_id: var("ADMIN_USER_ID"),
            sentinel_channel_id: var("SENTINEL_CHANNEL_ID").unwrap_or_else(|| DEFAULT_SENTINEL.into()),
            host: var("FASTMCP_HOST").unwrap_or_else(|| "localhost".into()),
            port: port.parse().map_err(|_| format!("FASTMCP_PORT invalide : {port}"))?,
            endpoint: var("FASTMCP_ENDPOINT").unwrap_or_else(|| "/mcp".into()),
            home: match var("DISCORD_MCP_HOME") {
                Some(dir) => PathBuf::from(dir),
                None => env::current_dir()?,
            },
            gateway: var("DISCORD_GATEWAY").is_none_or(|v| !matches!(v.to_lowercase().as_str(), "off" | "0" | "false")),
            fixup_x_links: var("FIXUP_X_LINKS").is_none_or(|v| !matches!(v.to_lowercase().as_str(), "off" | "0" | "false")),
            api_base: var("DISCORD_API_BASE").unwrap_or_else(|| "https://discord.com/api/v10".into()),
        })
    }
}
