//! Serving the app on one listener, plain or TLS, so a slow or idle client can't use up the process.
//!
//! Without limits a client can open thousands of connections and send nothing, or a byte a minute, and each one holds
//! a file descriptor and a task until the process runs out of descriptors, stops accepting and fails its readiness
//! probe. The request timeout starts only once a request is routed, so it doesn't help. This module closes a
//! connection that is too slow to send a first request or to finish a TLS handshake, and an idle HTTP/1 connection
//! after a much longer time; it pings HTTP/2 clients (TLS only: the
//! plain listener speaks HTTP/1 only) and closes the ones that don't answer; and it caps the connections open at once.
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
/// How long a shutdown waits for open connections before closing them. As long as the request timeout, so a request
/// in flight finishes, while a connection that is only idle, or trickling a next request, can't hold the shutdown for
/// the whole idle limit.
const DRAIN_WITHIN: Duration = Duration::from_secs(30);

/// The limits on a client: how long it may be slow, and how many may be connected.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How long a new connection has to send its first request's headers, which includes the protocol detection that
    /// comes before them. A TLS handshake has the same limit, counted before the first request's.
    pub first_request: Duration,
    /// How long an HTTP/1 connection may wait for its next request, or for the rest of a request's headers, before it
    /// is closed. Longer than any proxy keeps an idle upstream connection, or the proxy would race the close. So after
    /// its first request a slow client can hold a connection this long; the cap and a proxy bound that.
    pub idle: Duration,
    /// The most connections served at once, counted from accept; one past it is closed at once.
    pub max_connections: usize,
}

