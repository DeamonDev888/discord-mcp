//! Assemblage du serveur MCP avec `litemcp`.

use crate::{App, Config, schema::ContractSchema, tools};
use litemcp::{
    Gateway,
    prelude::ServerBuilder,
    protocol::{CallToolResult, ContentBlock},
};
use serde_json::Value;
use std::{io, sync::Arc, time::Duration};
use tokio::runtime::Handle;

/// Nom annoncé : inchangé pour ne pas casser les clients configurés.
pub const NAME: &str = "discord-mcp-server";

/// Outils tels que publiés par la version Node (capture de `tools/list`).
pub fn contract() -> Vec<Value> {
    serde_json::from_str(include_str!("../contract/tools.json")).expect("contract/tools.json est valide")
}

/// `litemcp` est synchrone : chaque appel bloque son propre thread sur le runtime `rt`.
pub fn builder(app: &Arc<App>, rt: &Handle) -> ServerBuilder {
    let mut server = ServerBuilder::new(NAME, env!("CARGO_PKG_VERSION"))
        // Les clients MCP actuels ouvrent par `initialize`.
        .legacy(true)
        .route(&app.config.endpoint)
        // Les envois de fichiers dépassent facilement les 30 s par défaut.
        .tool_timeout(Duration::from_secs(120));
    for mut tool in contract() {
        let name = tool["name"].as_str().expect("outil nommé").to_string();
        let description = tool["description"].as_str().unwrap_or_default().to_string();
        let schema = ContractSchema::new(tool["inputSchema"].take());
        let (app, rt, id) = (app.clone(), rt.clone(), name.clone());
        server = server.tool_result_typed(&name, &description, schema, move |args| {
            Ok(match rt.block_on(tools::call(&app, &id, args.clone())) {
                Ok(text) => CallToolResult::from_content([ContentBlock::text(text)]),
                Err(e) => {
                    tracing::error!("[{id}] {e}");
                    let mut result = CallToolResult::from_content([ContentBlock::text(format!(
                        "Tool '{id}' execution failed: {e}"
                    ))]);
                    result.is_error = Some(true);
                    result
                }
            })
        });
    }
    server
}

/// Adresses d'écoute : `localhost` couvre IPv4 et IPv6 (Node n'ouvrait que l'une des deux).
fn addresses(config: &Config) -> Vec<String> {
    let port = config.port;
    match config.host.as_str() {
        "localhost" => vec![format!("127.0.0.1:{port}"), format!("[::1]:{port}")],
        h if h.contains(':') && !h.starts_with('[') => vec![format!("[{h}]:{port}")],
        h => vec![format!("{h}:{port}")],
    }
}

/// Écoute et sert jusqu'à l'arrêt du processus.
pub fn serve(app: &Arc<App>, rt: &Handle) -> io::Result<()> {
    let gateway = Gateway::shared(builder(app, rt));
    let mut threads = Vec::new();
    for (i, addr) in addresses(&app.config).iter().enumerate() {
        match gateway.bind(addr) {
            Ok(bound) => {
                tracing::info!("MCP sur http://{addr}{} ({} outils)", app.config.endpoint, gateway.tool_count());
                threads.push(std::thread::spawn(move || bound.serve()));
            }
            // IPv6 peut être désactivé sur la machine : seule la première adresse est obligatoire.
            Err(e) if i > 0 => tracing::warn!("Écoute impossible sur {addr} : {e}"),
            Err(e) => return Err(io::Error::new(e.kind(), format!("écoute impossible sur {addr} : {e}"))),
        }
    }
    for t in threads {
        t.join().map_err(|_| io::Error::other("un thread d'écoute s'est arrêté"))??;
    }
    Ok(())
}
