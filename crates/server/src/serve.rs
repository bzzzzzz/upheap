//! Serving the app on one listener, plain or TLS, so a slow or idle client can't use up the process.
//!
//! Without limits a client can open thousands of connections and send nothing, or a byte a minute, and each one holds
//! a file descriptor and a task until the process runs out of descriptors, stops accepting and fails its readiness
//! probe. The request timeout starts only once a request is routed, so it doesn't help. This module closes a
//! connection that is too slow to send a request's headers, to send a first request at all, or to finish a TLS
//! handshake; it pings HTTP/2 clients and closes the ones that don't answer; and it caps the connections open at once.
//!
//! Past the cap a connection is closed at once instead of waiting for a free place: a queued connection would still
//! hold a descriptor and a task, which is what the cap protects. A refusal is logged at `debug`, because under a flood
//! a louder level would write a line per attempt.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum_server::accept::Accept;
use axum_server::tls_rustls::RustlsConfig;
use axum_server::{Address, Handle, Server};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// How often an HTTP/2 connection is pinged.
const PING_EVERY: Duration = Duration::from_secs(20);
/// How long a ping may go unanswered before the connection is closed.
const PING_ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// Serves `app` on `listener` until `shutdown` resolves, then stops accepting and waits for in-flight requests. It
/// serves HTTPS when `tls` is given and plain HTTP otherwise; the listener must be nonblocking.
///
/// A connection that hasn't sent a request's headers, or a first request, within `client_timeout` is closed, and so
/// is an idle one between requests. At most `max_connections` are served at once, counted from accept; one past that
/// is closed at once.
pub async fn serve(
    listener: std::net::TcpListener,
    tls: Option<RustlsConfig>,
    app: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
    client_timeout: Duration,
    max_connections: usize,
) -> std::io::Result<()> {
    let handle = Handle::new();
    let signalled = handle.clone();
    tokio::spawn(async move {
        shutdown.await;
        signalled.graceful_shutdown(None);
    });
    let permits = Arc::new(Semaphore::new(max_connections));
    match tls {
        Some(config) => {
            let server = axum_server::from_tcp_rustls(listener, config)?;
            limit_slow_clients(server, client_timeout)
                .handle(handle)
                .map(|acceptor| Capped {
                    inner: acceptor,
                    permits,
                })
                .serve(app.into_make_service())
                .await
        }
        None => {
            let server = axum_server::from_tcp(listener)?;
            limit_slow_clients(server, client_timeout)
                .handle(handle)
                .map(|acceptor| Capped {
                    inner: acceptor,
                    permits,
                })
                .serve(app.into_make_service())
                .await
        }
    }
}

/// Sets the first-request and header-read timeouts and the HTTP/2 pings on `server`. The builder already has a timer.
fn limit_slow_clients<A: Address, Acc>(mut server: Server<A, Acc>, client_timeout: Duration) -> Server<A, Acc> {
    let builder = server.http_builder();
    builder.http1().header_read_timeout(client_timeout);
    builder
        .http2()
        .keep_alive_interval(Some(PING_EVERY))
        .keep_alive_timeout(PING_ANSWER_WITHIN);
    server.first_request_timeout(client_timeout)
}

/// An acceptor that refuses a connection when `permits` has none left, and otherwise ties a permit to the
/// connection's stream.
#[derive(Clone)]
struct Capped<A> {
    inner: A,
    permits: Arc<Semaphore>,
}

impl<A, I, S> Accept<I, S> for Capped<A>
where
    A: Accept<I, S> + Clone + Send + 'static,
    A::Future: Send,
    I: Send + 'static,
    S: Send + 'static,
    A::Stream: Send,
    A::Service: Send,
{
    type Stream = Permitted<A::Stream>;
    type Service = A::Service;
    type Future = Pin<Box<dyn Future<Output = io::Result<(Self::Stream, Self::Service)>> + Send>>;

    fn accept(&self, stream: I, service: S) -> Self::Future {
        let permit = Arc::clone(&self.permits).try_acquire_owned();
        let accepted = permit.is_ok().then(|| self.inner.accept(stream, service));
        Box::pin(async move {
            let (Ok(permit), Some(accepted)) = (permit, accepted) else {
                tracing::debug!("refused a connection: the connection limit is reached");
                return Err(io::Error::other("the connection limit is reached"));
            };
            let (stream, service) = accepted.await?;
            Ok((
                Permitted {
                    inner: stream,
                    _permit: permit,
                },
                service,
            ))
        })
    }
}

/// A stream that holds a connection's permit, so the permit is released when hyper drops the stream.
struct Permitted<S> {
    inner: S,
    _permit: OwnedSemaphorePermit,
}

