//! Configuration, read once from environment variables at startup and validated before anything else runs.

use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use service::jira::JiraSettings;
use service::oidc::OidcSettings;
use service::proxy_auth::{ProxyAuth, ProxyAuthSettingsError};
use service::scim::ScimSettings;
use service::tick::TickSettings;

use crate::tls::TlsFiles;

/// Every option the server reads. Documented in configuration.md; validated by [`Config::from_env`].
#[derive(Debug)]
pub struct Config {
    /// `DATABASE_URL`, required: `sqlite://path/to/heap.db?mode=rwc`, `mysql://user:pass@host/db` or
    /// `postgres://user:pass@host/db`.
    pub database_url: String,
    /// `DATABASE_MAX_CONNECTIONS`, default `5`: the most database connections this server keeps open. Small, because
    /// on Cloud Run several instances may share one database's connection limit.
    pub database_max_connections: u32,
    /// `DATABASE_CONNECT_DEADLINE_SECS`, default `45`: how long startup keeps new tries at the database coming before
    /// it gives up. A last try and the migrations still fit in the ~60 s the Cloud Run startup probe allows.
    pub database_connect_deadline: Duration,
    /// `BASE_URL`, required: the public URL users open, for example `https://heap.example.com`.
    /// Session cookies are `Secure` unless it starts with `http://`.
    pub base_url: String,
    /// `BIND_ADDR`, default `0.0.0.0:8080`.
    pub bind_addr: SocketAddr,
    /// `TLS_CERT_FILE` and `TLS_KEY_FILE`, both or neither: the PEM certificate chain and private key the server
    /// serves HTTPS with on `BIND_ADDR`. `None` when both are unset or blank: plain HTTP. The files are read at
    /// startup, not here.
    pub tls: Option<TlsFiles>,
    /// `UPHEAP_MAX_CONNECTIONS`, default `512`: the most connections served at once, counted from accept. One past
    /// it is closed at once. Kept under the common 1024-descriptor limit, with room for the database and files.
    pub max_connections: usize,
    /// `UPHEAP_IDLE_TIMEOUT_SECS`, default `620`: how long a connection may go without a request before it is closed;
    /// for HTTP/1 also how long a request's headers may take to arrive. Longer than the 600 s Google's load
    /// balancers keep an idle connection to a backend, so a proxy never sends a request down a connection the server
    /// has just closed; nginx, ALB and Caddy keep theirs for less. A server reached without a proxy should set it
    /// short.
    pub idle_timeout: Duration,
    /// `ALLOW_REGISTRATION`, default `true`.
    pub allow_registration: bool,
    /// `UPHEAP_PASSWORD_SIGN_IN`, default `true`. `false` makes the OpenID Connect provider the only way to sign in.
    pub password_sign_in: bool,
    /// `SESSION_TTL_DAYS`, default `30`.
    pub session_ttl_days: u16,
    /// `UPHEAP_PASSWORD_HASH_LIMIT`, default the number of CPUs: the most password hashes run at once. Each takes
    /// about 19 MiB.
    pub password_hash_limit: NonZeroUsize,
    /// `UPHEAP_DOCUMENT_IMAGE_MAX_BYTES`, default 5 MiB: the most bytes a document image may have.
    pub document_image_max_bytes: u64,
    /// `UPHEAP_DOCUMENT_MAX_IMAGES`, default 20: the most distinct images one document version may reference.
    pub document_max_images: u32,
    /// `UPHEAP_ITEM_MAX_IMAGES`, default 100: the most images one item may store, whether a version names them or not.
    pub item_max_images: u32,
    /// `UPHEAP_ITEM_IMAGES_MAX_BYTES`, default 100 MiB: the most bytes the images of one item may take together.
    pub item_images_max_bytes: u64,
    /// `LOG_FORMAT`: `json` (default) or `pretty`.
    pub log_format: LogFormat,
    /// `UPHEAP_OIDC_ISSUER`, `UPHEAP_OIDC_CLIENT_ID`, `UPHEAP_OIDC_CLIENT_SECRET` and `UPHEAP_OIDC_LABEL`, all or
    /// none, `UPHEAP_OIDC_SCOPES`, default `openid email profile`, `UPHEAP_OIDC_GROUPS_CLAIM`, default `groups`, and
    /// `UPHEAP_OIDC_SUBJECT_CLAIM`, default `sub`, the ID token claim an account is matched on: the provider people
    /// may sign in through, and `UPHEAP_OIDC_PROVIDER_LOGOUT`, default `false`: whether signing out of the web app
    /// also signs out at the provider. No request is made to it at startup.
    pub oidc: Option<OidcSettings>,
    /// `UPHEAP_PROXY_AUTH_HEADER`, `UPHEAP_PROXY_AUTH_ISSUER` and `UPHEAP_PROXY_AUTH_AUDIENCE`, all or none: the header
    /// an SSO proxy in front of the server puts the person's signed ID token in, who issued it and who it is for. `None`
    /// when none is set. The subject and groups claims are `UPHEAP_OIDC_SUBJECT_CLAIM` and `UPHEAP_OIDC_GROUPS_CLAIM`.
    /// `UPHEAP_PROXY_AUTH_LOGOUT_URL`, optional: where Sign out sends the browser. Needs the proxy.
    /// `UPHEAP_PROXY_AUTH_CLI_CLIENT_ID`, optional: the public client of the `upheap` command-line client, whose ID
    /// tokens are accepted too, in `UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER`, default `X-CLI-ID-TOKEN`. Needs the proxy.
    /// `UPHEAP_PROXY_AUTH_CLI_ACCESS_TOKEN_HEADER`, default `X-CLI-ACCESS-TOKEN`, blank for none, and
    /// `UPHEAP_PROXY_AUTH_CLI_SCOPES`, default `openid email profile offline_access`, are published for the client,
    /// and need the client ID.
    /// Excludes the `UPHEAP_OIDC_*` provider, and needs `UPHEAP_PASSWORD_SIGN_IN=false`. No request is made to the
    /// issuer at startup.
    pub proxy_auth: Option<ProxyAuth>,
    /// `UPHEAP_OIDC_GROUP_TEAMS`: a JSON object from team slug to the provider groups whose members the team has.
    /// Empty when unset. Needs the provider or the proxy. The slugs are checked against the teams once the database is up, not here.
    pub group_teams: Vec<(String, Vec<String>)>,
    /// `UPHEAP_SCIM_TOKEN`: the bearer token the provider's SCIM client sends, at least 32 characters. `None` when unset
    /// or blank: the SCIM endpoints aren't served. Needs the provider or the proxy.
    pub scim: Option<ScimSettings>,
    /// `UPHEAP_TICK_TOKEN`: the bearer token a scheduler sends to `POST /internal/tick`, at least 32 characters. `None`
    /// when unset or blank: the endpoint isn't served.
    pub tick: Option<TickSettings>,
    /// `UPHEAP_TICK_INTERVAL_SECS`: how often the server runs the tick itself. `None` when unset: no timer.
    pub tick_interval: Option<Duration>,
    /// `UPHEAP_JIRA_SITE`, `UPHEAP_JIRA_EMAIL`, `UPHEAP_JIRA_API_TOKEN` and `UPHEAP_JIRA_OWNER`, all or none: the Jira
    /// Cloud account the server checks, and who owns the sync. Needs `UPHEAP_TICK_TOKEN` or
    /// `UPHEAP_TICK_INTERVAL_SECS`. No request is made to Jira at startup.
    pub jira: Option<JiraConfig>,
    /// `UPHEAP_OPERATOR_CONTACT`: one line, at most 200 characters, shown wherever the web app or a mail says to ask
    /// whoever runs the server. `None` when unset or blank.
    pub operator_contact: Option<String>,
    /// `MAIL_URL` and `MAIL_FROM`: where mail goes and who it is from. `None` when `MAIL_URL` is unset: mail is off.
    pub mail: Option<Arc<mail::Mailer>>,
}

/// The Jira account the operator set up.
#[derive(Debug)]
pub struct JiraConfig {
    /// The settings the use cases take. Its `Debug` hides the API token.
    pub settings: JiraSettings,
    /// `UPHEAP_JIRA_OWNER`: the email of the person who owns the sync. Validated and kept, but nothing reads it
    /// until heaps can be linked.
    #[allow(dead_code, reason = "validated at startup; the use that reads it comes with linking")]
    pub owner: String,
}

