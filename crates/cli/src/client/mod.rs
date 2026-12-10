//! The HTTP client: the server's base URL, the request's credential, the `Time-Zone` header, and problem+json errors.
//!
//! Calls return the server's body as well as the value read from it, so `--json` can print the body unchanged.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use api_types::oauth::{OAuthErrorDto, RevokeRequestForm, TokenRequestForm, TokenResponseDto};
use api_types::problem::Problem;
use reqwest::header::{HeaderName, HeaderValue};
use reqwest::{RequestBuilder, Response, StatusCode, Url};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::config::is_loopback;

/// Whether requests to `server` may go through a proxy from `HTTPS_PROXY`, `HTTP_PROXY` or `ALL_PROXY`. Not for a
/// server on this machine: plain `http` is allowed only there, and a proxy would see its tokens in the clear (reqwest
/// doesn't leave loopback out by itself).
fn uses_proxy(server: &Url) -> bool {
    !is_loopback(server)
}

/// A client certificate and its private key, PEM files on disk, that a server's requests present in the TLS handshake.
/// The files are read again when either changes, so a certificate that is renewed in place is used from then on, also
/// by a `work run` that has been running since before.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClientIdentity {
    pub cert: PathBuf,
    pub key: PathBuf,
}

impl ClientIdentity {
    fn read(&self) -> Result<reqwest::Identity, ClientError> {
        let fail = |path: &Path, source: std::io::Error| ClientError::ClientCertificate {
            path: path.to_owned(),
            source,
        };
        let cert = std::fs::read(&self.cert).map_err(|err| fail(&self.cert, err))?;
        let key = std::fs::read(&self.key).map_err(|err| fail(&self.key, err))?;
        // `Identity::from_pem` wants the certificate and the key in one buffer.
        let mut pem = cert;
        pem.push(b'\n');
        pem.extend_from_slice(&key);
        reqwest::Identity::from_pem(&pem).map_err(|source| self.unusable(source))
    }

    fn unusable(&self, source: reqwest::Error) -> ClientError {
        ClientError::ClientIdentity {
            cert: self.cert.clone(),
            key: self.key.clone(),
            source,
        }
    }

    /// When the two files last changed, or `None` when either can't be read, which [`Self::read`] then reports.
    fn modified(&self) -> Option<(SystemTime, SystemTime)> {
        let modified = |path: &Path| std::fs::metadata(path).and_then(|meta| meta.modified()).ok();
        Some((modified(&self.cert)?, modified(&self.key)?))
    }
}

type IdentifiedClients = HashMap<(bool, ClientIdentity), (Option<(SystemTime, SystemTime)>, reqwest::Client)>;

/// The HTTP clients of a process, one that may go through a proxy and one that never does, and one more of each for
/// every client certificate. Each is built the first time it's needed and then shared by every [`ApiClient`]: a build
/// loads the system's root certificates, which on macOS asks securityd, one daemon for the whole machine, and `work
/// run` makes a client for every claim, heartbeat and finish. Cheap to clone; clones share the clients. A build that
/// fails isn't kept.
#[derive(Clone, Default)]
pub struct HttpClients {
    proxied: Arc<OnceLock<reqwest::Client>>,
    direct: Arc<OnceLock<reqwest::Client>>,
    /// The clients that present a certificate, by whether they may use a proxy, with when the certificate's files
    /// last changed as each was built.
    identified: Arc<Mutex<IdentifiedClients>>,
    /// Certificate authorities trusted besides the system's.
    roots: Vec<reqwest::Certificate>,
}

impl HttpClients {
    /// Clients that also trust the certificate authority in `root_pem`, for a server whose certificate the system
    /// doesn't vouch for. The tests use it for their TLS front; nothing in the CLI's settings reaches it.
    pub fn trusting(root_pem: &[u8]) -> Result<Self, ClientError> {
        let root = reqwest::Certificate::from_pem(root_pem).map_err(ClientError::Setup)?;
        Ok(Self {
            roots: vec![root],
            ..Self::default()
        })
    }

