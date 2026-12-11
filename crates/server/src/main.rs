//! The upheap server: one binary serving the API and the web app on one port.
//!
//! `upheap-server` runs the server. `upheap-server --version` (or `-V`) prints `upheap-server <version>` and exits.
//! `upheap-server openapi` prints the OpenAPI document and exits.
//! `upheap-server user reset-link <username or email>` makes a password reset link ([`user_command`]).
//! `upheap-server team make-admin <team slug> <username>` makes a member an admin ([`team_command`]).
//! `upheap-server document remove-unused-images [--apply]` lists, and removes, document images no version names
//! ([`document_command`]).
//! `upheap-server mail test <address>` sends a test mail ([`mail_command`]).

mod assets;
mod config;
mod database;
mod document_command;
mod mail_command;
mod serve;
mod team_command;
mod terminal;
mod tls;
mod user_command;

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use anyhow::Context;
use api::{AppState, CookieSettings};
use config::{Config, LogFormat};
use service::group_teams::{GroupTeams, resolve_group_teams};
use service::{Services, Settings, SystemClock};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::writer::BoxMakeWriter;

/// mimalloc instead of the system allocator. The Docker image links against musl, whose allocator serialises
/// threads on a lock and makes a busy multi-threaded server markedly slower.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// How long a new connection has to send its first request, or finish a TLS handshake, before it is closed.
const FIRST_REQUEST_TIMEOUT: StdDuration = StdDuration::from_secs(10);
/// How long a graceful close waits for open requests. As long as the API's request timeout, so a request in flight
/// finishes.
const DRAIN_WITHIN: StdDuration = StdDuration::from_secs(30);

#[tokio::main]
async fn main() -> anyhow::Result<ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version" | "-V") => {
            println!("upheap-server {}", env!("CARGO_PKG_VERSION"));
            return Ok(ExitCode::SUCCESS);
        }
        Some("openapi") => {
            println!("{}", serde_json::to_string_pretty(&api::openapi())?);
            return Ok(ExitCode::SUCCESS);
        }
        Some("user") => return Ok(user_command::run(&args[1..]).await),
        Some("mail") => return Ok(mail_command::run(&args[1..]).await),
        Some("document") => return Ok(document_command::run(&args[1..]).await),
        Some("team") => return Ok(team_command::run(&args[1..]).await),
        _ => {}
    }

    let config = Config::from_env().context("invalid configuration")?;
    init_tracing(config.log_format, "info", BoxMakeWriter::new(std::io::stdout));
    for warning in config.warnings() {
        tracing::warn!("{warning}");
    }
    if let Err(err) = run(config).await {
        tracing::error!(error = format!("{err:#}"), "server stopped");
        return Err(err);
    }
    Ok(ExitCode::SUCCESS)
}

/// The use cases with the deployment settings from `config`, on `db`. `group_teams` is the configured map once
/// resolved: the commands that never sign anyone in pass none.
fn build_services(config: &Config, group_teams: GroupTeams, db: store::DatabaseConnection) -> Services {
    let services = Services::new(
        db,
        Arc::new(SystemClock),
        Settings {
            allow_registration: config.allow_registration,
            password_sign_in: config.password_sign_in,
            session_ttl: domain::Duration::from_days(i64::from(config.session_ttl_days)),
            sign_in_limit: domain::sign_in::SignInLimit::DEFAULT,
            oidc: config.oidc.clone(),
            proxy_auth: config.proxy_auth.clone(),
            group_teams,
            scim: config.scim.clone(),
            tick: config.tick.clone(),
            jira: config.jira.as_ref().map(|jira| jira.settings.clone()),
            operator_contact: config.operator_contact.clone(),
            base_url: config.base_url.clone(),
            documents: service::DocumentLimits {
                image_max_bytes: config.document_image_max_bytes,
                max_images: config.document_max_images,
                item_max_images: config.item_max_images,
                item_images_max_bytes: config.item_images_max_bytes,
            },
            password_hash_limit: config.password_hash_limit,
        },
    );
    match &config.mail {
        Some(mailer) => services.with_mail(Arc::clone(mailer), config.base_url.clone()),
        None => services,
    }
}

async fn run(config: Config) -> anyhow::Result<()> {
    // Before the database, so a bad certificate or key fails fast.
    let tls = match config.tls.clone() {
        Some(files) => Some((tls::load(&files).await?, files)),
        None => None,
    };
    let db = database::connect(
        &config.database_url,
        config.database_max_connections,
        config.database_connect_deadline,
        database::Backoff::STARTUP,
    )
    .await
    .context("can't connect to the database")?;
    store::run_migrations(&db).await.context("migrations failed")?;

    let group_teams = resolve_group_teams(&db, &config.group_teams)
        .await
        .context("UPHEAP_OIDC_GROUP_TEAMS can't be used")?;
    let services = build_services(&config, group_teams, db);
    services
        .end_local_sign_ins()
        .await
        .context("can't end local sign-ins")?;
    services
        .cap_provider_personal_tokens()
        .await
        .context("can't cap provider personal tokens")?;
    let cookies = CookieSettings {
        secure: config.https(),
        max_age: StdDuration::from_secs(u64::from(config.session_ttl_days) * 24 * 60 * 60),
    };
    if let Some(interval) = config.tick_interval {
        spawn_tick(services.clone(), interval);
    }
    let app = assets::app(api::router(AppState { services, cookies }), config.https());

    let listener = TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("can't listen on {}", config.bind_addr))?;
    let mail = config.mail.as_ref().map_or("off", |mailer| mailer.describe());
    if config.proxy_auth.is_some() && !config::is_private_bind(&config.bind_addr) {
        tracing::warn!(
            addr = %config.bind_addr,
            "the sign-on proxy's header can be trusted only when every request comes through the proxy"
        );
    }
    tracing::info!(addr = %config.bind_addr, base_url = %config.base_url, tls = tls.is_some(), mail, "listening");
    let tls_config = match tls {
        Some((tls_config, files)) => {
            tls::spawn_reload(tls_config.clone(), files);
            Some(tls_config)
        }
        None => None,
    };
    serve::serve(
        listener.into_std()?,
        tls_config,
        app,
        shutdown_signal(),
        serve::Limits {
            first_request: FIRST_REQUEST_TIMEOUT,
            idle: config.idle_timeout,
            drain: DRAIN_WITHIN,
            max_connections: config.max_connections,
        },
    )
    .await
    .context("server failed")?;
    tracing::info!("shut down cleanly");
    Ok(())
}

/// Runs the tick every `interval`, the first one an interval after startup, until the process ends. The tick logs
/// what each job did. A tick the endpoint is also serving doesn't double the work: each job's lease lets one run.
fn spawn_tick(services: Services, interval: StdDuration) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(interval).await;
            services.run_tick().await;
        }
    });
}

/// Starts logging to `writer` at `RUST_LOG`, or at `default_level` when it isn't set.
fn init_tracing(format: LogFormat, default_level: &str, writer: BoxMakeWriter) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));
    let builder = tracing_subscriber::fmt().with_env_filter(filter).with_writer(writer);
    match format {
        LogFormat::Json => builder.json().flatten_event(true).with_current_span(true).init(),
        LogFormat::Pretty => builder.init(),
    }
}

/// Resolves on SIGTERM or Ctrl-C. In-flight requests then drain before the server exits.
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::warn!(error = %err, "can't listen for Ctrl-C");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                tracing::warn!(error = %err, "can't listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutdown requested; draining in-flight requests");
}