/// The URL schemes of the databases the server can use. sqlx takes both spellings of Postgres's.
const DATABASE_SCHEMES: [&str; 4] = ["sqlite:", "mysql://", "postgres://", "postgresql://"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFormat {
    Json,
    Pretty,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let required = |name: &str| {
            lookup(name)
                .filter(|v| !v.trim().is_empty())
                .with_context(|| format!("{name} is required"))
        };
        let database_url = required("DATABASE_URL")?;
        if !DATABASE_SCHEMES.iter().any(|scheme| database_url.starts_with(scheme)) {
            bail!("DATABASE_URL must start with sqlite:, mysql://, postgres:// or postgresql://");
        }
        let database_max_connections = match lookup("DATABASE_MAX_CONNECTIONS") {
            None => 5,
            Some(raw) => raw
                .parse()
                .ok()
                .filter(|n| *n >= 1)
                .context("DATABASE_MAX_CONNECTIONS must be a whole number, at least 1")?,
        };
        let database_connect_deadline = match lookup("DATABASE_CONNECT_DEADLINE_SECS") {
            None => Duration::from_secs(45),
            Some(raw) => Duration::from_secs(
                raw.parse()
                    .context("DATABASE_CONNECT_DEADLINE_SECS must be a whole number of seconds")?,
            ),
        };
        let base_url = required("BASE_URL")?.trim_end_matches('/').to_owned();
        if !(base_url.starts_with("https://") || base_url.starts_with("http://")) {
            bail!("BASE_URL must start with https:// or http://");
        }
        let bind_addr = lookup("BIND_ADDR")
            .unwrap_or_else(|| "0.0.0.0:8080".to_owned())
            .parse()
            .context("BIND_ADDR must be an address such as 0.0.0.0:8080")?;
        let tls = tls_files(&lookup)?;
        let max_connections = positive_number(&lookup, "UPHEAP_MAX_CONNECTIONS", 512)?;
        let idle_timeout = Duration::from_secs(positive_number::<u64>(&lookup, "UPHEAP_IDLE_TIMEOUT_SECS", 620)?);
        let allow_registration = match lookup("ALLOW_REGISTRATION").as_deref() {
            None | Some("true") => true,
            Some("false") => false,
            Some(other) => bail!("ALLOW_REGISTRATION must be true or false, not {other:?}"),
        };
        let password_sign_in = match lookup("UPHEAP_PASSWORD_SIGN_IN").as_deref() {
            None | Some("true") => true,
            Some("false") => false,
            Some(other) => bail!("UPHEAP_PASSWORD_SIGN_IN must be true or false, not {other:?}"),
        };
        let session_ttl_days = match lookup("SESSION_TTL_DAYS") {
            None => 30,
            Some(raw) => raw
                .parse()
                .ok()
                .filter(|d| *d >= 1)
                .context("SESSION_TTL_DAYS must be a whole number of days, at least 1")?,
        };
        let password_hash_limit = match lookup("UPHEAP_PASSWORD_HASH_LIMIT") {
            None => std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN),
            Some(raw) => raw
                .parse()
                .ok()
                .context("UPHEAP_PASSWORD_HASH_LIMIT must be a whole number, at least 1")?,
        };
        let document_image_max_bytes = positive_number(&lookup, "UPHEAP_DOCUMENT_IMAGE_MAX_BYTES", 5 * 1024 * 1024)?;
        let document_max_images = positive_number(&lookup, "UPHEAP_DOCUMENT_MAX_IMAGES", 20)?;
        let item_max_images = positive_number(&lookup, "UPHEAP_ITEM_MAX_IMAGES", 100)?;
        let item_images_max_bytes = positive_number(&lookup, "UPHEAP_ITEM_IMAGES_MAX_BYTES", 100 * 1024 * 1024)?;
        let log_format = match lookup("LOG_FORMAT").as_deref() {
            None | Some("json") => LogFormat::Json,
            Some("pretty") => LogFormat::Pretty,
            Some(other) => bail!("LOG_FORMAT must be json or pretty, not {other:?}"),
        };
        let oidc = oidc_settings(&lookup, &base_url)?;
        let proxy_auth = proxy_auth_settings(&lookup)?;
        if let Some(claim) =
            subject_claim(oidc.as_ref(), proxy_auth.as_ref()).filter(|claim| EDITABLE_CLAIMS.contains(claim))
        {
            bail!(
                "UPHEAP_OIDC_SUBJECT_CLAIM can't be {claim:?}: a person who can change it at the provider would sign in as whoever has that value; use sub, or oid for Microsoft Entra ID (accounts matched on {claim:?} so far won't be found under the new claim)"
            );
        }
        if proxy_auth.is_some() {
            if oidc.is_some() {
                bail!("set either the UPHEAP_OIDC_* provider or UPHEAP_PROXY_AUTH_*, not both");
            }
            if password_sign_in {
                bail!(
                    "UPHEAP_PROXY_AUTH_* needs UPHEAP_PASSWORD_SIGN_IN=false: behind the proxy every browser request is signed in from the header"
                );
            }
        }
        if !password_sign_in && oidc.is_none() && proxy_auth.is_none() {
            bail!(
                "UPHEAP_PASSWORD_SIGN_IN=false needs an OpenID Connect provider or a sign-on proxy: set the UPHEAP_OIDC_* or UPHEAP_PROXY_AUTH_* variables, or nobody can sign in"
            );
        }
        let logout_url = lookup("UPHEAP_PROXY_AUTH_LOGOUT_URL")
            .map(|url| url.trim().to_owned())
            .filter(|url| !url.is_empty());
        if let Some(url) = &logout_url {
            let absolute = url::Url::parse(url).is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https"));
            ensure!(
                absolute,
                "UPHEAP_PROXY_AUTH_LOGOUT_URL must be an absolute http or https URL, not {url:?}"
            );
        }
        let proxy_auth = match (proxy_auth, logout_url) {
            (Some(proxy), Some(url)) => Some(proxy.with_logout_url(&url)),
            (None, Some(_)) => bail!(
                "UPHEAP_PROXY_AUTH_LOGOUT_URL is set, but there is no sign-on proxy: it needs UPHEAP_PROXY_AUTH_HEADER"
            ),
            (proxy, None) => proxy,
        };
        let proxy_auth = proxy_cli_settings(&lookup, proxy_auth)?;
        let has_provider = oidc.is_some() || proxy_auth.is_some();
        let provider_logout = provider_logout(&lookup, oidc.is_some())?;
        let oidc = oidc.map(|oidc| oidc.with_provider_logout(provider_logout));
        let group_teams = group_teams(&lookup, has_provider)?;
        let scim = scim_settings(&lookup, has_provider, &base_url)?;
        let tick = tick_settings(&lookup)?;
        let tick_interval = tick_interval(&lookup)?;
        let jira = jira_config(&lookup)?;
        if jira.is_some() && tick.is_none() && tick_interval.is_none() {
            bail!(
                "UPHEAP_JIRA_SITE is set, but nothing runs the tick: set UPHEAP_TICK_TOKEN (for a scheduler) or UPHEAP_TICK_INTERVAL_SECS (for an in-process timer)"
            );
        }
        let operator_contact = operator_contact(&lookup)?;
        let mail = match lookup("MAIL_URL").filter(|v| !v.trim().is_empty()) {
            None => None,
            Some(url) => {
                let from = lookup("MAIL_FROM")
                    .filter(|v| !v.trim().is_empty())
                    .context("MAIL_FROM is required when MAIL_URL is set")?;
                // The errors don't repeat the URL, so none of them holds the SMTP password.
                let mailer = mail::Mailer::new(url.trim(), from.trim()).map_err(|error| match error {
                    mail::MailerError::InvalidSender(_) => anyhow::Error::new(error)
                        .context("MAIL_FROM must be an address such as \"Upheap <upheap@example.com>\""),
                    mail::MailerError::InvalidUrl(_) => anyhow::Error::new(error).context("MAIL_URL"),
                })?;
                Some(Arc::new(mailer))
            }
        };
        Ok(Self {
            database_url,
            database_max_connections,
            database_connect_deadline,
            base_url,
            bind_addr,
            tls,
            max_connections,
            idle_timeout,
            allow_registration,
            password_sign_in,
            session_ttl_days,
            password_hash_limit,
            document_image_max_bytes,
            document_max_images,
            item_max_images,
            item_images_max_bytes,
            log_format,
            oidc,
            proxy_auth,
            group_teams,
            scim,
            tick,
            tick_interval,
            jira,
            operator_contact,
            mail,
        })
    }

    /// What the server logs at startup about settings that work but are unsafe. Each is a separate entry.
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        let claim = subject_claim(self.oidc.as_ref(), self.proxy_auth.as_ref());
        if let Some(claim) = claim.filter(|claim| !matches!(*claim, "sub" | "oid")) {
            warnings.push(format!(
                "UPHEAP_OIDC_SUBJECT_CLAIM is {claim:?}: if a person can change that claim at the provider they would sign in as someone else; use sub, or oid for Microsoft Entra ID"
            ));
        }
        // Reset, confirmation and email change links are only mailed while passwords can be used.
        if self.https()
            && self.password_sign_in
            && let Some(mail) = self.mail.as_ref().filter(|mail| mail.is_local())
        {
            warnings.push(format!(
                "MAIL_URL is {}: every password reset, address confirmation and email change link is written there, not sent, and anyone who can read it can take over those accounts; set an smtps:// or smtp:// URL",
                mail.describe()
            ));
        }
        warnings
    }

    /// Whether the base URL is `https://`: cookies are marked secure, and browsers are told to use HTTPS for the host.
    pub fn https(&self) -> bool {
        !self.base_url.starts_with("http://")
    }
}

/// The claim accounts are matched on: the provider's or the proxy's, whichever is set.
fn subject_claim<'a>(oidc: Option<&'a OidcSettings>, proxy_auth: Option<&'a ProxyAuth>) -> Option<&'a str> {
    oidc.map(OidcSettings::subject_claim)
        .or_else(|| proxy_auth.map(ProxyAuth::subject_claim))
}

/// Subject claims a person can usually change at the provider: matching an account on one lets them sign in as
/// whoever has that value.
const EDITABLE_CLAIMS: [&str; 5] = ["email", "preferred_username", "upn", "name", "nickname"];