    /// The client for requests to `server`, which presents `identity` when there is one.
    fn for_server(&self, server: &Url, identity: Option<&ClientIdentity>) -> Result<reqwest::Client, ClientError> {
        let proxied = uses_proxy(server);
        let Some(identity) = identity else {
            let shared = if proxied { &self.proxied } else { &self.direct };
            if let Some(http) = shared.get() {
                return Ok(http.clone());
            }
            let http = self.builder(proxied).build().map_err(ClientError::Setup)?;
            return Ok(shared.get_or_init(|| http).clone());
        };
        let key = (proxied, identity.clone());
        let modified = identity.modified();
        // A poisoned lock only means another thread failed while building; the map is still sound.
        let mut identified = self.identified.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((built_from, http)) = identified.get(&key)
            && modified.is_some()
            && *built_from == modified
        {
            return Ok(http.clone());
        }
        // The key is loaded, and matched to the certificate, only when the client is built.
        let http = self
            .builder(proxied)
            .identity(identity.read()?)
            .build()
            .map_err(|source| identity.unusable(source))?;
        identified.insert(key, (modified, http.clone()));
        Ok(http)
    }

    /// What every client has in common.
    fn builder(&self, proxied: bool) -> reqwest::ClientBuilder {
        let builder = reqwest::Client::builder()
            .user_agent(concat!("upheap/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            // A redirect could carry a form with a refresh token or a code verifier to another host.
            .redirect(reqwest::redirect::Policy::none());
        let builder = if proxied { builder } else { builder.no_proxy() };
        self.roots
            .iter()
            .fold(builder, |builder, root| builder.add_root_certificate(root.clone()))
    }
}

/// What a request proves its sender with.
#[derive(Clone)]
pub enum Credential {
    /// `Authorization: Bearer <token>`: an Upheap access token or a personal token.
    Bearer(String),
    /// The identity provider's tokens in the headers a sign-on proxy expects, and no `Authorization` header, with the
    /// CSRF header the server wants from a request that isn't a bearer one. The tokens are marked sensitive, so they
    /// show in no log.
    Provider {
        id_token_header: HeaderName,
        id_token: HeaderValue,
        access_token_header: Option<HeaderName>,
        access_token: HeaderValue,
    },
}

impl Credential {
    /// The provider's tokens, to go in `id_token_header` and, when there is one, `access_token_header`. Fails when a
    /// name or a token can't be a header's.
    pub fn provider(
        id_token_header: &str,
        id_token: &str,
        access_token_header: Option<&str>,
        access_token: &str,
    ) -> Result<Self, ClientError> {
        let name = |name: &str| {
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| ClientError::BadHeader { name: name.to_owned() })
        };
        let value = |value: &str, header: &str| {
            let mut value = HeaderValue::from_str(value).map_err(|_| ClientError::BadHeader {
                name: header.to_owned(),
            })?;
            value.set_sensitive(true);
            Ok(value)
        };
        Ok(Self::Provider {
            id_token_header: name(id_token_header)?,
            id_token: value(id_token, id_token_header)?,
            access_token_header: access_token_header.map(name).transpose()?,
            access_token: value(access_token, access_token_header.unwrap_or(id_token_header))?,
        })
    }

    fn apply(&self, request: RequestBuilder) -> RequestBuilder {
        match self {
            Credential::Bearer(token) => request.bearer_auth(token),
            Credential::Provider {
                id_token_header,
                id_token,
                access_token_header,
                access_token,
            } => {
                // The server's guard against forged cross-site requests wants this header on a request that isn't
                // a bearer one: a browser can't add it to a forged request, and the CLI isn't a browser.
                let request = request
                    .header("x-csrf-protection", "1")
                    .header(id_token_header, id_token);
                match access_token_header {
                    Some(name) => request.header(name, access_token),
                    None => request,
                }
            }
        }
    }
}

/// The query of a request that has none.
pub const NO_QUERY: &[(&str, &str)] = &[];

/// A client of one server.
pub struct ApiClient {
    http: reqwest::Client,
    server: Url,
    time_zone: Option<String>,
    /// The run to write in, sent as `Upheap-Run` with every request.
    run: Option<String>,
    /// The run whose review to write in, sent as `Upheap-Review` with every request.
    review: Option<String>,
}

/// A value read from a response, with the body it was read from.
pub struct Fetched<T> {
    pub value: T,
    pub body: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("can't set up the HTTP client")]
    Setup(#[source] reqwest::Error),
    /// A client certificate or key file that can't be read, or made absolute.
    #[error("can't read the client certificate file {}", path.display())]
    ClientCertificate {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A client certificate and key that aren't a PEM certificate and an unencrypted PEM key.
    #[error(
        "can't use {} with the key {} as a client certificate: both must be PEM, and the key the certificate's and not encrypted",
        cert.display(),
        key.display()
    )]
    ClientIdentity {
        cert: PathBuf,
        key: PathBuf,
        #[source]
        source: reqwest::Error,
    },
    /// A header name or a token the identity provider issued that can't go in a request header.
    #[error("can't send {name} as a request header")]
    BadHeader { name: String },
    #[error("can't reach the server at {server}")]
    Unreachable {
        server: String,
        #[source]
        source: reqwest::Error,
    },
    /// The server refused the request, or failed, with a problem response.
    #[error("{} ({})", problem.title, problem.code)]
    Problem { problem: Box<Problem>, body: String },
    /// The token endpoints' refusal (RFC 6749 §5.2).
    #[error("{} ({})", refusal.error_description, refusal.error)]
    OAuthRefused {
        status: StatusCode,
        refusal: Box<OAuthErrorDto>,
    },
    /// The server sent the request elsewhere. The CLI doesn't follow redirects, so its tokens go only where it was
    /// told to send them.
    #[error("{server} answered with a redirect ({status}) to {location}; set the server to the address it's served at")]
    Redirected {
        server: String,
        status: StatusCode,
        location: String,
    },
    /// A response the CLI can't read: a success whose body isn't what the endpoint answers, most often a server of
    /// another version, or a failure that isn't a problem, such as a proxy's page. `source` says what doesn't fit,
    /// when the body was read as the endpoint's answer.
    #[error("the server answered {status} to {path} with a body the CLI doesn't understand")]
    Unreadable {
        status: StatusCode,
        /// The request's path, such as `/api/v1/me`, without its query.
        path: String,
        body: String,
        #[source]
        source: Option<serde_json::Error>,
    },
}

