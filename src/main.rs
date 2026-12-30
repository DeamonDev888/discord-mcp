use discord_mcp::{App, Config, discord::gateway, server, tools};
use std::{path::PathBuf, process::ExitCode};
use tracing_appender::rolling::{Builder, Rotation};
use tracing_subscriber::{EnvFilter, Layer, layer::SubscriberExt as _, util::SubscriberInitExt as _};

type AnyError = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Erreur fatale : {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), AnyError> {
    load_env()?;
    let config = Config::from_env()?;
    init_logs(&config)?;
    tracing::info!("Démarrage de {} {} : {config:?}", server::NAME, env!("CARGO_PKG_VERSION"));

    let rt = tokio::runtime::Runtime::new()?;
    let app = App::new(config)?;
    if app.config.gateway {
        rt.spawn(gateway::run(app.clone()));
    }
    rt.spawn(tools::background(app.clone()));
    rt.spawn(async {
        if tokio::signal::ctrl_c().await.is_ok() {
            tracing::info!("Arrêt demandé");
            std::process::exit(0);
        }
    });
    server::serve(&app, rt.handle())?;
    Ok(())
}

/// `--env-file CHEMIN`, sinon `.env` du dossier courant. L'environnement réel reste prioritaire.
fn load_env() -> Result<(), AnyError> {
    let mut args = std::env::args().skip(1);
    let mut file: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        if arg == "--env-file" {
            file = Some(args.next().ok_or("--env-file attend un chemin")?.into());
        } else if let Some(path) = arg.strip_prefix("--env-file=") {
            file = Some(path.into());
        } else {
            return Err(format!("option inconnue : {arg}\nUsage : discord-mcp [--env-file CHEMIN]").into());
        }
    }
    match file {
        Some(path) => load_env_file(&path)?,
        None if PathBuf::from(".env").exists() => load_env_file(&PathBuf::from(".env"))?,
        None => {}
    }
    Ok(())
}

/// Lecteur `.env` tolérant (BOM UTF-8, commentaires, valeurs non quotées façon `dotenv` Node).
/// Ne cite jamais le contenu d'une ligne dans les erreurs.
fn load_env_file(path: &std::path::Path) -> Result<(), AnyError> {
    let raw = std::fs::read_to_string(path)
        .map_err(|_| format!("fichier d'environnement illisible : {}", path.display()))?;
    let content = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let trimmed = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim_start();
        let Some((k, v)) = trimmed.split_once('=') else { continue };
        let key = k.trim();
        if key.is_empty() || std::env::var_os(key).is_some() {
            continue;
        }
        let mut val = v.trim();
        if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
            || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
        {
            val = &val[1..val.len() - 1];
        } else if let Some((before, _)) = val.split_once(" #") {
            val = before.trim_end();
        }
        // Sûr ici : exécuté avant la création du runtime Tokio et de tout thread secondaire.
        unsafe { std::env::set_var(key, val) };
    }
    Ok(())
}

fn init_logs(config: &Config) -> Result<(), AnyError> {
    let level = std::env::var("LOG_LEVEL").unwrap_or_else(|_| "info".into());
    let filter = || EnvFilter::try_new(format!("warn,discord_mcp={level}")).unwrap_or_else(|_| EnvFilter::new("info"));
    let file = Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix("nexus-discord")
        .filename_suffix("log")
        .max_log_files(30)
        .build(config.home.join("logs"))?;
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr).with_filter(filter()))
        .with(tracing_subscriber::fmt::layer().with_ansi(false).with_writer(std::sync::Mutex::new(file)).with_filter(filter()))
        .init();
    Ok(())
}
