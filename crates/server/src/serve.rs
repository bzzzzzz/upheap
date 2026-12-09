//! Serving the app on one listener, plain or TLS, so a slow or idle client can't use up the process.
//!
//! Without limits a client can open thousands of connections and send nothing, or a byte a minute, and each one holds
//! a file descriptor and a task until the process runs out of descriptors, stops accepting and fails its readiness
//! probe. The request timeout starts only once a request is routed, so it doesn't help. This module closes a
//! connection that is too slow to send a first request or to finish a TLS handshake, and a connection, HTTP/1 or
//! HTTP/2, that has gone without a request for the idle limit, a much longer time and configurable; it pings HTTP/2
//! clients (TLS only: the plain listener speaks HTTP/1 only) and closes the ones that don't answer; and it caps the
//! connections open at once.
//!
//! Past the cap a connection is closed at once instead of waiting for a free place: a queued connection would still
//! hold a descriptor and a task, which is what the cap protects. A refusal is logged at `debug`, because under a flood
//! a louder level would write a line per attempt.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum_server::accept::Accept;
use axum_server::tls_rustls::RustlsConfig;
use axum_server::{Address, ConnectionShutdown, Handle, Server};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::time::Instant;
use tower::Service;

/// How often an HTTP/2 connection is pinged.
const PING_EVERY: Duration = Duration::from_secs(20);
/// How long a ping may go unanswered before the connection is closed.
const PING_ANSWER_WITHIN: Duration = Duration::from_secs(10);
/// The limits on a client: how long it may be slow, and how many may be connected.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How long a new connection has to send its first request's headers, which includes the protocol detection that
    /// comes before them. A TLS handshake has the same limit, counted before the first request's.
    pub first_request: Duration,
    /// How long a connection, HTTP/1 or HTTP/2, may go without a request starting or ending before it is closed
    /// gracefully; for HTTP/1 also how long a request's headers may take to arrive.
    pub idle: Duration,
    /// How long a graceful close, of the server or of an idle connection, waits for the responses in flight before it
    /// closes the connection anyway. Without it a client that stops reading a response, or gives an HTTP/2 stream no
    /// flow-control window, would hold its connection forever.
    pub drain: Duration,
    /// The most connections served at once, counted from accept; one past it is closed at once.
    pub max_connections: usize,
}

/// Serves `app` on `listener` until `shutdown` resolves, then stops accepting and waits up to `limits.drain` for
/// in-flight requests. It serves HTTPS, HTTP/1 and HTTP/2, when `tls` is given, and plain HTTP/1 otherwise; the
/// listener must be nonblocking.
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
        signalled.graceful_shutdown(Some(limits.drain));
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
                    limits,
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
                    limits,
                })
                .serve(app.into_make_service())
                .await
        }
    }
}

/// Sets the first-request and header-read timeouts and the HTTP/2 pings on `server`. The builder already has a timer.
/// `header_read_timeout` also runs while an HTTP/1 connection waits for its next request, so it is the idle limit
/// there; [`IdleLimited`] applies the same limit to HTTP/2 connections, which have no such timeout.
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
/// connection's stream and the idle limit to its service.
#[derive(Clone)]
struct Capped<A> {
    inner: A,
    permits: Arc<Semaphore>,
    limits: Limits,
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
    type Service = IdleLimited<A::Service>;
    type Future = Pin<Box<dyn Future<Output = io::Result<(Self::Stream, Self::Service)>> + Send>>;

    fn accept(&self, stream: I, service: S) -> Self::Future {
        let permit = Arc::clone(&self.permits).try_acquire_owned();
        let accepted = permit.is_ok().then(|| self.inner.accept(stream, service));
        let Limits { idle, drain, .. } = self.limits;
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
                IdleLimited::new(service, idle, drain),
            ))
        })
    }
}

/// A connection's service, which closes the connection gracefully once the idle limit has passed since a request last
/// started or ended on it, and for good once the drain time has passed after that. The clones hyper makes of it per
/// request share one [`ConnectionIdle`].
#[derive(Clone)]
struct IdleLimited<S> {
    inner: S,
    idle: Arc<ConnectionIdle>,
}

impl<S> IdleLimited<S> {
    fn new(inner: S, limit: Duration, drain: Duration) -> Self {
        Self {
            inner,
            idle: Arc::new(ConnectionIdle::new(limit, drain)),
        }
    }
}

impl<S, B> Service<axum::http::Request<B>> for IdleLimited<S>
where
    S: Service<axum::http::Request<B>>,
    S::Future: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: axum::http::Request<B>) -> Self::Future {
        self.idle.touch();
        if let Some(shutdown) = req.extensions().get::<ConnectionShutdown>() {
            self.idle.watch(shutdown.clone());
        }
        let guard = TouchOnDrop(Arc::clone(&self.idle));
        let response = self.inner.call(req);
        Box::pin(async move {
            // Held until the future finishes or is dropped, such as when the client resets the stream.
            let _guard = guard;
            response.await
        })
    }
}