impl ClientError {
    /// Whether a sign-on proxy refused the request: it redirected to its sign-in page, or answered `401` or `403` with
    /// something that isn't a problem.
    pub fn is_proxy_refusal(&self) -> bool {
        matches!(
            self,
            Self::Redirected { .. }
                | Self::Unreadable {
                    status: StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN,
                    ..
                }
        )
    }
}

/// A refusal at a token endpoint as it is read: [`OAuthErrorDto`], with the description optional.
#[derive(serde::Deserialize)]
struct OAuthRefusal {
    error: String,
    #[serde(default)]
    error_description: Option<String>,
    #[serde(default)]
    reason: Option<api_types::oauth::RevokeReasonDto>,
}

impl ApiClient {
    /// A client of `server`, over one of `http`, that sends `time_zone`, an IANA name, with every request, so labels
    /// and dates come back in the machine's timezone. Without one, the server uses UTC. With an `identity`, every
    /// request presents its certificate in the TLS handshake.
    pub fn new(
        http: &HttpClients,
        server: Url,
        time_zone: Option<String>,
        identity: Option<&ClientIdentity>,
    ) -> Result<Self, ClientError> {
        let http = http.for_server(&server, identity)?;
        Ok(Self {
            http,
            server,
            time_zone,
            run: None,
            review: None,
        })
    }

    /// This client writing in `run`, a run ID, when there is one: every request then says so, and the server holds it
    /// to what a run may do.
    #[must_use]
    pub fn in_run(mut self, run: Option<String>) -> Self {
        self.run = run;
        self
    }

