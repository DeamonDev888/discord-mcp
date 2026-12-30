//! Client REST Discord minimal : JSON brut, limites de débit et erreurs façon discord.js.

use crate::{Error, Result};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Method, StatusCode, header, multipart};
use serde_json::Value;
use std::{fmt::Write as _, time::Duration};
use tokio::time::sleep;

const MAX_ATTEMPTS: u32 = 5;
/// Au-delà, mieux vaut rendre une erreur claire que bloquer l'appel MCP.
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct FilePart {
    pub name: String,
    pub bytes: Vec<u8>,
}

pub struct Rest {
    http: reqwest::Client,
    base: String,
    auth: Option<header::HeaderValue>,
}

impl Rest {
    pub fn new(base: &str, token: Option<&str>) -> Result<Self> {
        let auth = match token {
            Some(t) => {
                let mut v = header::HeaderValue::from_str(&format!("Bot {t}"))
                    .map_err(|_| "Token Discord non configuré ou invalide")?;
                v.set_sensitive(true);
                Some(v)
            }
            None => None,
        };
        let http = reqwest::Client::builder()
            .user_agent(concat!("DiscordBot (https://discord.com, ", env!("CARGO_PKG_VERSION"), ")"))
            .timeout(Duration::from_secs(90))
            .connect_timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self { http, base: base.trim_end_matches('/').to_string(), auth })
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        self.send(Method::GET, path, None, None, &[]).await
    }
    pub async fn post(&self, path: &str, body: &Value, reason: Option<&str>) -> Result<Value> {
        self.send(Method::POST, path, Some(body), reason, &[]).await
    }
    pub async fn patch(&self, path: &str, body: &Value, reason: Option<&str>) -> Result<Value> {
        self.send(Method::PATCH, path, Some(body), reason, &[]).await
    }
    pub async fn put(&self, path: &str, body: Option<&Value>, reason: Option<&str>) -> Result<Value> {
        self.send(Method::PUT, path, body, reason, &[]).await
    }
    pub async fn delete(&self, path: &str, reason: Option<&str>) -> Result<Value> {
        self.send(Method::DELETE, path, None, reason, &[]).await
    }

    /// Requête générale. `path` commence par `/`. Avec des fichiers, `body` devient `payload_json`.
    /// Une réponse vide (204) rend `Value::Null`.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        reason: Option<&str>,
        files: &[FilePart],
    ) -> Result<Value> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let mut req = self.http.request(method.clone(), format!("{}{path}", self.base));
            if let Some(auth) = &self.auth {
                req = req.header(header::AUTHORIZATION, auth.clone());
            }
            if let Some(r) = reason.filter(|r| !r.is_empty()) {
                req = req.header("X-Audit-Log-Reason", utf8_percent_encode(r, NON_ALPHANUMERIC).to_string());
            }
            if !files.is_empty() {
                let mut form = multipart::Form::new();
                if let Some(b) = body {
                    form = form.text("payload_json", b.to_string());
                }
                for (i, f) in files.iter().enumerate() {
                    let part = multipart::Part::bytes(f.bytes.clone()).file_name(f.name.clone());
                    form = form.part(format!("files[{i}]"), part);
                }
                req = req.multipart(form);
            } else if let Some(b) = body {
                req = req.json(b);
            }

            let res = req.send().await?;
            let status = res.status();
            if status == StatusCode::TOO_MANY_REQUESTS && attempt < MAX_ATTEMPTS {
                let header_wait = res
                    .headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok()?.parse::<f64>().ok());
                let json: Value = res.json().await.unwrap_or(Value::Null);
                let secs = json["retry_after"].as_f64().or(header_wait).unwrap_or(1.0).clamp(0.0, 86_400.0);
                let wait = Duration::from_secs_f64(secs);
                if wait > MAX_RATE_LIMIT_WAIT {
                    return Err(Error {
                        message: format!("Limite de débit Discord : réessayez dans {}s", secs.ceil()),
                        status: Some(429),
                        code: None,
                    });
                }
                tracing::warn!("Limite de débit Discord, attente de {secs}s");
                sleep(wait).await;
                continue;
            }
            // Un POST rejoué après un 5xx pourrait doubler un message.
            if status.is_server_error() && method != Method::POST && attempt < 3 {
                sleep(Duration::from_millis(500 * u64::from(attempt))).await;
                continue;
            }
            let bytes = res.bytes().await?;
            if status.is_success() {
                return if bytes.is_empty() { Ok(Value::Null) } else { Ok(serde_json::from_slice(&bytes)?) };
            }
            let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            return Err(Error {
                message: error_message(&json, status),
                status: Some(status.as_u16()),
                code: json["code"].as_i64(),
            });
        }
    }

    /// Téléchargement d'une URL publique, **sans** l'en-tête d'autorisation du bot.
    pub async fn fetch(&self, url: &str) -> Result<reqwest::Response> {
        Ok(self.http.get(url).send().await?)
    }
}

/// Même texte que `DiscordAPIError.message` : message puis détails aplatis.
fn error_message(json: &Value, status: StatusCode) -> String {
    let mut details = String::new();
    flatten(&json["errors"], "", &mut details);
    match (json["message"].as_str().filter(|m| !m.is_empty()), details.is_empty()) {
        (Some(m), true) => m.to_string(),
        (Some(m), false) => format!("{m}\n{details}"),
        (None, false) => details,
        (None, true) => status.canonical_reason().unwrap_or("Unknown Error").to_string(),
    }
}

fn flatten(node: &Value, key: &str, out: &mut String) {
    let Some(map) = node.as_object() else { return };
    if let Some(msg) = map.get("message").and_then(Value::as_str) {
        if !out.is_empty() {
            out.push('\n');
        }
        let code = map.get("code").and_then(Value::as_str).unwrap_or_default();
        let _ = if key.is_empty() { write!(out, "{code}: {msg}") } else { write!(out, "{key}[{code}]: {msg}") };
        return;
    }
    for (k, v) in map {
        if k == "_errors" {
            v.as_array().into_iter().flatten().for_each(|e| flatten(e, key, out));
            continue;
        }
        let next = if key.is_empty() {
            k.clone()
        } else if k.parse::<u32>().is_ok() {
            format!("{key}[{k}]")
        } else {
            format!("{key}.{k}")
        };
        flatten(v, &next, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn erreurs_facon_discordjs() {
        let e = json!({"code": 50035, "message": "Invalid Form Body", "errors": {
            "embeds": {"0": {"title": {"_errors": [{"code": "BASE_TYPE_MAX_LENGTH", "message": "Trop long."}]}}}}});
        assert_eq!(
            error_message(&e, StatusCode::BAD_REQUEST),
            "Invalid Form Body\nembeds[0].title[BASE_TYPE_MAX_LENGTH]: Trop long."
        );
        assert_eq!(error_message(&Value::Null, StatusCode::BAD_GATEWAY), "Bad Gateway");
    }
}
