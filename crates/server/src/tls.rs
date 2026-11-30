//! Serving HTTPS from the server itself, for a proxy that won't forward to plain HTTP or a platform that mounts a
//! certificate and key into each instance (`TLS_CERT_FILE` and `TLS_KEY_FILE`).
//!
//! The pair is loaded once at startup, so a bad file stops the server before it connects to the database. A task
//! then reads both files again every [`RELOAD_EVERY`] and swaps the pair in place, so a renewed certificate is used
//! by new handshakes without a restart. A pair that fails to load (unreadable, half-written, not a matching pair)
//! is logged and the old one keeps serving; the next tick tries again, so one that stays broken warns every minute.
//!
//! A timer that reads the files, not a file watcher: a mounted secret is renewed by swapping a symlink, which a
//! watcher on the file itself misses, and a timer has no events to lose or debounce. The cost is one read of two
//! small files a minute. Rotating the certificate before the key leaves a pair that doesn't match for a moment: that
//! load fails, the old pair stays, and the next tick finds the matching one.

use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use axum::Router;
use axum_server::Handle;
use axum_server::tls_rustls::RustlsConfig;

/// How often the files are read again.
const RELOAD_EVERY: Duration = Duration::from_secs(60);

/// The PEM files `TLS_CERT_FILE` and `TLS_KEY_FILE` name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TlsFiles {
    /// The certificate chain, leaf first.
    pub cert: PathBuf,
    /// The private key, unencrypted.
    pub key: PathBuf,
}

/// Reads the pair. Fails when a file is missing or unreadable, isn't PEM, or the key doesn't match the certificate.
pub async fn load(files: &TlsFiles) -> anyhow::Result<RustlsConfig> {
    RustlsConfig::from_pem_file(&files.cert, &files.key)
        .await
        .with_context(|| {
            format!(
                "can't load the TLS certificate and key from {} and {}",
                files.cert.display(),
                files.key.display()
            )
        })
}

/// Reads the pair again and, when it loads, serves it from the next handshake on. When it doesn't, the old pair stays
/// and the failure is logged.
pub async fn reload(config: &RustlsConfig, files: &TlsFiles) {
    match config.reload_from_pem_file(&files.cert, &files.key).await {
        Ok(()) => tracing::debug!("reloaded the TLS certificate and key"),
        Err(error) => tracing::warn!(
            error = %error,
            cert = %files.cert.display(),
            key = %files.key.display(),
            "can't reload the TLS certificate and key; keeping the old pair"
        ),
    }
}

/// Reloads the pair every [`RELOAD_EVERY`], until the process ends.
pub fn spawn_reload(config: RustlsConfig, files: TlsFiles) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(RELOAD_EVERY).await;
            reload(&config, &files).await;
        }
    });
}

