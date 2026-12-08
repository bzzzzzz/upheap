//! `upheap auth logout [--local]`: ends the sign-in on the server and forgets it.

use clap::Args;

use crate::auth::{self, AuthError, SignIn, StoredTokens, TokenStoreError, provider};
use crate::commands::SharedArgs;
use crate::config::{self, ServerSettings, server_key};
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct LogoutArgs {
    /// Only forget the sign-in on this machine, without asking the server to end it: for a server that's gone. The
    /// sign-in stays usable, by whoever holds a copy of its tokens, until they expire
    #[arg(long)]
    pub local: bool,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Revokes the stored refresh token, which ends every token of the sign-in, then removes it from the keychain. Not
/// being signed in is nothing to do. When the server can't revoke it the token is kept, so trying again later
/// still revokes it; `--local` forgets it without asking. It uses `POST /oauth/revoke`, not `POST /auth/logout`,
/// which ends only a session cookie and answers `204` to a bearer token without revoking it.
pub async fn run(args: LogoutArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let server = app.server(&args.shared)?;
    let key = server_key(&server);
    if let Some(settings) = app.config.servers.get(&key) {
        return provider_logout(&args, app, out, &key, settings).await;
    }
    let client = app.client(server)?;
    // A refresh in another `upheap` would replace the token being revoked.
    let _lock = auth::lock_tokens(app.config_dir()?).await?;
    let stored = match auth::load_tokens(&app.tokens, &key).await {
        // An entry the CLI can't read has no token to revoke, but `--local` can still forget it.
        Err(TokenStoreError::Corrupt { .. }) if args.local => Stored::Unreadable,
        Err(err) => return Err(err.into()),
        // An identity provider's sign-in has no table here to explain it: there is none left to revoke at the server.
        Ok(Some(SignIn::Provider { .. })) => Stored::Unreadable,
        Ok(Some(SignIn::Upheap(tokens))) => Stored::Tokens(tokens),
        Ok(None) => {
            if out.mode() == Mode::Human {
                out.line(&format!("Not signed in to {key}; nothing to do."))?;
            }
            return Ok(());
        }
    };
    if let (Stored::Tokens(tokens), false) = (&stored, args.local) {
        auth::revoke(&client, &tokens.refresh_token)
            .await
            .map_err(AuthError::Revoke)?;
    }
    auth::delete_tokens(&app.tokens, &key).await?;
    if out.mode() == Mode::Human {
        out.line(&format!("Signed out of {key}."))?;
    }
    if args.local {
        out.note(
            "The sign-in was forgotten here only: it may stay open on the server until its tokens expire, up to 30 \
             days from their last use.",
        )?;
    }
    Ok(())
}

/// [`run`] for a server signed in to at its identity provider: revokes the refresh token there, when the provider has a
/// revocation endpoint, then forgets the sign-in and the server's settings. `--local` leaves the provider out of it.
async fn provider_logout(
    args: &LogoutArgs,
    app: &App,
    out: &mut Output,
    key: &str,
    settings: &ServerSettings,
) -> Result<(), CliError> {
    // A refresh in another `upheap` would replace the token being revoked.
    let _lock = auth::lock_tokens(app.config_dir()?).await?;
    let refresh_token = match auth::load_tokens(&app.tokens, key).await {
        // An entry the CLI can't read has no token to revoke, but `--local` can still forget it.
        Err(TokenStoreError::Corrupt { .. }) if args.local => None,
        Err(err) => return Err(err.into()),
        Ok(Some(SignIn::Provider { provider })) => Some(provider.refresh_token),
        // A sign-in to the server itself, left over from before the table: nothing to revoke at the provider.
        Ok(Some(SignIn::Upheap(_))) => None,
        Ok(None) => {
            forget_settings(app, key).await?;
            if out.mode() == Mode::Human {
                out.line(&format!("Not signed in to {key}; nothing to do."))?;
            }
            return Ok(());
        }
    };
    // Whether the provider was asked to end the sign-in, and did.
    let mut revoked = false;
    if let (Some(refresh_token), false) = (&refresh_token, args.local) {
        let issuer = config::resolve_server(Some(&settings.provider_issuer), None, None)?;
        let client = app.provider_client(issuer, settings)?;
        // A provider that can't be asked keeps the sign-in, as a revocation that fails does.
        let endpoints = match provider::discover(&client).await {
            Ok(endpoints) => Some(endpoints),
            Err(AuthError::Client(err)) => return Err(AuthError::Revoke(err).into()),
            // An endpoint the CLI won't send the refresh token to: the sign-in is forgotten here only, and the note says
            // why.
            Err(err @ AuthError::ProviderEndpoint { .. }) => {
                out.note(&format!("Not asking the identity provider to end the sign-in: {err}."))?;
                None
            }
            Err(err) => return Err(err.into()),
        };
        match endpoints.and_then(|endpoints| endpoints.revocation) {
            Some(url) if provider::known_host(&url, client.server(), &settings.provider_hosts) => {
                provider::revoke(&client, url, settings, refresh_token)
                    .await
                    .map_err(AuthError::Revoke)?;
                revoked = true;
            }
            Some(url) => out.note(&format!(
                "Not asking the identity provider to end the sign-in: its revocation endpoint {url} is on a host it \
                 didn't use at sign-in."
            ))?,
            None => {}
        }
    }
    auth::delete_tokens(&app.tokens, key).await?;
    forget_settings(app, key).await?;
    if out.mode() == Mode::Human {
        out.line(&format!("Signed out of {key}."))?;
    }
    if refresh_token.is_some() && !revoked {
        out.note(
            "The sign-in was forgotten here only: it may stay open at the identity provider until its tokens expire.",
        )?;
    }
    Ok(())
}

/// Removes the server's `servers` table from the config file.
async fn forget_settings(app: &App, key: &str) -> Result<(), CliError> {
    let key = key.to_owned();
    config::update_config(app.config_dir()?, move |file| {
        file.servers.remove(&key);
    })
    .await?;
    Ok(())
}

/// What the keychain holds for the server.
enum Stored {
    Tokens(StoredTokens),
    /// An entry that isn't one the CLI wrote, or no longer reads.
    Unreadable,
}