    /// This client writing in the review of `run`, a run ID, when there is one: every request then says so, and the
    /// server holds it to what a review may do.
    #[must_use]
    pub fn in_review(mut self, run: Option<String>) -> Self {
        self.review = run;
        self
    }

    /// The server's base URL.
    pub fn server(&self) -> &Url {
        &self.server
    }

    /// The web app's page at `path`, such as `["oauth", "authorize"]`, with `query`.
    pub fn web_url(&self, path: &[&str], query: &(impl Serialize + ?Sized)) -> Url {
        let mut url = self.url_of(path);
        // Plain strings always encode.
        let encoded = serde_urlencoded::to_string(query).unwrap_or_default();
        url.set_query(Some(&encoded));
        url
    }

    /// `GET /api/v1/<path>` with `query`, as the holder of `credential`.
    pub async fn get<T: DeserializeOwned>(
        &self,
        path: &[&str],
        query: &(impl Serialize + ?Sized),
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        let request = credential.apply(self.http.get(self.api_url(path)).query(query));
        let response = self.send(request).await?;
        self.read_json(response).await
    }

    /// `GET /api/v1/<path>` with no credential, for an endpoint anyone may read.
    pub async fn get_public<T: DeserializeOwned>(&self, path: &[&str]) -> Result<Fetched<T>, ClientError> {
        let response = self.send(self.http.get(self.api_url(path))).await?;
        self.read_json(response).await
    }

    /// `GET` of `url`, which isn't the server's, with no credential: an identity provider's discovery document.
    pub async fn get_url<T: DeserializeOwned>(&self, url: Url) -> Result<Fetched<T>, ClientError> {
        let response = self.send(self.http.get(url)).await?;
        self.read_json(response).await
    }

