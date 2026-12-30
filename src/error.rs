use std::fmt;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Erreur affichable telle quelle à l'utilisateur (équivalent de `error.message` en JS).
#[derive(Debug, Clone)]
pub struct Error {
    pub message: String,
    /// Statut HTTP de Discord, si l'erreur vient de l'API.
    pub status: Option<u16>,
    /// Code d'erreur JSON de Discord (ex. 10008 = Unknown Message).
    pub code: Option<i64>,
}

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), status: None, code: None }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(m: String) -> Self {
        Self::new(m)
    }
}
impl From<&str> for Error {
    fn from(m: &str) -> Self {
        Self::new(m)
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::new(e.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::new(e.to_string())
    }
}
impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        // Les URL de webhooks et d'interactions contiennent un jeton : jamais dans un message.
        Self::new(e.without_url().to_string())
    }
}
