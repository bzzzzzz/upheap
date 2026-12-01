//! `upheap auth login [--server <url>]`: signs in through the browser and keeps the sign-in in the keychain: at the
//! server itself, or, behind a sign-on proxy, at the identity provider in front of it.

use std::time::Duration;

use api_types::auth::OidcProviderDto;
use api_types::me::MeDto;
use clap::Args;
use reqwest::header::HeaderName;

use crate::auth::login::{LoginError, authorization_request, read_callback};
use crate::auth::loopback::Loopback;
use crate::auth::pkce::{Pkce, generate_state};
use crate::auth::provider::{self, DEFAULT_ACCESS_TOKEN_HEADER, DEFAULT_ID_TOKEN_HEADER, DEFAULT_SCOPES};
use crate::auth::{self, ProviderTokens, SignIn, StoredTokens, TokenStoreError};
use crate::client::{ApiClient, ClientError, Credential, Fetched, NO_QUERY};
use crate::commands::{SharedArgs, UsageError};
use crate::config::{self, ServerSettings, server_key};
use crate::output::{Mode, Output};
use crate::{App, CliError};

/// How long the CLI waits for the browser to come back from the consent page.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Args, Debug)]
pub struct LoginArgs {
    /// The identity provider's issuer URL, for a server behind a sign-on proxy whose settings the server doesn't
    /// publish. The server isn't asked then
    #[arg(long, value_name = "URL", requires = "client_id")]
    pub issuer: Option<String>,
    /// The CLI's public client ID at the identity provider
    #[arg(long, value_name = "ID", requires = "issuer")]
    pub client_id: Option<String>,
    /// The request header the ID token goes in, when the proxy wants another than the server's or `x-cli-id-token`
    #[arg(long, value_name = "NAME")]
    pub id_token_header: Option<String>,
    /// The request header the access token goes in, when the proxy wants another than the server's or
    /// `x-cli-access-token`
    #[arg(long, value_name = "NAME")]
    pub access_token_header: Option<String>,
    /// The scopes to ask the identity provider for, separated by spaces
    #[arg(long, value_name = "LIST")]
    pub scopes: Option<String>,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Signs in, and keeps the sign-in in the keychain in place of any earlier one to the server. `--server` is written to
/// the config file once signed in.
///
/// With `--issuer` and `--client-id`, or when the server publishes how the CLI signs in at its identity provider, that's
/// where it goes ([`provider_login`]); otherwise at the server itself ([`upheap_login`]).
pub async fn run(args: LoginArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let server = app.server(&args.shared)?;
    let key = server_key(&server);
    let client = app.client(server)?;
    // Reading the keychain first proves it works before the user goes to the browser. An entry it can't read is
    // replaced below.
    match auth::load_tokens(&app.tokens, &key).await {
        Ok(_) | Err(TokenStoreError::Corrupt { .. }) => {}
        Err(err) => return Err(err.into()),
    }
    // The token lock lives there, so a missing one fails before the browser too.
    app.config_dir()?;

    match provider_settings(&args, &client, &key).await? {
        Some(settings) => provider_login(&args, app, out, &client, &key, settings).await,
        None => upheap_login(&args, app, out, &client, &key).await,
    }
}

/// Opens the consent page, waits on a loopback port for the code, and exchanges it for tokens, which go into the
/// keychain in place of any earlier sign-in to the server.
async fn upheap_login(
    args: &LoginArgs,
    app: &App,
    out: &mut Output,
    client: &ApiClient,
    key: &str,
) -> Result<(), CliError> {
    let loopback = Loopback::bind().await.map_err(LoginError::from)?;
    let pkce = Pkce::generate().map_err(LoginError::Random)?;
    let state = generate_state().map_err(LoginError::Random)?;
    let request = authorization_request(loopback.redirect_uri(), &pkce, &state);
    let url = client.web_url(&["oauth", "authorize"], &request);
    open_browser(app, out, key, url.as_str())?;
    let redirect_uri = loopback.redirect_uri().to_owned();
    let callback = loopback.wait(&state, LOGIN_TIMEOUT).await.map_err(LoginError::from)?;
    let code = read_callback(callback)?;

    let device_name = app.env.hostname.as_deref().and_then(auth::device_name);
    let issued = auth::exchange_code(client, code, &redirect_uri, pkce.verifier, device_name).await?;
    let tokens = StoredTokens::issued(issued, app.env.now.as_second());
    let signed_in = match keep(args, app, client, key, &tokens).await {
        Ok(signed_in) => signed_in,
        Err(err) => {
            abandon(client, &tokens).await;
            return Err(err);
        }
    };
    print_signed_in(out, key, &signed_in)
}

/// Prints where the browser goes, and opens it.
fn open_browser(app: &App, out: &mut Output, key: &str, url: &str) -> Result<(), CliError> {
    out.note(&format!(
        "Opening the browser to sign in to {key}. If it doesn't open, go to:"
    ))?;
    out.note("")?;
    out.note(&format!("  {url}"))?;
    out.note("")?;
    if let Err(err) = app.browser.open(url) {
        tracing::warn!(error = %err, "can't open the browser");
    }
    Ok(())
}

fn print_signed_in(out: &mut Output, key: &str, signed_in: &SignedIn) -> Result<(), CliError> {
    match out.mode() {
        Mode::Json => out.json(&signed_in.me.body)?,
        Mode::Quiet => {}
        Mode::Human => {
            let user = &signed_in.me.value.user;
            out.line(&format!(
                "Signed in to {key} as {} (@{}).",
                user.display_name, user.username
            ))?;
            if let Some(heap) = &signed_in.dropped_heap {
                out.line(&format!(
                    "The default heap {heap} was on another server, so it's cleared: pick one with `upheap heap use`."
                ))?;
            }
        }
    }
    Ok(())
}

/// How to sign in at the identity provider, or `None` to sign in at the server itself. The flags give the settings when
/// they name the issuer and the client; otherwise the server publishes them, or doesn't have a provider at all. The
/// header and scope flags override what the server published.
async fn provider_settings(
    args: &LoginArgs,
    client: &ApiClient,
    key: &str,
) -> Result<Option<ServerSettings>, CliError> {
    for (flag, name) in [
        ("--id-token-header", &args.id_token_header),
        ("--access-token-header", &args.access_token_header),
    ] {
        if let Some(name) = name
            && HeaderName::from_bytes(name.as_bytes()).is_err()
        {
            return Err(UsageError::BadHeaderName {
                flag,
                name: name.clone(),
            }
            .into());
        }
    }
    let lowercase = |name: &Option<String>| name.as_deref().map(str::to_ascii_lowercase);
    let (id_token_header, access_token_header) =
        (lowercase(&args.id_token_header), lowercase(&args.access_token_header));
    if let (Some(issuer), Some(client_id)) = (&args.issuer, &args.client_id) {
        return Ok(Some(ServerSettings {
            provider_issuer: issuer.clone(),
            provider_client_id: client_id.clone(),
            id_token_header: id_token_header.unwrap_or_else(|| DEFAULT_ID_TOKEN_HEADER.to_owned()),
            access_token_header: access_token_header.or_else(|| Some(DEFAULT_ACCESS_TOKEN_HEADER.to_owned())),
            scopes: args.scopes.clone().unwrap_or_else(|| DEFAULT_SCOPES.to_owned()),
        }));
    }
    let published = match client.get_public::<OidcProviderDto>(&["auth", "oidc"]).await {
        Ok(fetched) => fetched.value.proxy.and_then(|proxy| proxy.cli),
        // A server with no provider at all.
        Err(ClientError::Problem { problem, .. }) if problem.status == 404 && problem.code == "not_found" => None,
        Err(ClientError::Problem { problem, .. }) if matches!(problem.status, 401 | 403) => {
            return Err(UsageError::NoPublishedSettings { server: key.to_owned() }.into());
        }
        Err(ClientError::Redirected { .. } | ClientError::Unreadable { .. }) => {
            return Err(UsageError::NoPublishedSettings { server: key.to_owned() }.into());
        }
        Err(err) => return Err(err.into()),
    };
    Ok(published.map(|cli| ServerSettings {
        provider_issuer: cli.issuer,
        provider_client_id: cli.client_id,
        id_token_header: id_token_header.unwrap_or(cli.id_token_header),
        access_token_header: access_token_header.or(cli.access_token_header),
        scopes: args.scopes.clone().unwrap_or(cli.scopes),
    }))
}

/// Opens the identity provider's authorization page, waits on a loopback port for the code, and exchanges it for
/// tokens, which go into the keychain, with `settings` in the config file, in place of any earlier sign-in to the
/// server.
async fn provider_login(
    args: &LoginArgs,
    app: &App,
    out: &mut Output,
    client: &ApiClient,
    key: &str,
    settings: ServerSettings,
) -> Result<(), CliError> {
    let issuer = config::resolve_server(Some(&settings.provider_issuer), None, None)?;
    let provider = app.provider_client(issuer)?;
    let endpoints = provider::discover(&provider).await?;

    let loopback = Loopback::bind().await.map_err(LoginError::from)?;
    let pkce = Pkce::generate().map_err(LoginError::Random)?;
    let state = generate_state().map_err(LoginError::Random)?;
    let url = provider::authorize_url(&endpoints, &settings, loopback.redirect_uri(), &pkce, &state);
    open_browser(app, out, key, url.as_str())?;
    let redirect_uri = loopback.redirect_uri().to_owned();
    let callback = loopback.wait(&state, LOGIN_TIMEOUT).await.map_err(LoginError::from)?;
    let code = read_callback(callback)?;

    let tokens = provider::exchange_code(
        &provider,
        &endpoints,
        &settings,
        &code,
        &redirect_uri,
        &pkce.verifier,
        app.env.now.as_second(),
    )
    .await?;
    // The first request through the proxy proves the tokens work, and the person has an account.
    let me = client
        .get::<MeDto>(&["me"], NO_QUERY, &provider::credential(&settings, &tokens)?)
        .await?;
    let dropped_heap = write_config(args, app, key, Some(settings)).await?;
    keep_provider_tokens(app, key, tokens).await?;
    print_signed_in(out, key, &SignedIn { me, dropped_heap })
}

/// Keeps `tokens` in place of whatever sign-in the keychain holds for `key`, whatever its shape. It isn't revoked: an
/// Upheap sign-in couldn't be, through a proxy that wants the provider's tokens.
async fn keep_provider_tokens(app: &App, key: &str, provider: ProviderTokens) -> Result<(), CliError> {
    let _lock = auth::lock_tokens(app.config_dir()?).await?;
    auth::save_tokens(&app.tokens, key, &SignIn::Provider { provider }).await?;
    Ok(())
}

/// Writes what a sign-in to `key` changes in the config file: the `servers` table of its identity provider, which is
/// removed when `table` is `None`, and `--server` when it's given. Returns the default heap, cleared when the server
/// moved.
async fn write_config(
    args: &LoginArgs,
    app: &App,
    key: &str,
    table: Option<ServerSettings>,
) -> Result<Option<String>, CliError> {
    let write_server = args.shared.server.is_some();
    let key = key.to_owned();
    Ok(config::update_config(app.config_dir()?, move |file| {
        match table {
            Some(table) => {
                file.servers.insert(key.clone(), table);
            }
            None => {
                file.servers.remove(&key);
            }
        }
        if !write_server {
            return None;
        }
        // A default heap is one server's, so it goes when the server does.
        let moved = file.server.as_deref() != Some(key.as_str());
        file.server = Some(key);
        if moved { file.heap.take() } else { None }
    })
    .await?)
}

/// What a finished sign-in leaves to say.
struct SignedIn {
    me: Fetched<MeDto>,
    /// The default heap, cleared as it was another server's.
    dropped_heap: Option<String>,
}

/// Finishes the sign-in with `tokens`: reads who signed in, writes `--server` to the config file, keeps `tokens` in
/// place of any earlier sign-in to `key`, and revokes that one. What can fail comes first and the earlier sign-in's
/// end last, so a failure leaves the earlier sign-in as it was and the new one for [`abandon`].
async fn keep(
    args: &LoginArgs,
    app: &App,
    client: &ApiClient,
    key: &str,
    tokens: &StoredTokens,
) -> Result<SignedIn, CliError> {
    let me = client
        .get::<MeDto>(&["me"], NO_QUERY, &Credential::Bearer(tokens.access_token.clone()))
        .await?;
    // A table of an earlier sign-in at the identity provider would make every command look for its tokens, so it goes.
    let dropped_heap = if args.shared.server.is_some() || app.config.servers.contains_key(key) {
        write_config(args, app, key, None).await?
    } else {
        None
    };
    // Another `upheap` may be refreshing the earlier sign-in; replace and revoke it only once that's done.
    let _lock = auth::lock_tokens(app.config_dir()?).await?;
    let previous = match auth::load_tokens(&app.tokens, key).await {
        Ok(Some(SignIn::Upheap(previous))) => Some(previous),
        // An identity provider's sign-in isn't Upheap's to revoke.
        Ok(Some(SignIn::Provider { .. }) | None) => None,
        // Nothing the CLI can revoke: overwriting it is all that's left to do.
        Err(TokenStoreError::Corrupt { .. }) => None,
        Err(err) => return Err(err.into()),
    };
    auth::save_tokens(&app.tokens, key, &SignIn::Upheap(tokens.clone())).await?;
    if let Some(previous) = previous
        && let Err(err) = auth::revoke(client, &previous.refresh_token).await
    {
        tracing::warn!(error = %err, "can't revoke the earlier sign-in");
    }
    Ok(SignedIn { me, dropped_heap })
}

/// Ends a sign-in that couldn't be finished on the server, which would otherwise keep it open for 30 days with
/// nobody holding it. It never reached the keychain: saving is the last step that can fail. Best effort, as the
/// failure that led here is what gets reported.
async fn abandon(client: &ApiClient, tokens: &StoredTokens) {
    if let Err(err) = auth::revoke(client, &tokens.refresh_token).await {
        tracing::warn!(error = %err, "can't revoke the sign-in that couldn't be finished");
    }
}