impl<S: AsyncRead + Unpin> AsyncRead for Permitted<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Permitted<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Arc;

    use googletest::prelude::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio::sync::oneshot;
    use tokio_rustls::TlsConnector;
    use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, pem::PemObject};
    use tokio_rustls::rustls::{ClientConfig, RootCertStore};

    use super::*;
    use crate::tls::test_pair::pair;

    /// The longest any test waits for a close or a response, so a regression fails instead of hanging.
    const BOUND: Duration = Duration::from_secs(3);
    const HEALTHZ: &str = "GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";

    type Running = (SocketAddr, oneshot::Sender<()>, tokio::task::JoinHandle<io::Result<()>>);

    /// A server with one route on a free port; `stop` ends it.
    async fn start(
        tls: Option<RustlsConfig>,
        client_timeout: Duration,
        max_connections: usize,
    ) -> anyhow::Result<Running> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = Router::new().route("/healthz", axum::routing::get(|| async { "ok" }));
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(serve(
            listener.into_std()?,
            tls,
            app,
            async {
                stopped.await.ok();
            },
            client_timeout,
            max_connections,
        ));
        Ok((addr, stop, task))
    }

    /// Reads from `stream` until it is closed, which is `Ok(0)` or an error such as a reset. Bytes before that, such as
    /// a `408`, are dropped.
    async fn read_until_closed(stream: &mut (impl AsyncReadExt + Unpin)) -> anyhow::Result<()> {
        let mut buf = [0u8; 1024];
        tokio::time::timeout(BOUND, async {
            loop {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        })
        .await?;
        Ok(())
    }

    /// Reads the whole response from `stream`, as text.
    async fn read_response(stream: &mut TcpStream) -> anyhow::Result<String> {
        let mut bytes = Vec::new();
        tokio::time::timeout(BOUND, stream.read_to_end(&mut bytes)).await??;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn plain_closes_a_half_sent_request() -> anyhow::Result<()> {
        // Arrange
        let (addr, _stop, _task) = start(None, Duration::from_millis(200), 512).await?;
        let mut client = TcpStream::connect(addr).await?;
        client.write_all(b"GET / HT").await?;

        // Act
        let closed = read_until_closed(&mut client).await;

        // Assert
        assert_that!(closed, ok(anything()));
        Ok(())
    }

    #[tokio::test]
    async fn tls_closes_a_half_sent_request() -> anyhow::Result<()> {
        // Arrange
        let a = pair()?;
        let config = RustlsConfig::from_pem(a.cert.clone().into_bytes(), a.key.into_bytes()).await?;
        let (addr, _stop, _task) = start(Some(config), Duration::from_millis(200), 512).await?;
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(a.cert.as_bytes())?)?;
        let client_config =
            ClientConfig::builder_with_provider(Arc::new(tokio_rustls::rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()?
                .with_root_certificates(roots)
                .with_no_client_auth();
        let tcp = TcpStream::connect(addr).await?;
        let mut client = TlsConnector::from(Arc::new(client_config))
            .connect(ServerName::try_from("localhost")?, tcp)
            .await?;
        client.write_all(b"GET / HT").await?;

        // Act
        let closed = read_until_closed(&mut client).await;

        // Assert
        assert_that!(closed, ok(anything()));
        Ok(())
    }

    #[tokio::test]
    async fn refuses_connections_past_the_cap_and_serves_the_others() -> anyhow::Result<()> {
        // Arrange
        let (addr, _stop, _task) = start(None, Duration::from_secs(5), 1).await?;
        let mut a = TcpStream::connect(addr).await?;
        // The permit is taken when the server accepts, so let A be accepted before B arrives.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut b = TcpStream::connect(addr).await?;

        // Act
        let mut refused = Vec::new();
        tokio::time::timeout(BOUND, b.read_to_end(&mut refused)).await?.ok();
        a.write_all(HEALTHZ.as_bytes()).await?;
        let from_a = read_response(&mut a).await?;
        let mut from_c = String::new();
        for _ in 0..10 {
            let mut c = TcpStream::connect(addr).await?;
            c.write_all(HEALTHZ.as_bytes()).await?;
            from_c = read_response(&mut c).await?;
            if from_c.starts_with("HTTP/1.1 200") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // Assert
        assert_that!(refused, is_empty());
        assert_that!(from_a, starts_with("HTTP/1.1 200"));
        assert_that!(from_c, starts_with("HTTP/1.1 200"));
        Ok(())
    }

    #[tokio::test]
    async fn serve_returns_once_shutdown_resolves() -> anyhow::Result<()> {
        // Arrange
        let (_addr, stop, task) = start(None, Duration::from_secs(10), 512).await?;

        // Act
        stop.send(()).ok();
        let result = task.await?;

        // Assert
        assert_that!(result, ok(()));
        Ok(())
    }
}