    /// `POST` of `form` to `url`, which isn't the server's: an identity provider's token endpoint. A refusal comes
    /// back as [`ClientError::OAuthRefused`].
    pub async fn post_form_url<T: DeserializeOwned>(
        &self,
        url: Url,
        form: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<T>, ClientError> {
        let response = self.send(self.http.post(url).form(form)).await?;
        self.read_json_with(response, false).await
    }

    /// [`ApiClient::post_form_url`] for an endpoint that answers with nothing to read: an identity provider's
    /// revocation endpoint.
    pub async fn post_form_url_for_no_content(
        &self,
        url: Url,
        form: &(impl Serialize + ?Sized),
    ) -> Result<(), ClientError> {
        let response = self.send(self.http.post(url).form(form)).await?;
        if !response.status().is_success() {
            return Err(self.read_failure_with(response, false).await);
        }
        Ok(())
    }

    /// `POST /api/v1/<path>` with `body` as JSON, as the holder of `credential`.
    pub async fn post<T: DeserializeOwned>(
        &self,
        path: &[&str],
        body: &(impl Serialize + ?Sized),
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        self.post_with_query(path, NO_QUERY, body, credential).await
    }

    /// `POST /api/v1/<path>` with `bytes` as the body, as `application/octet-stream`, as the holder of `credential`.
    pub async fn post_bytes<T: DeserializeOwned>(
        &self,
        path: &[&str],
        bytes: Vec<u8>,
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        let request = credential.apply(
            self.http
                .post(self.api_url(path))
                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                .body(bytes),
        );
        let response = self.send(request).await?;
        self.read_json(response).await
    }

    /// [`ApiClient::post`] with `query` on the URL.
    pub async fn post_with_query<T: DeserializeOwned>(
        &self,
        path: &[&str],
        query: &(impl Serialize + ?Sized),
        body: &(impl Serialize + ?Sized),
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        let request = credential.apply(self.http.post(self.api_url(path)).query(query).json(body));
        let response = self.send(request).await?;
        self.read_json(response).await
    }

    /// `DELETE /api/v1/<path>`, for an endpoint that answers with a body, as the holder of `credential`.
    pub async fn delete<T: DeserializeOwned>(
        &self,
        path: &[&str],
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        let request = credential.apply(self.http.delete(self.api_url(path)));
        let response = self.send(request).await?;
        self.read_json(response).await
    }

    /// `DELETE /api/v1/<path>?<query>`, for an endpoint that answers with a body, as the holder of `credential`.
    pub async fn delete_with_query<T: DeserializeOwned>(
        &self,
        path: &[&str],
        query: &(impl Serialize + ?Sized),
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        let request = credential.apply(self.http.delete(self.api_url(path)).query(query));
        let response = self.send(request).await?;
        self.read_json(response).await
    }

    /// `DELETE /api/v1/<path>` of the resource at `version`, for an endpoint that answers with a body, as the holder
    /// of `credential`.
    pub async fn delete_at_version<T: DeserializeOwned>(
        &self,
        path: &[&str],
        version: u32,
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        let request = credential.apply(
            self.http
                .delete(self.api_url(path))
                .header(reqwest::header::IF_MATCH, format!("\"{version}\"")),
        );
        let response = self.send(request).await?;
        self.read_json(response).await
    }

    /// `POST /api/v1/<path>` with no body, for an endpoint that answers `204`, as the holder of `credential`. The request
    /// says `Content-Length: 0` on purpose: a proxy such as Cloud Run's front end answers a POST with no length
    /// `411 Length Required` before it reaches the server.
    pub async fn post_empty(&self, path: &[&str], credential: &Credential) -> Result<(), ClientError> {
        let request = credential.apply(
            self.http
                .post(self.api_url(path))
                .header(reqwest::header::CONTENT_LENGTH, 0)
                .body(Vec::new()),
        );
        let response = self.send(request).await?;
        if !response.status().is_success() {
            return Err(self.read_failure(response).await);
        }
        Ok(())
    }

    /// `POST /api/v1/<path>` with `body` as JSON, for an endpoint that answers `204`, as the holder of `credential`.
    pub async fn post_for_no_content(
        &self,
        path: &[&str],
        body: &(impl Serialize + ?Sized),
        credential: &Credential,
    ) -> Result<(), ClientError> {
        let request = credential.apply(self.http.post(self.api_url(path)).json(body));
        let response = self.send(request).await?;
        if !response.status().is_success() {
            return Err(self.read_failure(response).await);
        }
        Ok(())
    }

    /// `DELETE /api/v1/<path>`, for an endpoint that answers `204`, as the holder of `credential`.
    pub async fn delete_for_no_content(&self, path: &[&str], credential: &Credential) -> Result<(), ClientError> {
        let request = credential.apply(self.http.delete(self.api_url(path)));
        let response = self.send(request).await?;
        if !response.status().is_success() {
            return Err(self.read_failure(response).await);
        }
        Ok(())
    }

    /// `PATCH /api/v1/<path>` with `body` as JSON, for the item or other row at `version`. The server wants the
    /// version in `If-Match`, quoted (`"3"`), and answers `409 version_conflict` if the row has moved on.
    pub async fn patch<T: DeserializeOwned>(
        &self,
        path: &[&str],
        body: &(impl Serialize + ?Sized),
        version: u32,
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        self.patch_with_query(path, NO_QUERY, body, version, credential).await
    }

    /// [`ApiClient::patch`] with `query` on the URL.
    pub async fn patch_with_query<T: DeserializeOwned>(
        &self,
        path: &[&str],
        query: &(impl Serialize + ?Sized),
        body: &(impl Serialize + ?Sized),
        version: u32,
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        let request = credential.apply(
            self.http
                .patch(self.api_url(path))
                .query(query)
                .header(reqwest::header::IF_MATCH, format!("\"{version}\""))
                .json(body),
        );
        let response = self.send(request).await?;
        self.read_json(response).await
    }

    /// `PUT /api/v1/<path>` with `body` as JSON and no `If-Match`, for an endpoint that says what something should end
    /// up as, so repeating it is safe.
    pub async fn put<T: DeserializeOwned>(
        &self,
        path: &[&str],
        body: &(impl Serialize + ?Sized),
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        let request = credential.apply(self.http.put(self.api_url(path)).json(body));
        let response = self.send(request).await?;
        self.read_json(response).await
    }

    /// `PUT /api/v1/<path>?<query>` with `body` as JSON and no `If-Match`, as [`ApiClient::put`] does.
    pub async fn put_with_query<T: DeserializeOwned>(
        &self,
        path: &[&str],
        query: &(impl Serialize + ?Sized),
        body: &(impl Serialize + ?Sized),
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        let request = credential.apply(self.http.put(self.api_url(path)).query(query).json(body));
        let response = self.send(request).await?;
        self.read_json(response).await
    }

    /// `PUT /api/v1/<path>` with `body` as JSON, for the row at `version`, sent in `If-Match` as
    /// [`ApiClient::patch`] sends it.
    pub async fn put_at_version<T: DeserializeOwned>(
        &self,
        path: &[&str],
        body: &(impl Serialize + ?Sized),
        version: u32,
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        let request = credential.apply(
            self.http
                .put(self.api_url(path))
                .header(reqwest::header::IF_MATCH, format!("\"{version}\""))
                .json(body),
        );
        let response = self.send(request).await?;
        self.read_json(response).await
    }

    /// `POST /api/v1/<path>` with `body` as JSON, for the item or other row at `version`: the server wants it in
    /// `If-Match` as [`ApiClient::patch`] sends it.
    pub async fn post_at_version<T: DeserializeOwned>(
        &self,
        path: &[&str],
        body: &(impl Serialize + ?Sized),
        version: u32,
        credential: &Credential,
    ) -> Result<Fetched<T>, ClientError> {
        let request = credential.apply(
            self.http
                .post(self.api_url(path))
                .header(reqwest::header::IF_MATCH, format!("\"{version}\""))
                .json(body),
        );
        let response = self.send(request).await?;
        self.read_json(response).await
    }

    /// Exchanges an authorization code or a refresh token at `POST /api/v1/oauth/token`.
    pub async fn request_tokens(&self, form: &TokenRequestForm) -> Result<TokenResponseDto, ClientError> {
        let request = self.http.post(self.api_url(&["oauth", "token"])).form(form);
        let response = self.send(request).await?;
        if !response.status().is_success() {
            return Err(self.read_failure(response).await);
        }
        // The body holds the tokens: never logged, never kept in an error.
        self.read_json_with(response, false).await.map(|fetched| fetched.value)
    }

    /// Revokes a token, and the sign-in it belongs to, at `POST /api/v1/oauth/revoke`.
    pub async fn revoke(&self, form: &RevokeRequestForm) -> Result<(), ClientError> {
        let request = self.http.post(self.api_url(&["oauth", "revoke"])).form(form);
        let response = self.send(request).await?;
        if !response.status().is_success() {
            return Err(self.read_failure(response).await);
        }
        Ok(())
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response, ClientError> {
        let request = match &self.time_zone {
            Some(zone) => request.header("Time-Zone", zone),
            None => request,
        };
        let request = match &self.run {
            Some(run) => request.header("Upheap-Run", run),
            None => request,
        };
        let request = match &self.review {
            Some(run) => request.header("Upheap-Review", run),
            None => request,
        };
        let response = request.send().await.map_err(|source| ClientError::Unreachable {
            server: self.server.to_string(),
            source,
        })?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("nowhere")
                .to_owned();
            return Err(ClientError::Redirected {
                server: self.server.to_string(),
                status: response.status(),
                location,
            });
        }
        Ok(response)
    }

    /// The body of a successful response, read as `T`. A failure is read as a problem.
    async fn read_json<T: DeserializeOwned>(&self, response: Response) -> Result<Fetched<T>, ClientError> {
        self.read_json_with(response, true).await
    }

    /// [`ApiClient::read_json`], where `keep_body` says whether the body may be logged and carried in an error. It may
    /// not be when it holds tokens, as an identity provider's token endpoint's does: an answer that can't be read then
    /// has an empty body.
    async fn read_json_with<T: DeserializeOwned>(
        &self,
        response: Response,
        keep_body: bool,
    ) -> Result<Fetched<T>, ClientError> {
        let status = response.status();
        if !status.is_success() {
            return Err(self.read_failure_with(response, keep_body).await);
        }
        let path = response.url().path().to_owned();
        let body = self.read_body(response).await?;
        match serde_json::from_str(&body) {
            Ok(value) => Ok(Fetched { value, body }),
            Err(source) => {
                let body = if keep_body { body } else { String::new() };
                if keep_body {
                    tracing::debug!(%status, path, body, "unreadable response");
                }
                Err(ClientError::Unreadable {
                    status,
                    path,
                    body,
                    source: Some(source),
                })
            }
        }
    }

    /// The error a failed response stands for: an OAuth refusal, a problem, or neither.
    async fn read_failure(&self, response: Response) -> ClientError {
        self.read_failure_with(response, true).await
    }

    /// [`ApiClient::read_failure`], where `keep_body` is as for [`ApiClient::read_json_with`].
    async fn read_failure_with(&self, response: Response, keep_body: bool) -> ClientError {
        let status = response.status();
        let path = response.url().path().to_owned();
        let body = match self.read_body(response).await {
            Ok(body) => body,
            Err(err) => return err,
        };
        if let Ok(problem) = serde_json::from_str::<Problem>(&body) {
            return ClientError::Problem {
                problem: Box::new(problem),
                body: if keep_body { body } else { String::new() },
            };
        }
        // An identity provider's refusal may leave out the description, which the server's never does.
        if let Ok(refusal) = serde_json::from_str::<OAuthRefusal>(&body) {
            return ClientError::OAuthRefused {
                status,
                refusal: Box::new(OAuthErrorDto {
                    error_description: refusal.error_description.unwrap_or_else(|| refusal.error.clone()),
                    error: refusal.error,
                    reason: refusal.reason,
                }),
            };
        }
        let body = if keep_body {
            tracing::debug!(%status, path, body, "unreadable failure");
            body
        } else {
            String::new()
        };
        ClientError::Unreadable {
            status,
            path,
            body,
            source: None,
        }
    }

    /// The body as text. A connection that breaks or times out halfway is the server being out of reach, like one
    /// that never connects.
    async fn read_body(&self, response: Response) -> Result<String, ClientError> {
        response.text().await.map_err(|source| ClientError::Unreachable {
            server: self.server.to_string(),
            source,
        })
    }

    fn api_url(&self, path: &[&str]) -> Url {
        let mut full = vec!["api", "v1"];
        full.extend_from_slice(path);
        self.url_of(&full)
    }

    /// The server's URL with `segments` added to its path, each escaped as needed.
    fn url_of(&self, segments: &[&str]) -> Url {
        let mut url = self.server.clone();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(segments);
        }
        url
    }
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    #[gtest]
    fn a_server_on_this_machine_is_reached_without_a_proxy() -> googletest::Result<()> {
        for local in [
            "http://127.0.0.1:8080",
            "http://localhost:8080",
            "http://[::1]:8080",
            "https://localhost",
        ] {
            expect_that!(uses_proxy(&Url::parse(local)?), eq(false), "{local}");
        }
        expect_that!(uses_proxy(&Url::parse("https://upheap.example.test")?), eq(true));
        Ok(())
    }