/// Serves `app` on `listener` until `shutdown` resolves, then stops accepting and waits for in-flight requests. It
/// serves HTTPS, HTTP/1 and HTTP/2, when `tls` is given, and plain HTTP/1 otherwise; the listener must be
/// nonblocking.
///
/// The `limits` say how long a connection may be slow, in its first request and between requests, and how many may be
/// open.
pub async fn serve(
    listener: std::net::TcpListener,
    tls: Option<RustlsConfig>,
    app: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
    limits: Limits,
) -> std::io::Result<()> {
    let handle = Handle::new();
    let signalled = handle.clone();
    tokio::spawn(async move {
        shutdown.await;
        signalled.graceful_shutdown(Some(DRAIN_WITHIN));
    });
    let permits = Arc::new(Semaphore::new(limits.max_connections));
    match tls {
        Some(config) => {
            let server = axum_server::from_tcp_rustls(listener, config)?;
            limit_slow_clients(server, limits)
                .handle(handle)
                .map(|acceptor| Capped {
                    inner: acceptor.handshake_timeout(limits.first_request),
                    permits,
                })
                .serve(app.into_make_service())
                .await
        }
        None => {
            let server = axum_server::from_tcp(listener)?.http1_only();
            limit_slow_clients(server, limits)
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
/// `header_read_timeout` also runs while an HTTP/1 connection waits for its next request, so it is the idle limit.
fn limit_slow_clients<A: Address, Acc>(mut server: Server<A, Acc>, limits: Limits) -> Server<A, Acc> {
    let builder = server.http_builder();
    builder.http1().header_read_timeout(limits.idle);
    builder
        .http2()
        .keep_alive_interval(Some(PING_EVERY))
        .keep_alive_timeout(PING_ANSWER_WITHIN);
    server.first_request_timeout(limits.first_request)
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
    const KEEP_ALIVE_HEALTHZ: &str = "GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n";
    const HEALTHZ: &str = "GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";

    /// A timeout no test reaches.
    const LONG: Duration = Duration::from_secs(5);

    fn limits(first_request: Duration, idle: Duration) -> Limits {
        Limits {
            first_request,
            idle,
            max_connections: 512,
        }
    }

    type Running = (SocketAddr, oneshot::Sender<()>, tokio::task::JoinHandle<io::Result<()>>);

    /// A server with one route on a free port; `stop` ends it.
    async fn start(tls: Option<RustlsConfig>, limits: Limits) -> anyhow::Result<Running> {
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
            limits,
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
        let (addr, _stop, _task) = start(None, limits(Duration::from_millis(200), LONG)).await?;
        let mut client = TcpStream::connect(addr).await?;
        client.write_all(b"GET / HT").await?;

        // Act
        let closed = read_until_closed(&mut client).await;

        // Assert
        assert_that!(closed, ok(anything()));
        Ok(())
    }

    #[tokio::test]
    async fn plain_closes_a_half_sent_next_request_after_the_idle_limit() -> anyhow::Result<()> {
        // Arrange
        let (addr, _stop, _task) = start(None, limits(LONG, Duration::from_millis(200))).await?;
        let mut client = TcpStream::connect(addr).await?;
        client.write_all(KEEP_ALIVE_HEALTHZ.as_bytes()).await?;
        let mut seen = Vec::new();
        let mut buf = [0u8; 1024];
        tokio::time::timeout(BOUND, async {
            while !seen.ends_with(b"ok") {
                match client.read(&mut buf).await? {
                    0 => anyhow::bail!("closed before the response ended"),
                    n => seen.extend_from_slice(&buf[..n]),
                }
            }
            Ok(())
        })
        .await??;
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
        let (addr, _stop, _task) = start(Some(config), limits(Duration::from_millis(200), LONG)).await?;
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
    async fn tls_closes_a_stalled_handshake() -> anyhow::Result<()> {
        // Arrange
        let a = pair()?;
        let config = RustlsConfig::from_pem(a.cert.into_bytes(), a.key.into_bytes()).await?;
        let (addr, _stop, _task) = start(Some(config), limits(Duration::from_millis(200), LONG)).await?;
        let mut client = TcpStream::connect(addr).await?;

        // Act
        let closed = read_until_closed(&mut client).await;

        // Assert
        assert_that!(closed, ok(anything()));
        Ok(())
    }

    #[tokio::test]
    async fn refuses_connections_past_the_cap_and_serves_the_others() -> anyhow::Result<()> {
        // Arrange
        let (addr, _stop, _task) = start(
            None,
            Limits {
                max_connections: 1,
                ..limits(LONG, LONG)
            },
        )
        .await?;
        let mut a = TcpStream::connect(addr).await?;
        // The permit is taken when the server accepts, so let A be accepted before B arrives.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut b = TcpStream::connect(addr).await?;

        // Act
        let mut refused = Vec::new();
        let started = tokio::time::Instant::now();
        // A refusal is a close with nothing sent, or a reset.
        let refusal = tokio::time::timeout(BOUND, b.read_to_end(&mut refused)).await?;
        let refused_within = started.elapsed();
        a.write_all(HEALTHZ.as_bytes()).await?;
        let from_a = read_response(&mut a).await?;
        let mut from_c = String::new();
        for _ in 0..10 {
            // A refused connection is reset, so a failed write or read is another refusal, not a test failure.
            let mut c = TcpStream::connect(addr).await?;
            let answered = match c.write_all(HEALTHZ.as_bytes()).await {
                Ok(()) => read_response(&mut c).await,
                Err(error) => Err(error.into()),
            };
            if let Ok(response) = answered {
                from_c = response;
                if from_c.starts_with("HTTP/1.1 200") {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // Assert
        assert_that!(refusal.is_err() || refused.is_empty(), eq(true));
        // Well under the 5 s timeouts, so a close by a timeout can't pass for a refusal.
        assert_that!(refused_within, lt(Duration::from_secs(1)));
        assert_that!(from_a, starts_with("HTTP/1.1 200"));
        assert_that!(from_c, starts_with("HTTP/1.1 200"));
        Ok(())
    }

    #[tokio::test]
    async fn serve_returns_once_shutdown_resolves() -> anyhow::Result<()> {
        // Arrange
        let (_addr, stop, task) = start(None, limits(LONG, LONG)).await?;

        // Act
        stop.send(()).ok();
        let result = task.await?;

        // Assert
        assert_that!(result, ok(()));
        Ok(())
    }
}