/// Serves `app` over HTTPS on `listener` until `shutdown` resolves, then stops accepting and waits for in-flight
/// requests, as `axum::serve` does. The listener must be nonblocking.
pub async fn serve(
    listener: std::net::TcpListener,
    config: RustlsConfig,
    app: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let handle = Handle::new();
    let signalled = handle.clone();
    tokio::spawn(async move {
        shutdown.await;
        signalled.graceful_shutdown(None);
    });
    axum_server::from_tcp_rustls(listener, config)?
        .handle(handle)
        .serve(app.into_make_service())
        .await
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use googletest::prelude::*;
    use tokio::sync::oneshot;

    use super::*;

    /// A self-signed certificate for `localhost`, as PEM.
    struct Pair {
        cert: String,
        key: String,
    }

    fn pair() -> anyhow::Result<Pair> {
        let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
        Ok(Pair {
            cert: generated.cert.pem(),
            key: generated.signing_key.serialize_pem(),
        })
    }

    /// Writes `pair` into `dir` and names the files.
    fn write(dir: &std::path::Path, pair: &Pair) -> anyhow::Result<TlsFiles> {
        let files = TlsFiles {
            cert: dir.join("cert.pem"),
            key: dir.join("key.pem"),
        };
        std::fs::write(&files.cert, &pair.cert)?;
        std::fs::write(&files.key, &pair.key)?;
        Ok(files)
    }

    /// A server with one route on a free port, serving `config`; `stop` ends it.
    async fn start(
        config: RustlsConfig,
    ) -> anyhow::Result<(
        SocketAddr,
        oneshot::Sender<()>,
        tokio::task::JoinHandle<std::io::Result<()>>,
    )> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = Router::new().route("/healthz", axum::routing::get(|| async { "ok" }));
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(serve(listener.into_std()?, config, app, async {
            stopped.await.ok();
        }));
        Ok((addr, stop, task))
    }

    /// The status of `GET /healthz` from a new client that trusts only `trusted`.
    async fn status(addr: SocketAddr, trusted: &str) -> anyhow::Result<reqwest::StatusCode> {
        let client = reqwest::Client::builder()
            .tls_built_in_root_certs(false)
            .add_root_certificate(reqwest::Certificate::from_pem(trusted.as_bytes())?)
            .resolve("localhost", addr)
            .build()?;
        let response = client
            .get(format!("https://localhost:{}/healthz", addr.port()))
            .send()
            .await?;
        Ok(response.status())
    }

    #[tokio::test]
    async fn serves_https_with_the_certificate() -> anyhow::Result<()> {
        // Arrange
        let a = pair()?;
        let dir = tempfile::tempdir()?;
        let config = load(&write(dir.path(), &a)?).await?;
        let (addr, _stop, _task) = start(config).await?;

        // Act
        let status = status(addr, &a.cert).await?;

        // Assert
        assert_that!(status, eq(reqwest::StatusCode::OK));
        Ok(())
    }

    #[tokio::test]
    async fn reload_serves_the_new_pair() -> anyhow::Result<()> {
        // Arrange
        let (a, b) = (pair()?, pair()?);
        let dir = tempfile::tempdir()?;
        let files = write(dir.path(), &a)?;
        let config = load(&files).await?;
        let (addr, _stop, _task) = start(config.clone()).await?;
        write(dir.path(), &b)?;

        // Act
        reload(&config, &files).await;

        // Assert
        assert_that!(status(addr, &b.cert).await?, eq(reqwest::StatusCode::OK));
        assert_that!(status(addr, &a.cert).await, err(anything()));
        Ok(())
    }

    #[tokio::test]
    async fn reload_keeps_the_old_pair_when_the_new_one_is_bad() -> anyhow::Result<()> {
        // Arrange
        let (a, b) = (pair()?, pair()?);
        let dir = tempfile::tempdir()?;
        let files = write(dir.path(), &a)?;
        let config = load(&files).await?;
        let (addr, _stop, _task) = start(config.clone()).await?;
        std::fs::write(&files.cert, &b.cert)?;

        // Act: B's certificate with A's key doesn't match.
        reload(&config, &files).await;
        std::fs::write(&files.key, "not a key")?;
        reload(&config, &files).await;

        // Assert
        assert_that!(status(addr, &a.cert).await?, eq(reqwest::StatusCode::OK));
        Ok(())
    }

    #[tokio::test]
    async fn load_names_the_file_it_cant_read() -> anyhow::Result<()> {
        // Arrange
        let a = pair()?;
        let dir = tempfile::tempdir()?;
        let files = write(dir.path(), &a)?;
        std::fs::remove_file(&files.key)?;

        // Act
        let error = load(&files).await.err();

        // Assert
        let message = error.map(|error| format!("{error:#}")).unwrap_or_default();
        assert_that!(message, contains_substring(files.key.display().to_string()));
        Ok(())
    }

    #[tokio::test]
    async fn serve_returns_once_shutdown_resolves() -> anyhow::Result<()> {
        // Arrange
        let a = pair()?;
        let dir = tempfile::tempdir()?;
        let config = load(&write(dir.path(), &a)?).await?;
        let (_addr, stop, task) = start(config).await?;

        // Act
        stop.send(()).ok();
        let result = task.await?;

        // Assert
        assert_that!(result, ok(()));
        Ok(())
    }
}