    /// The request as it goes out, read off the wire: the test servers in `tests/` read it through hyper, which
    /// would hide a missing header the front end of a deployed server refuses.
    #[gtest]
    #[tokio::test]
    async fn an_empty_post_says_its_length_is_zero() -> googletest::Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let server = Url::parse(&format!("http://{}", listener.local_addr()?))?;
        let answering = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await?;
            let mut head = Vec::new();
            let mut chunk = [0_u8; 1024];
            while !head.windows(4).any(|end| end == b"\r\n\r\n") {
                let read = socket.read(&mut chunk).await?;
                if read == 0 {
                    break;
                }
                head.extend_from_slice(&chunk[..read]);
            }
            socket.write_all(b"HTTP/1.1 204 No Content\r\n\r\n").await?;
            std::io::Result::Ok(String::from_utf8_lossy(&head).to_lowercase())
        });

        ApiClient::new(&HttpClients::default(), server, None, None)?
            .post_empty(
                &["work", "runs", "r", "heartbeat"],
                &Credential::Bearer("token".to_owned()),
            )
            .await?;

        let head = answering.await??;
        expect_that!(head.matches("content-length").count(), eq(1));
        expect_that!(head, contains_substring("content-length: 0\r\n"));
        Ok(())
    }

    #[gtest]
    fn a_client_certificate_changed_on_disk_is_read_again() -> googletest::Result<()> {
        // Arrange: a client built from a good certificate, whose key is then replaced, later, with another key.
        let dir = tempfile::tempdir()?;
        let key = rcgen::KeyPair::generate()?;
        let cert = rcgen::CertificateParams::new(vec!["laptop".to_owned()])?.self_signed(&key)?;
        let identity = ClientIdentity {
            cert: dir.path().join("cert.pem"),
            key: dir.path().join("key.pem"),
        };
        std::fs::write(&identity.cert, cert.pem())?;
        std::fs::write(&identity.key, key.serialize_pem())?;
        let http = HttpClients::default();
        let server = Url::parse("https://upheap.example.test")?;
        verify_that!(http.for_server(&server, Some(&identity)).is_ok(), eq(true))?;

        std::fs::write(&identity.key, rcgen::KeyPair::generate()?.serialize_pem())?;
        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&identity.key)?
            .set_modified(later)?;

        // Act
        let again = http.for_server(&server, Some(&identity));

        // Assert
        verify_that!(again, err(matches_pattern!(ClientError::ClientIdentity { .. })))
    }

    /// What a `GET /api/v1/me` as the holder of `credential` looks like on the wire, lowercased.
    async fn request_head(credential: &Credential) -> googletest::Result<String> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let server = Url::parse(&format!("http://{}", listener.local_addr()?))?;
        let answering = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await?;
            let mut head = Vec::new();
            let mut chunk = [0_u8; 1024];
            while !head.windows(4).any(|end| end == b"\r\n\r\n") {
                let read = socket.read(&mut chunk).await?;
                if read == 0 {
                    break;
                }
                head.extend_from_slice(&chunk[..read]);
            }
            socket
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}")
                .await?;
            std::io::Result::Ok(String::from_utf8_lossy(&head).to_lowercase())
        });

        ApiClient::new(&HttpClients::default(), server, None, None)?
            .get::<serde_json::Value>(&["me"], NO_QUERY, credential)
            .await?;

        Ok(answering.await??)
    }

    #[gtest]
    #[tokio::test]
    async fn a_provider_credential_sends_both_headers_and_no_authorization() -> googletest::Result<()> {
        let credential = Credential::provider("X-Cli-Id-Token", "the-id", Some("x-cli-access-token"), "the-access")?;

        let head = request_head(&credential).await?;

        expect_that!(head, contains_substring("\r\nx-cli-id-token: the-id\r\n"));
        expect_that!(head, contains_substring("\r\nx-cli-access-token: the-access\r\n"));
        expect_that!(head, not(contains_substring("authorization")));
        Ok(())
    }

    #[gtest]
    #[tokio::test]
    async fn a_provider_credential_without_an_access_header_sends_the_id_token_only() -> googletest::Result<()> {
        let credential = Credential::provider("x-cli-id-token", "the-id", None, "the-access")?;

        let head = request_head(&credential).await?;

        expect_that!(head, contains_substring("\r\nx-cli-id-token: the-id\r\n"));
        expect_that!(head, not(contains_substring("the-access")));
        expect_that!(head, not(contains_substring("authorization")));
        Ok(())
    }

    #[gtest]
    fn a_header_that_cant_be_sent_is_refused_without_naming_the_token() {
        expect_that!(
            Credential::provider("not a header", "t", None, "t").err(),
            some(matches_pattern!(ClientError::BadHeader { .. }))
        );
        let refused = Credential::provider("x-id", "line\nbreak", None, "t").err();
        expect_that!(
            refused.map(|err| err.to_string()),
            some(not(contains_substring("break")))
        );
    }
}