/// What the idle limit knows about one connection. Dropped when hyper drops the connection's service, which ends the
/// watchdog.
struct ConnectionIdle {
    limit: Duration,
    drain: Duration,
    /// When a request last started or ended.
    last_activity: Mutex<Instant>,
    /// The watchdog's end signal, until the first request takes it to start the watchdog.
    unstarted: Mutex<Option<oneshot::Receiver<()>>>,
    /// Dropped with the state, which wakes the watchdog.
    _ended: oneshot::Sender<()>,
}

impl ConnectionIdle {
    fn new(limit: Duration, drain: Duration) -> Self {
        let (ended, unstarted) = oneshot::channel();
        Self {
            limit,
            drain,
            last_activity: Mutex::new(Instant::now()),
            unstarted: Mutex::new(Some(unstarted)),
            _ended: ended,
        }
    }

    fn touch(&self) {
        *self.last_activity.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    fn last_activity(&self) -> Instant {
        *self.last_activity.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the watchdog on the first call; later calls do nothing. The watchdog holds the state only weakly, and
    /// ends with the connection.
    fn watch(self: &Arc<Self>, shutdown: ConnectionShutdown) {
        let Some(ended) = self.unstarted.lock().unwrap_or_else(PoisonError::into_inner).take() else {
            return;
        };
        tokio::spawn(close_when_idle(
            Arc::downgrade(self),
            self.limit,
            self.drain,
            ended,
            shutdown,
        ));
    }
}

/// Closes the connection gracefully once the idle `limit` has passed since its last activity, and for good if it is
/// still open `drain` later; returns as soon as the connection ends: `ended` resolves when the state is dropped.
async fn close_when_idle(
    state: Weak<ConnectionIdle>,
    limit: Duration,
    drain: Duration,
    mut ended: oneshot::Receiver<()>,
    shutdown: ConnectionShutdown,
) {
    loop {
        let Some(idle) = state.upgrade() else { return };
        let deadline = idle.last_activity() + limit;
        // Not held across the sleep, or the state would outlive the connection.
        drop(idle);
        tokio::select! {
            _ = &mut ended => return,
            () = tokio::time::sleep_until(deadline) => {}
        }
        let Some(idle) = state.upgrade() else { return };
        if idle.last_activity().elapsed() >= limit {
            drop(idle);
            shutdown.graceful_shutdown();
            tokio::select! {
                _ = &mut ended => {}
                () = tokio::time::sleep(drain) => shutdown.shutdown(),
            }
            return;
        }
    }
}

/// Records activity on the connection when dropped, so a request that ends without finishing still counts.
struct TouchOnDrop(Arc<ConnectionIdle>);

impl Drop for TouchOnDrop {
    fn drop(&mut self) {
        self.0.touch();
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
            drain: LONG,
            max_connections: 512,
        }
    }

    type Running = (SocketAddr, oneshot::Sender<()>, tokio::task::JoinHandle<io::Result<()>>);

    /// A server with one route on a free port; `stop` ends it.
    async fn start(tls: Option<RustlsConfig>, limits: Limits) -> anyhow::Result<Running> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = Router::new()
            .route("/healthz", axum::routing::get(|| async { "ok" }))
            .route(
                "/slow",
                axum::routing::get(|| async {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    "ok"
                }),
            );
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

    /// A TLS server with a self-signed certificate; returns the certificate's PEM for `tls_client`.
    async fn start_tls(limits: Limits) -> anyhow::Result<(Running, String)> {
        let a = pair()?;
        let config = RustlsConfig::from_pem(a.cert.clone().into_bytes(), a.key.into_bytes()).await?;
        Ok((start(Some(config), limits).await?, a.cert))
    }

    /// A TLS client of the server at `addr`, which trusts `cert` and offers the `alpn` protocols.
    async fn tls_client(
        addr: SocketAddr,
        cert: &str,
        alpn: &[&[u8]],
    ) -> anyhow::Result<tokio_rustls::client::TlsStream<TcpStream>> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(cert.as_bytes())?)?;
        let mut client_config =
            ClientConfig::builder_with_provider(Arc::new(tokio_rustls::rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()?
                .with_root_certificates(roots)
                .with_no_client_auth();
        client_config.alpn_protocols = alpn.iter().map(|protocol| protocol.to_vec()).collect();
        let tcp = TcpStream::connect(addr).await?;
        Ok(TlsConnector::from(Arc::new(client_config))
            .connect(ServerName::try_from("localhost")?, tcp)
            .await?)
    }

    /// Opens an HTTP/2 connection to a TLS server; the connection is driven, and answers pings, on a spawned task.
    async fn h2_client(
        addr: SocketAddr,
        cert: &str,
    ) -> anyhow::Result<(
        h2::client::SendRequest<axum::body::Bytes>,
        tokio::task::JoinHandle<Result<(), h2::Error>>,
    )> {
        let tls = tls_client(addr, cert, &[b"h2"]).await?;
        let (send, connection) = h2::client::handshake(tls).await?;
        Ok((send, tokio::spawn(connection)))
    }

    /// Sends `GET path` on `send` and reads the response to its end: the status and the body, as text.
    async fn h2_get(
        send: &h2::client::SendRequest<axum::body::Bytes>,
        path: &str,
    ) -> anyhow::Result<(axum::http::StatusCode, String)> {
        let request = axum::http::Request::get(format!("https://localhost{path}")).body(())?;
        let (response, _) = send.clone().ready().await?.send_request(request, true)?;
        tokio::time::timeout(BOUND, async {
            let response = response.await?;
            let status = response.status();
            let mut body = response.into_body();
            let mut text = Vec::new();
            while let Some(chunk) = body.data().await {
                let chunk = chunk?;
                body.flow_control().release_capacity(chunk.len())?;
                text.extend_from_slice(&chunk);
            }
            Ok((status, String::from_utf8_lossy(&text).into_owned()))
        })
        .await?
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
    async fn plain_closes_a_connection_idle_after_a_request() -> anyhow::Result<()> {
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

        // Act
        let closed = read_until_closed(&mut client).await;

        // Assert
        assert_that!(closed, ok(anything()));
        Ok(())
    }

    #[tokio::test]
    async fn plain_finishes_a_request_in_flight_past_the_idle_limit() -> anyhow::Result<()> {
        // Arrange
        let (addr, _stop, _task) = start(None, limits(LONG, Duration::from_millis(200))).await?;
        let mut client = TcpStream::connect(addr).await?;

        // Act
        client
            .write_all(b"GET /slow HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await?;
        let response = read_response(&mut client).await?;

        // Assert
        assert_that!(response, starts_with("HTTP/1.1 200"));
        assert_that!(response, ends_with("ok"));
        Ok(())
    }

    #[tokio::test]
    async fn http2_closes_a_connection_with_no_stream_after_the_idle_limit() -> anyhow::Result<()> {
        // Arrange
        let ((addr, _stop, _task), cert) = start_tls(limits(LONG, Duration::from_millis(200))).await?;
        let (send, connection) = h2_client(addr, &cert).await?;
        let (status, body) = h2_get(&send, "/healthz").await?;

        // Act
        // `send` stays alive, so only the server can end the connection.
        let closed = tokio::time::timeout(BOUND, connection).await;

        // Assert
        assert_that!((status, body.as_str()), eq((axum::http::StatusCode::OK, "ok")));
        assert_that!(closed, ok(anything()));
        drop(send);
        Ok(())
    }

    #[tokio::test]
    async fn http2_finishes_a_request_in_flight_past_the_idle_limit() -> anyhow::Result<()> {
        // Arrange
        let ((addr, _stop, _task), cert) = start_tls(limits(LONG, Duration::from_millis(200))).await?;
        let (send, _connection) = h2_client(addr, &cert).await?;

        // Act
        let (status, body) = h2_get(&send, "/slow").await?;

        // Assert
        assert_that!((status, body.as_str()), eq((axum::http::StatusCode::OK, "ok")));
        Ok(())
    }

    #[tokio::test]
    async fn http2_closes_a_stalled_stream_after_the_idle_limit_and_the_drain() -> anyhow::Result<()> {
        // Arrange
        let ((addr, _stop, _task), cert) = start_tls(Limits {
            drain: Duration::from_millis(200),
            ..limits(LONG, Duration::from_millis(200))
        })
        .await?;
        let tls = tls_client(addr, &cert, &[b"h2"]).await?;
        // A window of 0, never raised, so the response's body can't be sent and its stream never ends.
        let (send, connection) = h2::client::Builder::new()
            .initial_window_size(0)
            .handshake::<_, axum::body::Bytes>(tls)
            .await?;
        let connection = tokio::spawn(connection);
        let request = axum::http::Request::get("https://localhost/healthz").body(())?;
        let (response, _) = send.clone().ready().await?.send_request(request, true)?;
        let response = tokio::time::timeout(BOUND, response).await??;

        // Act
        let closed = tokio::time::timeout(BOUND, connection).await;

        // Assert
        assert_that!(response.status(), eq(axum::http::StatusCode::OK));
        assert_that!(closed, ok(anything()));
        drop(send);
        Ok(())
    }

    #[tokio::test]
    async fn tls_closes_a_half_sent_request() -> anyhow::Result<()> {
        // Arrange
        let ((addr, _stop, _task), cert) = start_tls(limits(Duration::from_millis(200), LONG)).await?;
        let mut client = tls_client(addr, &cert, &[]).await?;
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
        // A refusal takes milliseconds. The limit is well under the 5 s timeouts, so a close by a timeout can't pass for a
        // refusal, and wide enough for a loaded runner.
        assert_that!(refused_within, lt(Duration::from_secs(2)));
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