/// Refuses an `http://` issuer unless its host is loopback: discovery and the signing keys would be fetched in clear.
/// Other schemes and values that don't parse are left to the settings constructors.
fn check_issuer(name: &str, issuer: &str) -> anyhow::Result<()> {
    let Ok(url) = url::Url::parse(issuer) else {
        return Ok(());
    };
    let loopback = match url.host() {
        Some(url::Host::Domain(domain)) => domain == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    ensure!(
        url.scheme() != "http" || loopback,
        "{name} is {issuer:?}: discovery and the signing keys would be fetched in clear, so someone on the network could supply the keys; use https://"
    );
    Ok(())
}

/// The certificate and key files, trimmed: none when `TLS_CERT_FILE` and `TLS_KEY_FILE` are both unset or blank, and an
/// error naming the missing one when only one is set.
fn tls_files(lookup: &impl Fn(&str) -> Option<String>) -> anyhow::Result<Option<TlsFiles>> {
    let value = |name: &str| {
        lookup(name)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    match (value("TLS_CERT_FILE"), value("TLS_KEY_FILE")) {
        (None, None) => Ok(None),
        (Some(cert), Some(key)) => Ok(Some(TlsFiles {
            cert: cert.into(),
            key: key.into(),
        })),
        (Some(_), None) => bail!("TLS_KEY_FILE is required when TLS_CERT_FILE is set"),
        (None, Some(_)) => bail!("TLS_CERT_FILE is required when TLS_KEY_FILE is set"),
    }
}

/// The positive whole number in `name`, or `default` when it is unset.
fn positive_number<T: std::str::FromStr + PartialOrd + From<u8>>(
    lookup: &impl Fn(&str) -> Option<String>,
    name: &str,
    default: T,
) -> anyhow::Result<T> {
    match lookup(name) {
        None => Ok(default),
        Some(raw) => raw
            .parse()
            .ok()
            .filter(|value| *value >= T::from(1))
            .with_context(|| format!("{name} must be a whole number, at least 1")),
    }
}

/// The OpenID Connect provider: none when none of its four required variables is set, and an error naming each one
/// that is missing when only some are. `UPHEAP_OIDC_SCOPES` alone is ignored.
fn oidc_settings(lookup: &impl Fn(&str) -> Option<String>, base_url: &str) -> anyhow::Result<Option<OidcSettings>> {
    const REQUIRED: [&str; 4] = [
        "UPHEAP_OIDC_ISSUER",
        "UPHEAP_OIDC_CLIENT_ID",
        "UPHEAP_OIDC_CLIENT_SECRET",
        "UPHEAP_OIDC_LABEL",
    ];
    let Some([issuer, client_id, client_secret, label]) = all_or_none(lookup, REQUIRED)? else {
        return Ok(None);
    };
    let scopes = lookup("UPHEAP_OIDC_SCOPES").unwrap_or_else(|| "openid email profile".to_owned());
    check_issuer("UPHEAP_OIDC_ISSUER", &issuer)?;
    // The issuer is kept as given: the ID token's `iss` must equal it byte for byte.
    let settings = OidcSettings::new(&issuer, &client_id, &client_secret, &label, &scopes, base_url)
        .context("UPHEAP_OIDC_ISSUER, UPHEAP_OIDC_LABEL or BASE_URL is not usable for the OpenID Connect provider")?
        .with_groups_claim(&lookup("UPHEAP_OIDC_GROUPS_CLAIM").unwrap_or_default())
        .with_subject_claim(&lookup("UPHEAP_OIDC_SUBJECT_CLAIM").unwrap_or_default());
    Ok(Some(settings))
}

/// The values of the variables `names`, which go together: none when none is set (or all are blank), and an error
/// naming each one that is missing when only some are.
fn all_or_none<const N: usize>(
    lookup: &impl Fn(&str) -> Option<String>,
    names: [&str; N],
) -> anyhow::Result<Option<[String; N]>> {
    let values = names.map(|name| lookup(name).filter(|value| !value.trim().is_empty()));
    let Some(set) = names
        .iter()
        .zip(&values)
        .find(|(_, value)| value.is_some())
        .map(|(name, _)| *name)
    else {
        return Ok(None);
    };
    let missing: Vec<_> = names
        .iter()
        .zip(&values)
        .filter(|(_, value)| value.is_none())
        .map(|(name, _)| format!("{name} is required when {set} is set"))
        .collect();
    if !missing.is_empty() {
        bail!("{}", missing.join("; "));
    }
    Ok(Some(values.map(Option::unwrap_or_default)))
}

/// The sign-on proxy: none when `UPHEAP_PROXY_AUTH_HEADER` is unset or blank, and an error naming each of the three
/// variables that is missing when only some are set.
fn proxy_auth_settings(lookup: &impl Fn(&str) -> Option<String>) -> anyhow::Result<Option<ProxyAuth>> {
    const REQUIRED: [&str; 3] = [
        "UPHEAP_PROXY_AUTH_HEADER",
        "UPHEAP_PROXY_AUTH_ISSUER",
        "UPHEAP_PROXY_AUTH_AUDIENCE",
    ];
    let Some([header, issuer, audience]) = all_or_none(lookup, REQUIRED)? else {
        return Ok(None);
    };
    check_issuer("UPHEAP_PROXY_AUTH_ISSUER", &issuer)?;
    // The issuer is kept as given: the ID token's `iss` must equal it byte for byte.
    let settings = ProxyAuth::new(&header, &issuer, &audience)
        .context("UPHEAP_PROXY_AUTH_HEADER or UPHEAP_PROXY_AUTH_ISSUER is not usable")?
        .with_groups_claim(&lookup("UPHEAP_OIDC_GROUPS_CLAIM").unwrap_or_default())
        .with_subject_claim(&lookup("UPHEAP_OIDC_SUBJECT_CLAIM").unwrap_or_default());
    Ok(Some(settings))
}

/// Turns on the command-line client's sign-in at the proxy when `UPHEAP_PROXY_AUTH_CLI_CLIENT_ID` is set, and is an
/// error when it is set without the proxy, or when one of the other `UPHEAP_PROXY_AUTH_CLI_*` variables is set without
/// it.
fn proxy_cli_settings(
    lookup: &impl Fn(&str) -> Option<String>,
    proxy: Option<ProxyAuth>,
) -> anyhow::Result<Option<ProxyAuth>> {
    let read = |name: &str| lookup(name).filter(|value| !value.trim().is_empty());
    let client_id = read("UPHEAP_PROXY_AUTH_CLI_CLIENT_ID");
    let id_token_header = read("UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER");
    let access_token_header = lookup("UPHEAP_PROXY_AUTH_CLI_ACCESS_TOKEN_HEADER");
    let scopes = read("UPHEAP_PROXY_AUTH_CLI_SCOPES");
    let Some(client_id) = client_id else {
        for (name, set) in [
            ("UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER", id_token_header.is_some()),
            (
                "UPHEAP_PROXY_AUTH_CLI_ACCESS_TOKEN_HEADER",
                access_token_header
                    .as_deref()
                    .is_some_and(|value| !value.trim().is_empty()),
            ),
            ("UPHEAP_PROXY_AUTH_CLI_SCOPES", scopes.is_some()),
        ] {
            ensure!(
                !set,
                "{name} is set, but CLI sign-in is off: it needs UPHEAP_PROXY_AUTH_CLI_CLIENT_ID"
            );
        }
        return Ok(proxy);
    };
    let Some(proxy) = proxy else {
        bail!(
            "UPHEAP_PROXY_AUTH_CLI_CLIENT_ID is set, but there is no sign-on proxy: it needs UPHEAP_PROXY_AUTH_HEADER"
        );
    };
    let access_token_header = match access_token_header.as_deref().map(str::trim) {
        None => Some("X-CLI-ACCESS-TOKEN"),
        Some("") => None,
        Some(name) => Some(name),
    };
    let id_token_header = id_token_header.as_deref().map_or("X-CLI-ID-TOKEN", str::trim);
    let scopes = scopes
        .as_deref()
        .map_or("openid email profile offline_access", str::trim);
    ensure!(
        scopes.split_whitespace().any(|scope| scope == "openid"),
        "UPHEAP_PROXY_AUTH_CLI_SCOPES must include the openid scope, or the client gets no ID token"
    );
    let proxy = proxy
        .with_cli(client_id.trim(), id_token_header, access_token_header, scopes)
        .map_err(|error| {
            let context = match error {
                ProxyAuthSettingsError::CliIdTokenHeader(_) => {
                    "UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER is not a valid header name"
                }
                ProxyAuthSettingsError::CliIdTokenHeaderReserved | ProxyAuthSettingsError::CliIdTokenHeaderIsProxys => {
                    "UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER can't be used"
                }
                ProxyAuthSettingsError::CliClientIdIsProxys => {
                    "UPHEAP_PROXY_AUTH_CLI_CLIENT_ID can't be UPHEAP_PROXY_AUTH_AUDIENCE: the command-line client needs \
                     its own public client"
                }
                _ => "UPHEAP_PROXY_AUTH_CLI_ACCESS_TOKEN_HEADER is not a valid header name",
            };
            anyhow::Error::new(error).context(context)
        })?;
    Ok(Some(proxy))
}

/// Whether requests may come only from inside a private network: `addr` is loopback or private (10/8, 172.16/12,
/// 192.168/16, or an IPv6 unique local address). The unspecified address, which listens everywhere, is not.
pub fn is_private_bind(addr: &SocketAddr) -> bool {
    match addr.ip() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    }
}

/// Whether `UPHEAP_OIDC_PROVIDER_LOGOUT` is on: off when unset or blank, and an error when it is neither `true` nor
/// `false`, or is `true` without a provider.
fn provider_logout(lookup: &impl Fn(&str) -> Option<String>, has_provider: bool) -> anyhow::Result<bool> {
    const NAME: &str = "UPHEAP_OIDC_PROVIDER_LOGOUT";
    match lookup(NAME).as_deref().map(str::trim) {
        None | Some("" | "false") => Ok(false),
        Some("true") if has_provider => Ok(true),
        Some("true") => bail!("{NAME} is set, but there is no OpenID Connect provider to sign out of"),
        Some(other) => bail!("{NAME} must be true or false, not {other:?}"),
    }
}

/// The map from team slug to provider groups: none when `UPHEAP_OIDC_GROUP_TEAMS` is unset or blank, and an error
/// when it is set without a provider or proxy, isn't a JSON object of arrays of strings, or gives a team no group (which
/// would take every member out at their next sign-in).
fn group_teams(
    lookup: &impl Fn(&str) -> Option<String>,
    has_provider: bool,
) -> anyhow::Result<Vec<(String, Vec<String>)>> {
    const NAME: &str = "UPHEAP_OIDC_GROUP_TEAMS";
    let Some(raw) = lookup(NAME).filter(|value| !value.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    if !has_provider {
        bail!(
            "{NAME} is set, but there is no provider to read groups from: it needs the UPHEAP_OIDC_* provider or UPHEAP_PROXY_AUTH_*"
        );
    }
    let shape = || format!("{NAME} must be a JSON object from team slug to a list of provider groups");
    let serde_json::Value::Object(map) = serde_json::from_str(&raw).with_context(shape)? else {
        bail!("{}", shape());
    };
    map.into_iter()
        .map(|(slug, value)| {
            let groups: Vec<String> = serde_json::from_value(value).with_context(shape)?;
            if groups.is_empty() {
                bail!("{NAME} gives the team {slug:?} no group");
            }
            Ok((slug, groups))
        })
        .collect()
}

/// The operator's contact line, trimmed: none when `UPHEAP_OPERATOR_CONTACT` is unset or blank, and an error when it is
/// longer than [`MAX_OPERATOR_CONTACT`] characters.
fn operator_contact(lookup: &impl Fn(&str) -> Option<String>) -> anyhow::Result<Option<String>> {
    const NAME: &str = "UPHEAP_OPERATOR_CONTACT";
    let Some(contact) = lookup(NAME)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    if contact.chars().count() > MAX_OPERATOR_CONTACT {
        bail!("{NAME} must be at most {MAX_OPERATOR_CONTACT} characters");
    }
    Ok(Some(contact))
}

/// The longest `UPHEAP_OPERATOR_CONTACT`: a line, not a page, on every screen that shows it.
const MAX_OPERATOR_CONTACT: usize = 200;

/// The SCIM access: none when `UPHEAP_SCIM_TOKEN` is unset or blank, and an error when it is set without a provider
/// or proxy, or is shorter than [`SCIM_TOKEN_MIN_CHARS`]. The token is never in the error.
fn scim_settings(
    lookup: &impl Fn(&str) -> Option<String>,
    has_provider: bool,
    base_url: &str,
) -> anyhow::Result<Option<ScimSettings>> {
    const NAME: &str = "UPHEAP_SCIM_TOKEN";
    let Some(token) = lookup(NAME)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    if !has_provider {
        bail!(
            "{NAME} is set, but there is no provider whose people it could provision: it needs the UPHEAP_OIDC_* provider or UPHEAP_PROXY_AUTH_*"
        );
    }
    if token.chars().count() < SCIM_TOKEN_MIN_CHARS {
        bail!("{NAME} must be at least {SCIM_TOKEN_MIN_CHARS} characters");
    }
    Ok(Some(ScimSettings::new(&token, base_url)))
}

/// The tick's access: none when `UPHEAP_TICK_TOKEN` is unset or blank, and an error when it is shorter than
/// [`SCIM_TOKEN_MIN_CHARS`]. The token is never in the error.
fn tick_settings(lookup: &impl Fn(&str) -> Option<String>) -> anyhow::Result<Option<TickSettings>> {
    const NAME: &str = "UPHEAP_TICK_TOKEN";
    let Some(token) = lookup(NAME)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    if token.chars().count() < SCIM_TOKEN_MIN_CHARS {
        bail!("{NAME} must be at least {SCIM_TOKEN_MIN_CHARS} characters");
    }
    Ok(Some(TickSettings::new(&token)))
}

/// How often the server runs the tick itself: none when `UPHEAP_TICK_INTERVAL_SECS` is unset.
fn tick_interval(lookup: &impl Fn(&str) -> Option<String>) -> anyhow::Result<Option<Duration>> {
    const NAME: &str = "UPHEAP_TICK_INTERVAL_SECS";
    if lookup(NAME).is_none() {
        return Ok(None);
    }
    Ok(Some(Duration::from_secs(positive_number(lookup, NAME, 1)?)))
}

/// The Jira account: none when none of its four variables is set, and an error naming each one that is missing when
/// only some are. The API token is never in an error.
fn jira_config(lookup: &impl Fn(&str) -> Option<String>) -> anyhow::Result<Option<JiraConfig>> {
    const REQUIRED: [&str; 4] = [
        "UPHEAP_JIRA_SITE",
        "UPHEAP_JIRA_EMAIL",
        "UPHEAP_JIRA_API_TOKEN",
        "UPHEAP_JIRA_OWNER",
    ];
    let Some([site, email, api_token, owner]) = all_or_none(lookup, REQUIRED)? else {
        return Ok(None);
    };
    let site = url::Url::parse(site.trim())
        .ok()
        .filter(|site| {
            // The site is the whole address: a path, a query or a name and password in it would end up in every
            // request's URL, and in what the API shows of the site.
            site.scheme() == "https"
                && site.host().is_some()
                && site.path() == "/"
                && site.query().is_none()
                && site.fragment().is_none()
                && site.username().is_empty()
                && site.password().is_none()
        })
        .context("UPHEAP_JIRA_SITE must be the Jira Cloud address, such as https://example.atlassian.net")?;
    let owner = owner.trim().to_owned();
    ensure!(owner.contains('@'), "UPHEAP_JIRA_OWNER must be an email address");
    let key = site.as_str().to_owned();
    let client = jira::Client::new(site, email.trim().to_owned(), api_token.trim().to_owned())
        .context("UPHEAP_JIRA_SITE can't be used")?;
    Ok(Some(JiraConfig {
        settings: JiraSettings::new(Arc::new(client), key),
        owner,
    }))
}

/// The shortest `UPHEAP_SCIM_TOKEN`: `openssl rand -hex 32` makes 64.
const SCIM_TOKEN_MIN_CHARS: usize = 32;

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn config(vars: &[(&str, &str)]) -> anyhow::Result<Config> {
        let vars: HashMap<String, String> = vars.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        Config::from_lookup(|name| vars.get(name).cloned())
    }

    #[test]
    fn requires_database_and_base_url() {
        assert!(config(&[("BASE_URL", "https://x")]).is_err());
        assert!(config(&[("DATABASE_URL", "sqlite://x.db")]).is_err());
    }

    #[test]
    fn defaults_are_secure() -> anyhow::Result<()> {
        let config = config(&[
            ("DATABASE_URL", "sqlite://x.db"),
            ("BASE_URL", "https://heap.example.com/"),
        ])?;
        assert!(config.https());
        assert_eq!(config.base_url, "https://heap.example.com");
        assert_eq!(config.log_format, LogFormat::Json);
        Ok(())
    }

    #[test]
    fn rejects_unknown_values() {
        let base = [("DATABASE_URL", "sqlite://x.db"), ("BASE_URL", "https://x")];
        assert!(config(&[base[0], base[1], ("ALLOW_REGISTRATION", "yes")]).is_err());
        assert!(config(&[base[0], base[1], ("DATABASE_URL", "mssql://x")]).is_err());
        assert!(config(&[base[0], base[1], ("DATABASE_MAX_CONNECTIONS", "0")]).is_err());
        assert!(config(&[base[0], base[1], ("DATABASE_MAX_CONNECTIONS", "five")]).is_err());
        assert!(config(&[base[0], base[1], ("DATABASE_CONNECT_DEADLINE_SECS", "1m")]).is_err());
        assert!(config(&[base[0], base[1], ("UPHEAP_PASSWORD_HASH_LIMIT", "0")]).is_err());
        assert!(config(&[base[0], base[1], ("UPHEAP_PASSWORD_HASH_LIMIT", "two")]).is_err());
    }

    #[test]
    fn sets_the_pool_size() -> anyhow::Result<()> {
        let base = [("DATABASE_URL", "sqlite://x.db"), ("BASE_URL", "https://x")];
        assert_eq!(config(&base)?.database_max_connections, 5);
        let config = config(&[base[0], base[1], ("DATABASE_MAX_CONNECTIONS", "20")])?;
        assert_eq!(config.database_max_connections, 20);
        Ok(())
    }

    #[test]
    fn sets_the_connection_cap() -> anyhow::Result<()> {
        let base = [("DATABASE_URL", "sqlite://x.db"), ("BASE_URL", "https://x")];
        assert_eq!(config(&base)?.max_connections, 512);
        let config = config(&[base[0], base[1], ("UPHEAP_MAX_CONNECTIONS", "64")])?;
        assert_eq!(config.max_connections, 64);
        Ok(())
    }

    #[test]
    fn sets_the_idle_timeout() -> anyhow::Result<()> {
        let base = [("DATABASE_URL", "sqlite://x.db"), ("BASE_URL", "https://x")];
        assert_eq!(config(&base)?.idle_timeout, Duration::from_secs(620));
        let config = config(&[base[0], base[1], ("UPHEAP_IDLE_TIMEOUT_SECS", "10")])?;
        assert_eq!(config.idle_timeout, Duration::from_secs(10));
        Ok(())
    }

    #[test]
    fn sets_the_password_hash_limit() -> anyhow::Result<()> {
        let base = [("DATABASE_URL", "sqlite://x.db"), ("BASE_URL", "https://x")];
        let config = config(&[base[0], base[1], ("UPHEAP_PASSWORD_HASH_LIMIT", "3")])?;
        assert_eq!(config.password_hash_limit.get(), 3);
        Ok(())
    }

    #[test]
    fn sets_the_connect_deadline() -> anyhow::Result<()> {
        let base = [("DATABASE_URL", "sqlite://x.db"), ("BASE_URL", "https://x")];
        assert_eq!(config(&base)?.database_connect_deadline, Duration::from_secs(45));
        let config = config(&[base[0], base[1], ("DATABASE_CONNECT_DEADLINE_SECS", "0")])?;
        assert_eq!(config.database_connect_deadline, Duration::ZERO);
        Ok(())
    }

    #[test]
    fn sets_the_document_image_limits() -> anyhow::Result<()> {
        let base = [("DATABASE_URL", "sqlite://x.db"), ("BASE_URL", "https://x")];
        let defaults = config(&base)?;
        assert_eq!(defaults.document_image_max_bytes, 5_242_880);
        assert_eq!(defaults.document_max_images, 20);
        assert_eq!(defaults.item_max_images, 100);
        assert_eq!(defaults.item_images_max_bytes, 104_857_600);
        let set = config(&[
            base[0],
            base[1],
            ("UPHEAP_DOCUMENT_IMAGE_MAX_BYTES", "1000"),
            ("UPHEAP_DOCUMENT_MAX_IMAGES", "3"),
            ("UPHEAP_ITEM_MAX_IMAGES", "7"),
            ("UPHEAP_ITEM_IMAGES_MAX_BYTES", "2000"),
        ])?;
        assert_eq!(set.document_image_max_bytes, 1000);
        assert_eq!(set.document_max_images, 3);
        assert_eq!(set.item_max_images, 7);
        assert_eq!(set.item_images_max_bytes, 2000);
        for (name, value) in [
            ("UPHEAP_DOCUMENT_IMAGE_MAX_BYTES", "0"),
            ("UPHEAP_DOCUMENT_IMAGE_MAX_BYTES", "5MB"),
            ("UPHEAP_DOCUMENT_MAX_IMAGES", "0"),
            ("UPHEAP_DOCUMENT_MAX_IMAGES", "-1"),
            ("UPHEAP_DOCUMENT_MAX_IMAGES", "many"),
            ("UPHEAP_ITEM_MAX_IMAGES", "0"),
            ("UPHEAP_ITEM_MAX_IMAGES", "many"),
            ("UPHEAP_ITEM_IMAGES_MAX_BYTES", "0"),
            ("UPHEAP_ITEM_IMAGES_MAX_BYTES", "100MB"),
        ] {
            let error = config(&[base[0], base[1], (name, value)]).expect_err("refused");
            assert!(error.to_string().contains(name), "{error}");
        }
        Ok(())
    }

    #[test]
    fn mail_is_off_without_settings_and_on_with_both() -> anyhow::Result<()> {
        let base = [("DATABASE_URL", "sqlite://x.db"), ("BASE_URL", "https://x")];
        assert!(config(&base)?.mail.is_none());
        assert!(
            config(&[base[0], base[1], ("MAIL_FROM", "u@example.com")])?
                .mail
                .is_none()
        );
        let on = config(&[
            base[0],
            base[1],
            ("MAIL_URL", "log:"),
            ("MAIL_FROM", "Upheap <u@example.com>"),
        ])?;
        assert_eq!(on.mail.map(|m| m.describe().to_owned()).as_deref(), Some("log:"));
        Ok(())
    }

    #[test]
    fn mail_url_needs_a_sender_and_a_bad_one_doesnt_leak_the_password() {
        let base = [("DATABASE_URL", "sqlite://x.db"), ("BASE_URL", "https://x")];
        assert!(config(&[base[0], base[1], ("MAIL_URL", "log:")]).is_err());
        let error = config(&[
            base[0],
            base[1],
            ("MAIL_URL", "ftp://u:s3cret@smtp.example.com"),
            ("MAIL_FROM", "u@example.com"),
        ])
        .expect_err("an unknown scheme is rejected");
        assert!(!format!("{error:#}").contains("s3cret"));
    }

    #[test]
    fn tls_needs_both_files_or_neither() -> anyhow::Result<()> {
        assert!(config(&BASE)?.tls.is_none());
        let only_cert = config(&[BASE[0], BASE[1], ("TLS_CERT_FILE", "/c.pem")]).expect_err("the key is missing");
        assert!(format!("{only_cert:#}").contains("TLS_KEY_FILE is required when TLS_CERT_FILE is set"));
        let only_key = config(&[BASE[0], BASE[1], ("TLS_KEY_FILE", "/k.pem")]).expect_err("the certificate is missing");
        assert!(format!("{only_key:#}").contains("TLS_CERT_FILE is required when TLS_KEY_FILE is set"));
        let both = config(&[
            BASE[0],
            BASE[1],
            ("TLS_CERT_FILE", " /c.pem "),
            ("TLS_KEY_FILE", "/k.pem"),
        ])?;
        assert_eq!(
            both.tls,
            Some(TlsFiles {
                cert: "/c.pem".into(),
                key: "/k.pem".into()
            })
        );
        Ok(())
    }

    #[test]
    fn accepts_postgres() -> anyhow::Result<()> {
        for url in [
            "postgres://u:p@db.example.com/heap",
            "postgresql://u:p@db.example.com/heap",
        ] {
            let config = config(&[("DATABASE_URL", url), ("BASE_URL", "https://x")])?;
            assert_eq!(config.database_url, url);
            assert_eq!(config.database_max_connections, 5);
        }
        Ok(())
    }

    const BASE: [(&str, &str); 2] = [("DATABASE_URL", "sqlite://x.db"), ("BASE_URL", "https://x")];
    const OIDC: [(&str, &str); 4] = [
        ("UPHEAP_OIDC_ISSUER", "https://idp.example.com/"),
        ("UPHEAP_OIDC_CLIENT_ID", "upheap"),
        ("UPHEAP_OIDC_CLIENT_SECRET", "s3cret"),
        ("UPHEAP_OIDC_LABEL", " Acme SSO "),
    ];

    #[test]
    fn has_no_provider_unless_one_is_set() -> anyhow::Result<()> {
        assert!(config(&BASE)?.oidc.is_none());
        let scopes_only = [BASE[0], BASE[1], ("UPHEAP_OIDC_SCOPES", "openid email")];
        assert!(config(&scopes_only)?.oidc.is_none());
        Ok(())
    }

    #[test]
    fn reads_whether_passwords_sign_in() -> anyhow::Result<()> {
        let with_provider: Vec<_> = BASE.iter().chain(&OIDC).copied().collect();
        assert!(config(&BASE)?.password_sign_in);
        for (value, expected) in [("true", true), ("false", false)] {
            let vars: Vec<_> = with_provider
                .iter()
                .copied()
                .chain([("UPHEAP_PASSWORD_SIGN_IN", value)])
                .collect();
            assert_eq!(config(&vars)?.password_sign_in, expected);
        }
        let other = config(&[BASE[0], BASE[1], ("UPHEAP_PASSWORD_SIGN_IN", "no")]).unwrap_err();
        assert!(format!("{other:#}").contains("UPHEAP_PASSWORD_SIGN_IN"));
        Ok(())
    }

    #[test]
    fn passwords_off_needs_a_provider() {
        let error = config(&[BASE[0], BASE[1], ("UPHEAP_PASSWORD_SIGN_IN", "false")]).unwrap_err();
        assert!(format!("{error:#}").contains("UPHEAP_PASSWORD_SIGN_IN=false needs an OpenID Connect provider"));
    }

    #[test]
    fn reads_the_provider() -> anyhow::Result<()> {
        let vars: Vec<_> = BASE.iter().chain(&OIDC).copied().collect();
        let oidc = config(&vars)?.oidc.context("a provider")?;
        assert_eq!(oidc.label(), "Acme SSO");
        assert_eq!(oidc.issuer(), "https://idp.example.com/");
        assert_eq!(oidc.scopes(), ["email", "profile"]);

        let with_scopes: Vec<_> = vars
            .iter()
            .copied()
            .chain([("UPHEAP_OIDC_SCOPES", "openid  groups")])
            .collect();
        assert_eq!(config(&with_scopes)?.oidc.context("a provider")?.scopes(), ["groups"]);
        Ok(())
    }

    #[test]
    fn names_each_missing_provider_variable() {
        let vars: Vec<_> = BASE.iter().chain(&OIDC[..2]).copied().collect();
        let message = format!("{:#}", config(&vars).expect_err("an error"));
        assert!(message.contains("UPHEAP_OIDC_CLIENT_SECRET is required"), "{message}");
        assert!(message.contains("UPHEAP_OIDC_LABEL is required"), "{message}");
        assert!(!message.contains("UPHEAP_OIDC_CLIENT_ID is required"), "{message}");
    }

    fn with_groups(extra: &[(&'static str, &'static str)]) -> anyhow::Result<Config> {
        let vars: Vec<_> = BASE.iter().chain(&OIDC).chain(extra).copied().collect();
        config(&vars)
    }

    #[test]
    fn reads_the_group_teams_in_slug_order() -> anyhow::Result<()> {
        let json = r#"{ "sre": ["sre", "oncall"], "eng": ["engineering"] }"#;
        let teams = with_groups(&[("UPHEAP_OIDC_GROUP_TEAMS", json)])?.group_teams;
        assert_eq!(
            teams,
            [
                ("eng".to_owned(), vec!["engineering".to_owned()]),
                ("sre".to_owned(), vec!["sre".to_owned(), "oncall".to_owned()]),
            ]
        );
        Ok(())
    }

    #[test]
    fn has_no_group_teams_when_unset_or_blank() -> anyhow::Result<()> {
        assert!(with_groups(&[])?.group_teams.is_empty());
        assert!(
            with_groups(&[("UPHEAP_OIDC_GROUP_TEAMS", "  ")])?
                .group_teams
                .is_empty()
        );
        // Even without a provider, a blank value is no map.
        assert!(
            config(&[BASE[0], BASE[1], ("UPHEAP_OIDC_GROUP_TEAMS", "")])?
                .group_teams
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn provider_logout_is_off_unless_true_and_needs_the_provider() -> anyhow::Result<()> {
        let on = |extra: &[(&'static str, &'static str)]| -> anyhow::Result<bool> {
            Ok(with_groups(extra)?.oidc.context("a provider")?.provider_logout())
        };
        assert!(!on(&[])?);
        assert!(!on(&[("UPHEAP_OIDC_PROVIDER_LOGOUT", " ")])?);
        assert!(!on(&[("UPHEAP_OIDC_PROVIDER_LOGOUT", "false")])?);
        assert!(on(&[("UPHEAP_OIDC_PROVIDER_LOGOUT", "true")])?);

        let without_provider = config(&[BASE[0], BASE[1], ("UPHEAP_OIDC_PROVIDER_LOGOUT", "true")]);
        let message = format!("{:#}", without_provider.expect_err("no provider"));
        assert!(message.contains("UPHEAP_OIDC_PROVIDER_LOGOUT"), "{message}");
        let message = format!("{:#}", on(&[("UPHEAP_OIDC_PROVIDER_LOGOUT", "yes")]).expect_err("yes"));
        assert_eq!(
            message,
            "UPHEAP_OIDC_PROVIDER_LOGOUT must be true or false, not \"yes\""
        );
        Ok(())
    }

    #[test]
    fn the_subject_claim_defaults_to_sub_and_is_trimmed() -> anyhow::Result<()> {
        let claim = |extra: &[(&'static str, &'static str)]| -> anyhow::Result<String> {
            Ok(with_groups(extra)?
                .oidc
                .context("a provider")?
                .subject_claim()
                .to_owned())
        };
        assert_eq!(claim(&[])?, "sub");
        assert_eq!(claim(&[("UPHEAP_OIDC_SUBJECT_CLAIM", "   ")])?, "sub");
        assert_eq!(claim(&[("UPHEAP_OIDC_SUBJECT_CLAIM", " oid ")])?, "oid");
        Ok(())
    }

    #[test]
    fn the_groups_claim_defaults_to_groups_and_is_trimmed() -> anyhow::Result<()> {
        let claim = |extra: &[(&'static str, &'static str)]| -> anyhow::Result<String> {
            Ok(with_groups(extra)?
                .oidc
                .context("a provider")?
                .groups_claim()
                .to_owned())
        };
        assert_eq!(claim(&[])?, "groups");
        assert_eq!(claim(&[("UPHEAP_OIDC_GROUPS_CLAIM", "   ")])?, "groups");
        assert_eq!(claim(&[("UPHEAP_OIDC_GROUPS_CLAIM", " roles ")])?, "roles");
        Ok(())
    }

    #[test]
    fn rejects_a_group_map_that_cant_work() {
        let without_provider = config(&[BASE[0], BASE[1], ("UPHEAP_OIDC_GROUP_TEAMS", r#"{"eng":["a"]}"#)]);
        let mut errors = vec![without_provider.expect_err("no provider")];
        for json in ["not json", "[]", r#"{"eng":"a"}"#, r#"{"eng":[1]}"#, r#"{"eng":[]}"#] {
            errors.push(with_groups(&[("UPHEAP_OIDC_GROUP_TEAMS", json)]).expect_err(json));
        }
        for error in errors {
            let message = format!("{error:#}");
            assert!(message.contains("UPHEAP_OIDC_GROUP_TEAMS"), "{message}");
        }
    }

    #[test]
    fn refuses_a_subject_claim_a_person_can_edit() {
        for claim in ["email", "preferred_username", "upn", "name", "nickname", " email "] {
            let vars: Vec<_> = BASE
                .iter()
                .chain(&OIDC)
                .copied()
                .chain([("UPHEAP_OIDC_SUBJECT_CLAIM", claim)])
                .collect();
            let error = format!("{:#}", config(&vars).expect_err("refused"));
            assert!(error.contains("UPHEAP_OIDC_SUBJECT_CLAIM"), "{error}");
            assert!(error.contains(claim.trim()), "{error}");
        }
    }

    #[test]
    fn refuses_an_http_issuer_unless_it_is_loopback() -> anyhow::Result<()> {
        for (name, rest) in [
            ("UPHEAP_OIDC_ISSUER", OIDC.to_vec()),
            ("UPHEAP_PROXY_AUTH_ISSUER", PROXY.to_vec()),
        ] {
            let vars = |issuer: &'static str| -> Vec<(&'static str, &'static str)> {
                BASE.iter().chain(&rest).copied().chain([(name, issuer)]).collect()
            };
            let error = format!("{:#}", config(&vars("http://idp.example.com/")).expect_err("refused"));
            assert!(error.contains(name), "{error}");
            for issuer in ["http://localhost:8080/", "http://[::1]:8080/"] {
                config(&vars(issuer))?;
            }
        }
        Ok(())
    }

    #[test]
    fn warns_about_a_subject_claim_that_isnt_sub_or_oid() -> anyhow::Result<()> {
        let warnings = |claim: Option<&'static str>| -> anyhow::Result<Vec<String>> {
            let vars: Vec<_> = BASE
                .iter()
                .chain(&OIDC)
                .copied()
                .chain(claim.map(|c| ("UPHEAP_OIDC_SUBJECT_CLAIM", c)))
                .collect();
            Ok(config(&vars)?.warnings())
        };
        for claim in [None, Some("sub"), Some("oid")] {
            assert!(warnings(claim)?.is_empty());
        }
        let custom = warnings(Some("custom_id"))?;
        assert_eq!(custom.len(), 1);
        assert!(custom[0].contains("UPHEAP_OIDC_SUBJECT_CLAIM"));
        Ok(())
    }

    #[test]
    fn warns_about_local_mail_on_an_https_server_only() -> anyhow::Result<()> {
        let mail = [("MAIL_URL", "log:"), ("MAIL_FROM", "u@example.com")];
        let https = config(&[BASE[0], BASE[1], mail[0], mail[1]])?.warnings();
        assert_eq!(https.len(), 1);
        assert!(https[0].contains("MAIL_URL"));
        let http = config(&[BASE[0], ("BASE_URL", "http://x"), mail[0], mail[1]])?;
        assert!(http.warnings().is_empty());
        let proxy: Vec<_> = BASE.iter().chain(&PROXY).chain(&mail).copied().collect();
        assert!(
            config(&proxy)?.warnings().is_empty(),
            "no link mail is sent without passwords"
        );
        Ok(())
    }

    #[test]
    fn rejects_a_malformed_issuer_or_an_empty_label() {
        for (name, value) in [("UPHEAP_OIDC_ISSUER", "not a url"), ("UPHEAP_OIDC_LABEL", "   ")] {
            let vars: Vec<_> = BASE.iter().chain(&OIDC).copied().filter(|(n, _)| *n != name).collect();
            let vars: Vec<_> = vars.into_iter().chain([(name, value)]).collect();
            assert!(config(&vars).is_err(), "{name}");
        }
    }

    const PROXY: [(&str, &str); 4] = [
        ("UPHEAP_PROXY_AUTH_HEADER", "X-AUTHN-ID-TOKEN"),
        ("UPHEAP_PROXY_AUTH_ISSUER", "https://idp.example.com/oauth2/"),
        ("UPHEAP_PROXY_AUTH_AUDIENCE", "upheap"),
        ("UPHEAP_PASSWORD_SIGN_IN", "false"),
    ];

    fn with_proxy(extra: &[(&'static str, &'static str)]) -> anyhow::Result<Config> {
        let vars: Vec<_> = BASE.iter().chain(&PROXY).chain(extra).copied().collect();
        config(&vars)
    }

    #[test]
    fn proxy_mode_is_off_by_default() -> anyhow::Result<()> {
        assert!(config(&BASE)?.proxy_auth.is_none());
        assert!(
            config(&[BASE[0], BASE[1], ("UPHEAP_PROXY_AUTH_HEADER", "  ")])?
                .proxy_auth
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn reads_the_proxy() -> anyhow::Result<()> {
        let proxy = with_proxy(&[])?.proxy_auth.context("a proxy")?;
        assert_eq!(proxy.header().as_str(), "x-authn-id-token");
        assert_eq!(proxy.issuer(), "https://idp.example.com/oauth2/");
        assert_eq!(proxy.subject_claim(), "sub");
        assert_eq!(proxy.groups_claim(), "groups");
        let proxy = with_proxy(&[
            ("UPHEAP_OIDC_SUBJECT_CLAIM", " oid "),
            ("UPHEAP_OIDC_GROUPS_CLAIM", " roles "),
        ])?
        .proxy_auth
        .context("a proxy")?;
        assert_eq!(proxy.subject_claim(), "oid");
        assert_eq!(proxy.groups_claim(), "roles");
        Ok(())
    }

    #[test]
    fn names_each_missing_proxy_variable() {
        for set in 0..3 {
            let vars: Vec<_> = BASE
                .iter()
                .chain(&PROXY[set..=set])
                .chain(&PROXY[3..])
                .copied()
                .collect();
            let message = format!("{:#}", config(&vars).expect_err("an error"));
            for (i, (name, _)) in PROXY[..3].iter().enumerate() {
                assert_eq!(message.contains(&format!("{name} is required")), i != set, "{message}");
            }
        }
    }

    #[test]
    fn rejects_a_bad_proxy_header_or_issuer() {
        for (name, value) in [
            ("UPHEAP_PROXY_AUTH_HEADER", "not a header"),
            ("UPHEAP_PROXY_AUTH_ISSUER", "not a url"),
        ] {
            let vars: Vec<_> = BASE
                .iter()
                .chain(&PROXY)
                .copied()
                .filter(|(n, _)| *n != name)
                .chain([(name, value)])
                .collect();
            assert!(config(&vars).is_err(), "{name}");
        }
    }

    #[test]
    fn proxy_and_provider_exclude_each_other() {
        let vars: Vec<_> = BASE.iter().chain(&PROXY).chain(&OIDC).copied().collect();
        let message = format!("{:#}", config(&vars).expect_err("both"));
        assert!(message.contains("not both"), "{message}");
    }

    #[test]
    fn proxy_needs_passwords_off() {
        for value in [None, Some("true")] {
            let vars: Vec<_> = BASE
                .iter()
                .chain(&PROXY[..3])
                .copied()
                .chain(value.map(|v| ("UPHEAP_PASSWORD_SIGN_IN", v)))
                .collect();
            let message = format!("{:#}", config(&vars).expect_err("passwords on"));
            assert!(message.contains("UPHEAP_PASSWORD_SIGN_IN=false"), "{message}");
        }
    }

    #[test]
    fn reads_the_proxy_logout_url_trimmed_and_refuses_it_without_the_proxy() -> anyhow::Result<()> {
        let url = |extra: &[(&'static str, &'static str)]| -> anyhow::Result<Option<String>> {
            Ok(with_proxy(extra)?
                .proxy_auth
                .context("a proxy")?
                .logout_url()
                .map(str::to_owned))
        };
        assert_eq!(url(&[])?, None);
        assert_eq!(url(&[("UPHEAP_PROXY_AUTH_LOGOUT_URL", "  ")])?, None);
        assert_eq!(
            url(&[("UPHEAP_PROXY_AUTH_LOGOUT_URL", " https://sso.example.com/logout ")])?.as_deref(),
            Some("https://sso.example.com/logout")
        );

        let without_proxy = config(&[
            BASE[0],
            BASE[1],
            ("UPHEAP_PROXY_AUTH_LOGOUT_URL", "https://sso.example.com/logout"),
        ]);
        let message = format!("{:#}", without_proxy.expect_err("no proxy"));
        assert!(message.contains("needs UPHEAP_PROXY_AUTH_HEADER"), "{message}");

        for bad in [
            "/logout",
            "sso.example.com/logout",
            "javascript:alert(1)",
            "ftp://sso.example.com/",
        ] {
            let message = format!(
                "{:#}",
                with_proxy(&[("UPHEAP_PROXY_AUTH_LOGOUT_URL", bad)]).expect_err("a bad URL")
            );
            assert!(
                message.contains("UPHEAP_PROXY_AUTH_LOGOUT_URL must be an absolute"),
                "{bad}: {message}"
            );
        }
        Ok(())
    }

    fn cli(extra: &[(&'static str, &'static str)]) -> anyhow::Result<Option<service::proxy_auth::CliSignIn>> {
        let vars = [("UPHEAP_PROXY_AUTH_CLI_CLIENT_ID", "upheap-cli")];
        Ok(with_proxy(&[&vars[..], extra].concat())?
            .proxy_auth
            .context("a proxy")?
            .cli()
            .cloned())
    }

    #[test]
    fn cli_sign_in_is_off_unless_the_client_id_is_set() -> anyhow::Result<()> {
        assert!(with_proxy(&[])?.proxy_auth.context("a proxy")?.cli().is_none());
        let blank = with_proxy(&[("UPHEAP_PROXY_AUTH_CLI_CLIENT_ID", "  ")])?;
        assert!(blank.proxy_auth.context("a proxy")?.cli().is_none());
        Ok(())
    }

    #[test]
    fn reads_the_cli_sign_in_with_defaults_and_overrides() -> anyhow::Result<()> {
        let cli = cli(&[])?.context("CLI sign-in")?;
        assert_eq!(cli.client_id.as_str(), "upheap-cli");
        assert_eq!(cli.id_token_header.as_str(), "x-cli-id-token");
        assert_eq!(
            cli.access_token_header.as_ref().map(|name| name.as_str()),
            Some("x-cli-access-token")
        );
        assert_eq!(cli.scopes, "openid email profile offline_access");

        let cli = cli_with(&[
            ("UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER", " X-Id "),
            ("UPHEAP_PROXY_AUTH_CLI_ACCESS_TOKEN_HEADER", " X-Access "),
            ("UPHEAP_PROXY_AUTH_CLI_SCOPES", " openid email "),
        ])?;
        assert_eq!(cli.id_token_header.as_str(), "x-id");
        assert_eq!(
            cli.access_token_header.as_ref().map(|name| name.as_str()),
            Some("x-access")
        );
        assert_eq!(cli.scopes, "openid email");

        let cli = cli_with(&[("UPHEAP_PROXY_AUTH_CLI_ACCESS_TOKEN_HEADER", "  ")])?;
        assert_eq!(cli.access_token_header, None);
        Ok(())
    }

    fn cli_with(extra: &[(&'static str, &'static str)]) -> anyhow::Result<service::proxy_auth::CliSignIn> {
        cli(extra)?.context("CLI sign-in")
    }

    #[test]
    fn refuses_a_half_configured_cli_sign_in() {
        let without_proxy = config(&[BASE[0], BASE[1], ("UPHEAP_PROXY_AUTH_CLI_CLIENT_ID", "upheap-cli")]);
        let message = format!("{:#}", without_proxy.expect_err("no proxy"));
        assert!(message.contains("UPHEAP_PROXY_AUTH_CLI_CLIENT_ID"), "{message}");
        assert!(message.contains("needs UPHEAP_PROXY_AUTH_HEADER"), "{message}");

        for name in [
            "UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER",
            "UPHEAP_PROXY_AUTH_CLI_ACCESS_TOKEN_HEADER",
            "UPHEAP_PROXY_AUTH_CLI_SCOPES",
        ] {
            let message = format!("{:#}", with_proxy(&[(name, "x")]).expect_err("no client ID"));
            assert!(
                message.contains(&format!("{name} is set, but CLI sign-in is off")),
                "{message}"
            );
            assert!(message.contains("needs UPHEAP_PROXY_AUTH_CLI_CLIENT_ID"), "{message}");
        }

        for name in [
            "UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER",
            "UPHEAP_PROXY_AUTH_CLI_ACCESS_TOKEN_HEADER",
        ] {
            let message = format!("{:#}", cli(&[(name, "not a header")]).expect_err("a bad header"));
            assert!(message.contains(name), "{message}");
        }
    }

    #[test]
    fn refuses_authorization_or_cookie_as_a_token_header() {
        for header in ["Authorization", "cookie"] {
            let message = format!(
                "{:#}",
                with_proxy(&[("UPHEAP_PROXY_AUTH_HEADER", header)]).expect_err(header)
            );
            assert!(message.contains("UPHEAP_PROXY_AUTH_HEADER"), "{message}");
            assert!(message.contains("Authorization or Cookie"), "{message}");
        }
        for header in ["Authorization", "Cookie"] {
            let message = format!(
                "{:#}",
                cli(&[("UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER", header)]).expect_err(header)
            );
            assert!(message.contains("UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER"), "{message}");
            assert!(message.contains("Authorization or Cookie"), "{message}");
        }
    }

    #[test]
    fn refuses_a_cli_id_token_header_named_as_the_proxys() {
        let message = format!(
            "{:#}",
            cli(&[("UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER", "x-authn-id-token")]).expect_err("the proxy's header")
        );
        assert!(message.contains("UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER"), "{message}");
        assert!(message.contains("must differ from the proxy's"), "{message}");
    }

    #[test]
    fn refuses_a_cli_client_id_equal_to_the_proxys_audience() {
        for client_id in ["upheap", " upheap "] {
            let message = format!(
                "{:#}",
                with_proxy(&[("UPHEAP_PROXY_AUTH_CLI_CLIENT_ID", client_id)]).expect_err("the proxy's audience")
            );
            assert!(message.contains("UPHEAP_PROXY_AUTH_CLI_CLIENT_ID"), "{message}");
            assert!(message.contains("UPHEAP_PROXY_AUTH_AUDIENCE"), "{message}");
        }
    }

    #[test]
    fn refuses_cli_scopes_without_openid() {
        for scopes in ["email profile", "openid2 email"] {
            let message = format!(
                "{:#}",
                cli(&[("UPHEAP_PROXY_AUTH_CLI_SCOPES", scopes)]).expect_err("no openid")
            );
            assert!(message.contains("UPHEAP_PROXY_AUTH_CLI_SCOPES"), "{message}");
            assert!(message.contains("openid"), "{message}");
        }
    }

    #[test]
    fn group_teams_and_scim_are_accepted_with_the_proxy() -> anyhow::Result<()> {
        let config = with_proxy(&[
            ("UPHEAP_OIDC_GROUP_TEAMS", r#"{"eng":["a"]}"#),
            ("UPHEAP_SCIM_TOKEN", SCIM_TOKEN),
        ])?;
        assert_eq!(config.group_teams, [("eng".to_owned(), vec!["a".to_owned()])]);
        assert!(config.scim.is_some());
        Ok(())
    }

    #[test]
    fn private_binds() {
        let private = |addr: &str| is_private_bind(&addr.parse().expect("an address"));
        for addr in [
            "127.0.0.1:8080",
            "10.1.2.3:80",
            "192.168.0.1:80",
            "[::1]:80",
            "[fd00::1]:80",
        ] {
            assert!(private(addr), "{addr}");
        }
        for addr in ["0.0.0.0:8080", "[::]:8080", "8.8.8.8:80"] {
            assert!(!private(addr), "{addr}");
        }
    }

    const SCIM_TOKEN: &str = "0123456789abcdef0123456789abcdef";

    const JIRA: [(&str, &str); 4] = [
        ("UPHEAP_JIRA_SITE", "https://example.atlassian.net"),
        ("UPHEAP_JIRA_EMAIL", "bot@example.com"),
        ("UPHEAP_JIRA_API_TOKEN", "jira-secret-api-token"),
        ("UPHEAP_JIRA_OWNER", "owner@example.com"),
    ];

    fn jira_with(extra: &[(&str, &str)]) -> anyhow::Result<Config> {
        let mut vars = vec![BASE[0], BASE[1]];
        vars.extend(JIRA);
        vars.extend_from_slice(extra);
        // Later entries replace earlier ones of the same name.
        let vars: HashMap<_, _> = vars.into_iter().collect();
        let vars: Vec<_> = vars.into_iter().collect();
        config(&vars)
    }

    #[test]
    fn reads_the_jira_account_and_keeps_the_site_as_url_writes_it() -> anyhow::Result<()> {
        let config = jira_with(&[("UPHEAP_TICK_INTERVAL_SECS", "60")])?;
        let jira = config.jira.context("jira")?;
        assert_eq!(jira.owner, "owner@example.com");
        assert!(format!("{:?}", jira.settings).contains("https://example.atlassian.net/"));
        assert_eq!(config.tick_interval, Some(Duration::from_secs(60)));
        Ok(())
    }

    #[test]
    fn jira_settings_go_together_and_the_error_names_the_missing_ones() {
        let error = config(&[BASE[0], BASE[1], JIRA[0], JIRA[1]]).expect_err("partial");
        let message = format!("{error:#}");
        assert!(message.contains("UPHEAP_JIRA_API_TOKEN"), "{message}");
        assert!(message.contains("UPHEAP_JIRA_OWNER"), "{message}");
        assert!(!message.contains("UPHEAP_JIRA_EMAIL is required"), "{message}");
    }

    #[test]
    fn refuses_a_jira_site_that_is_not_https() {
        for site in [
            "http://example.atlassian.net",
            "example.atlassian.net",
            "https://",
            "https://example.atlassian.net/jira/your-work",
            "https://example.atlassian.net/?x=1",
            "https://bot:pw@example.atlassian.net",
        ] {
            let error =
                jira_with(&[("UPHEAP_JIRA_SITE", site), ("UPHEAP_TICK_INTERVAL_SECS", "60")]).expect_err("not https");
            assert!(
                format!("{error:#}").contains("UPHEAP_JIRA_SITE must be the Jira Cloud address"),
                "{site}"
            );
        }
    }

    #[test]
    fn refuses_a_jira_owner_that_is_not_an_email() {
        let error =
            jira_with(&[("UPHEAP_JIRA_OWNER", "owner"), ("UPHEAP_TICK_INTERVAL_SECS", "60")]).expect_err("no @");
        assert!(format!("{error:#}").contains("UPHEAP_JIRA_OWNER"));
    }

    #[test]
    fn refuses_jira_when_nothing_runs_the_tick() {
        let error = jira_with(&[]).expect_err("no tick");
        assert!(format!("{error:#}").contains("nothing runs the tick"));
    }

    #[test]
    fn accepts_jira_with_either_tick_setting_and_a_tick_without_jira() -> anyhow::Result<()> {
        assert!(jira_with(&[("UPHEAP_TICK_TOKEN", SCIM_TOKEN)])?.jira.is_some());
        assert!(jira_with(&[("UPHEAP_TICK_INTERVAL_SECS", "60")])?.jira.is_some());
        let tick_only = config(&[BASE[0], BASE[1], ("UPHEAP_TICK_TOKEN", SCIM_TOKEN)])?;
        assert!(tick_only.tick.is_some() && tick_only.jira.is_none());
        assert!(config(&BASE)?.tick.is_none());
        Ok(())
    }

    #[test]
    fn refuses_a_short_tick_token_without_showing_it() {
        let short = "0123456789abcdef0123456789abcde";
        let error = config(&[BASE[0], BASE[1], ("UPHEAP_TICK_TOKEN", short)]).expect_err("short");
        let message = format!("{error:#}");
        assert!(message.contains("UPHEAP_TICK_TOKEN"), "{message}");
        assert!(!message.contains(short), "{message}");
    }

    #[test]
    fn reads_the_tick_interval_in_whole_seconds() -> anyhow::Result<()> {
        assert_eq!(config(&BASE)?.tick_interval, None);
        assert_eq!(
            config(&[BASE[0], BASE[1], ("UPHEAP_TICK_INTERVAL_SECS", "30")])?.tick_interval,
            Some(Duration::from_secs(30))
        );
        for bad in ["0", "60s", "soon"] {
            assert!(
                config(&[BASE[0], BASE[1], ("UPHEAP_TICK_INTERVAL_SECS", bad)]).is_err(),
                "{bad}"
            );
        }
        Ok(())
    }

    #[test]
    fn the_debug_of_the_config_hides_both_tokens() -> anyhow::Result<()> {
        let config = jira_with(&[("UPHEAP_TICK_TOKEN", SCIM_TOKEN)])?;
        let shown = format!("{config:?}");
        assert!(
            !shown.contains(SCIM_TOKEN) && !shown.contains("jira-secret-api-token"),
            "{shown}"
        );
        Ok(())
    }

    #[test]
    fn has_no_scim_unless_a_token_is_set() -> anyhow::Result<()> {
        assert!(with_groups(&[])?.scim.is_none());
        assert!(with_groups(&[("UPHEAP_SCIM_TOKEN", "  ")])?.scim.is_none());
        assert!(config(&[BASE[0], BASE[1], ("UPHEAP_SCIM_TOKEN", "")])?.scim.is_none());
        Ok(())
    }

    #[test]
    fn reads_the_scim_token_without_showing_it() -> anyhow::Result<()> {
        let scim = with_groups(&[("UPHEAP_SCIM_TOKEN", SCIM_TOKEN)])?
            .scim
            .context("scim")?;
        assert!(!format!("{scim:?}").contains(SCIM_TOKEN));
        Ok(())
    }

    #[test]
    fn rejects_a_scim_token_that_is_too_short_or_has_no_provider() {
        let short = with_groups(&[("UPHEAP_SCIM_TOKEN", "0123456789abcdef0123456789abcde")]).expect_err("short");
        let without_provider = config(&[BASE[0], BASE[1], ("UPHEAP_SCIM_TOKEN", SCIM_TOKEN)]).expect_err("no provider");
        for error in [short, without_provider] {
            let message = format!("{error:#}");
            assert!(message.contains("UPHEAP_SCIM_TOKEN"), "{message}");
            assert!(!message.contains(SCIM_TOKEN), "{message}");
        }
    }

    #[test]
    fn reads_the_operator_contact_trimmed_and_none_when_blank() -> anyhow::Result<()> {
        assert!(config(&BASE)?.operator_contact.is_none());
        assert!(
            config(&[BASE[0], BASE[1], ("UPHEAP_OPERATOR_CONTACT", "  ")])?
                .operator_contact
                .is_none()
        );
        let set = config(&[BASE[0], BASE[1], ("UPHEAP_OPERATOR_CONTACT", " Ask Sam in #it ")])?;
        assert_eq!(set.operator_contact.as_deref(), Some("Ask Sam in #it"));
        Ok(())
    }

    #[test]
    fn rejects_an_operator_contact_over_200_characters() {
        let long = "x".repeat(201);
        let error = config(&[BASE[0], BASE[1], ("UPHEAP_OPERATOR_CONTACT", long.as_str())]).expect_err("long");
        let message = format!("{error:#}");
        assert!(
            message.contains("UPHEAP_OPERATOR_CONTACT") && message.contains("200"),
            "{message}"
        );
    }
}
