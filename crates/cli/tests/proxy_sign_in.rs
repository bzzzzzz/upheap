//! `upheap auth login` behind a sign-on proxy: signing in at the identity provider, and every command sending its
//! tokens in the headers the proxy expects, refreshing them, and ending the sign-in.
//!
//! The provider is the API tests' fake one, and the proxy a stand-in in front of the real router.

mod common;
// The API tests use more of the fake provider than these do.
#[allow(dead_code)]
#[path = "../../api/tests/common/oidc.rs"]
mod oidc;
// `proxy_mtls.rs` uses its TLS front.
#[allow(dead_code)]
#[path = "common/proxy.rs"]
mod proxy;

use std::sync::atomic::Ordering;

use anyhow::{Context, Result};
use axum::response::IntoResponse;
use common::{ConsentBrowser, TestCli, TestServer};
use googletest::prelude::*;
use oidc::{Claims, FakeProvider};
use proxy::{CLI_CLIENT_ID, ProviderBrowser, make_account, start_behind_proxy};

/// A browser that comes back to the loopback with a code at once, whatever page it was sent to.
struct CallbackBrowser;

impl cli::Browser for CallbackBrowser {
    fn open(&self, url: &str) -> std::io::Result<()> {
        let url = reqwest::Url::parse(url).map_err(std::io::Error::other)?;
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        let back = format!("{}?code=any&state={}", query["redirect_uri"], query["state"]);
        tokio::spawn(async move {
            if let Ok(http) = reqwest::Client::builder().no_proxy().build() {
                let _ = http.get(back).send().await;
            }
        });
        Ok(())
    }
}

fn sam() -> Claims {
    Claims::verified("sam-sub", "sam@example.test", "Sam Doe")
}

/// Sam's account behind the proxy, and a machine whose browser signs Sam in at the provider.
async fn machine() -> Result<(FakeProvider, TestServer, std::sync::Arc<proxy::ProxySwitches>, TestCli)> {
    let provider = FakeProvider::start().await?;
    let (server, switches) = start_behind_proxy(&provider).await?;
    make_account(&server, &provider, sam(), "sam").await?;
    let cli = TestCli::new(&server)?.with_browser(ProviderBrowser::new(&provider, sam()));
    Ok((provider, server, switches, cli))
}

/// Moves the CLI's clock two hours on, past the tokens' expiry.
fn let_two_hours_pass(cli: &TestCli) {
    cli.clock_offset.store(2 * 60 * 60 * 1000, Ordering::SeqCst);
}

#[gtest]
#[tokio::test]
async fn login_finds_the_providers_settings_at_the_server_and_every_command_then_works_through_the_proxy() -> Result<()>
{
    // Arrange
    let (provider, server, _switches, cli) = machine().await?;

    // Act
    let login = cli.run(&["auth", "login"]).await;
    let heaps = cli.run(&["heap", "list", "--quiet"]).await;
    let added = cli
        .run(&["item", "add", "Check the proxy", "--heap", "sam/personal", "--quiet"])
        .await;
    let items = cli.run(&["item", "list", "--heap", "sam/personal"]).await;

    // Assert
    expect_that!(
        login.stdout,
        eq(&format!("Signed in to {} as Sam Doe (@sam).\n", server.url))
    );
    expect_that!(login.exited(0), eq(true));
    expect_that!(
        login.stderr,
        contains_substring(format!(
            "sends you to sign in at the identity provider {}, as client upheap-cli.",
            provider.issuer
        ))
    );
    let config = cli.config_text();
    expect_that!(config, contains_substring(format!("[servers.\"{}\"]", server.url)));
    expect_that!(
        config,
        contains_substring(format!("provider_issuer = \"{}\"", provider.issuer))
    );
    expect_that!(config, contains_substring("provider_client_id = \"upheap-cli\""));
    expect_that!(config, contains_substring("id_token_header = \"x-cli-id-token\""));
    expect_that!(
        config,
        contains_substring("access_token_header = \"x-cli-access-token\"")
    );
    expect_that!(
        cli.stored_provider(&server)?.map(|tokens| tokens.refresh_token),
        some(eq("refresh-1"))
    );
    expect_that!(heaps.stdout, eq("sam/personal\n"));
    expect_that!(heaps.exited(0), eq(true));
    expect_that!(added.stderr, eq(""));
    expect_that!(added.exited(0), eq(true));
    expect_that!(items.stdout, contains_substring("Check the proxy"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_server_that_publishes_another_issuer_than_the_one_signed_in_at_is_refused() -> Result<()> {
    // Arrange: the config file records another issuer for the server.
    let (provider, server, _switches, cli) = machine().await?;
    std::fs::write(
        cli.config_dir.path().join("config.toml"),
        format!(
            "[servers.\"{}\"]\nprovider_issuer = \"https://sso.other.test/realm\"\nprovider_client_id = \"upheap-cli\"\n\
             id_token_header = \"x-cli-id-token\"\nscopes = \"openid\"\n",
            server.url
        ),
    )?;
    let before = cli.config_text();

    // Act
    let login = cli.run(&["auth", "login"]).await;

    // Assert
    expect_that!(login.exited(3), eq(true));
    expect_that!(login.stderr, contains_substring(provider.issuer.as_str()));
    expect_that!(login.stderr, contains_substring("https://sso.other.test/realm"));
    expect_that!(login.stderr, contains_substring("upheap auth logout --server"));
    expect_that!(cli.config_text(), eq(&before));
    expect_that!(cli.stored_provider(&server)?, none());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_login_to_a_server_signed_in_to_before_doesnt_name_the_provider_again() -> Result<()> {
    // Arrange
    let (_provider, _server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;

    // Act
    let again = cli.run(&["auth", "login"]).await;

    // Assert
    expect_that!(again.exited(0), eq(true));
    expect_that!(again.stderr, not(contains_substring("sends you to sign in")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn login_without_the_published_settings_asks_for_the_issuer_and_the_client() -> Result<()> {
    // Arrange: the proxy blocks `GET /api/v1/auth/oidc` too.
    let (provider, server, switches, cli) = machine().await?;
    switches.block_discovery();

    // Act: the browser comes back with a code, which the blocked server can't be asked to exchange.
    let without = TestCli::new(&server)?
        .with_browser(CallbackBrowser)
        .run(&["auth", "login"])
        .await;
    let with = cli
        .run(&[
            "auth",
            "login",
            "--issuer",
            &provider.issuer,
            "--client-id",
            CLI_CLIENT_ID,
        ])
        .await;

    // Assert
    expect_that!(without.stderr, contains_substring("--issuer and --client-id"));
    expect_that!(without.exited(2), eq(true));
    expect_that!(
        with.stdout,
        eq(&format!("Signed in to {} as Sam Doe (@sam).\n", server.url))
    );
    expect_that!(with.exited(0), eq(true));
    expect_that!(cli.run(&["heap", "list", "--quiet"]).await.stdout, eq("sam/personal\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn login_with_a_device_code_signs_in_without_the_browser() -> Result<()> {
    // Arrange: the default browser of the test CLI fails to open anything.
    let (provider, server, _switches, cli) = machine().await?;
    provider.approve_devices(sam());

    // Act
    let login = cli.run(&["auth", "login", "--device"]).await;

    // Assert
    expect_that!(
        login.stdout,
        eq(&format!("Signed in to {} as Sam Doe (@sam).\n", server.url))
    );
    expect_that!(login.stderr, contains_substring(format!("{}activate", provider.issuer)));
    expect_that!(login.stderr, contains_substring("CODE-1"));
    expect_that!(login.exited(0), eq(true));
    expect_that!(
        cli.stored_provider(&server)?.map(|tokens| tokens.id_token),
        some(eq(&provider.last_id_token()?))
    );
    expect_that!(
        cli.config_text(),
        contains_substring(format!("[servers.\"{}\"]", server.url))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn login_with_a_device_code_needs_a_provider_that_offers_it() -> Result<()> {
    // Arrange
    let (provider, server, _switches, cli) = machine().await?;
    provider.no_device_flow();

    // Act
    let login = cli.run(&["auth", "login", "--device"]).await;

    // Assert
    expect_that!(login.stderr, contains_substring("doesn't offer device sign-in"));
    expect_that!(login.exited(4), eq(true));
    expect_that!(cli.stored_provider(&server)?, none());
    expect_that!(cli.config_text(), not(contains_substring("[servers.")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn login_with_a_device_code_needs_a_server_behind_a_proxy() -> Result<()> {
    let server = TestServer::start().await?;
    let cli = TestCli::new(&server)?;

    let login = cli.run(&["auth", "login", "--device"]).await;

    expect_that!(login.stderr, contains_substring("--device"));
    expect_that!(login.exited(2), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_issuer_and_the_client_go_together() -> Result<()> {
    let (_provider, _server, _switches, cli) = machine().await?;

    let login = cli
        .run(&["auth", "login", "--issuer", "https://sso.example.test"])
        .await;

    expect_that!(login.stderr, contains_substring("--client-id"));
    expect_that!(login.exited(2), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_stale_token_is_refreshed_and_the_new_tokens_are_kept() -> Result<()> {
    // Arrange
    let (provider, server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    let first = cli.stored_provider(&server)?.context("signed in")?;
    let_two_hours_pass(&cli);

    // Act
    let heaps = cli.run(&["heap", "list", "--quiet"]).await;

    // Assert
    expect_that!(heaps.stdout, eq("sam/personal\n"));
    expect_that!(heaps.exited(0), eq(true));
    let kept = cli.stored_provider(&server)?.context("still signed in")?;
    expect_that!(kept.refresh_token, not(eq(&first.refresh_token)));
    expect_that!(kept.access_token, not(eq(&first.access_token)));
    expect_that!(kept.id_token, eq(&provider.last_id_token()?));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_rotated_refresh_the_keychain_cant_keep_is_ended_at_the_provider() -> Result<()> {
    // Arrange
    let (provider, server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    let_two_hours_pass(&cli);
    cli.tokens.refuse_saves();

    // Act
    let heaps = cli.run(&["heap", "list"]).await;

    // Assert: the old refresh token is spent, so the new one is revoked and the sign-in forgotten.
    expect_that!(heaps.exited(6), eq(true));
    expect_that!(provider.revoked().len(), eq(1));
    expect_that!(cli.stored_provider(&server)?, none());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_refresh_the_keychain_cant_keep_leaves_an_unrotated_refresh_token_signed_in() -> Result<()> {
    // Arrange
    let (provider, server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    let signed_in = cli.stored_provider(&server)?.context("signed in")?;
    provider.keep_refresh_tokens();
    let_two_hours_pass(&cli);
    cli.tokens.refuse_saves();

    // Act
    let heaps = cli.run(&["heap", "list"]).await;

    // Assert: the stored refresh token is still good, so it is neither revoked nor forgotten.
    expect_that!(heaps.exited(6), eq(true));
    expect_that!(provider.revoked(), is_empty());
    expect_that!(
        cli.stored_provider(&server)?.map(|tokens| tokens.refresh_token),
        some(eq(&signed_in.refresh_token))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_refused_refresh_forgets_the_sign_in() -> Result<()> {
    // Arrange
    let (provider, server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    provider.refuse_refresh();
    let_two_hours_pass(&cli);

    // Act
    let heaps = cli.run(&["heap", "list"]).await;

    // Assert
    expect_that!(
        heaps.stderr,
        eq(&format!(
            "error: not signed in to {}\nhint: sign in with `upheap auth login`\n",
            server.url
        ))
    );
    expect_that!(heaps.exited(4), eq(true));
    expect_that!(cli.stored_provider(&server)?, none());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_refresh_without_an_id_token_forgets_the_sign_in() -> Result<()> {
    // Arrange
    let (provider, server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    provider.refresh_without_id_token();
    let_two_hours_pass(&cli);

    // Act
    let heaps = cli.run(&["heap", "list"]).await;

    // Assert
    expect_that!(heaps.stderr, contains_substring("not signed in to"));
    expect_that!(
        heaps.stderr,
        contains_substring("hint: sign in with `upheap auth login`")
    );
    expect_that!(heaps.exited(4), eq(true));
    expect_that!(cli.stored_provider(&server)?, none());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_proxy_that_refuses_the_session_reads_as_signed_out_and_keeps_the_tokens() -> Result<()> {
    // Arrange
    let (_provider, server, switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    switches.refuse_all();

    // Act
    let heaps = cli.run(&["heap", "list"]).await;

    // Assert
    expect_that!(
        heaps.stderr,
        eq(&format!(
            "error: not signed in to {}\nhint: sign in with `upheap auth login`\n",
            server.url
        ))
    );
    expect_that!(heaps.exited(4), eq(true));
    expect_that!(cli.stored_provider(&server)?, some(anything()));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_person_without_an_account_is_told_to_open_the_server_in_a_browser() -> Result<()> {
    // Arrange: nobody made Sam's account.
    let provider = FakeProvider::start().await?;
    let (server, _switches) = start_behind_proxy(&provider).await?;
    let cli = TestCli::new(&server)?.with_browser(ProviderBrowser::new(&provider, sam()));

    // Act
    let login = cli.run(&["auth", "login"]).await;

    // Assert
    expect_that!(
        login.stderr,
        contains_substring("hint: open the server in a browser once")
    );
    expect_that!(login.exited(4), eq(true));
    expect_that!(cli.stored_provider(&server)?, none());
    expect_that!(cli.config_text(), not(contains_substring("servers")));
    // The sign-in that couldn't be finished is ended at the provider.
    expect_that!(provider.revoked().len(), eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn logout_revokes_the_refresh_token_at_the_provider_and_forgets_everything() -> Result<()> {
    // Arrange
    let (provider, server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    let signed_in = cli.stored_provider(&server)?.context("signed in")?;

    // Act
    let logout = cli.run(&["auth", "logout"]).await;
    let heaps = cli.run(&["heap", "list"]).await;

    // Assert
    expect_that!(logout.stdout, eq(&format!("Signed out of {}.\n", server.url)));
    expect_that!(logout.exited(0), eq(true));
    expect_that!(provider.revoked(), eq(&vec![signed_in.refresh_token]));
    expect_that!(cli.stored_provider(&server)?, none());
    expect_that!(cli.config_text(), not(contains_substring("servers")));
    expect_that!(heaps.stderr, contains_substring("not signed in to"));
    expect_that!(heaps.exited(4), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_local_logout_leaves_the_provider_alone() -> Result<()> {
    let (provider, server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;

    let logout = cli.run(&["auth", "logout", "--local"]).await;

    expect_that!(logout.exited(0), eq(true));
    expect_that!(provider.revoked(), is_empty());
    expect_that!(cli.stored_provider(&server)?, none());
    expect_that!(cli.config_text(), not(contains_substring("servers")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_login_at_the_server_itself_drops_the_table_of_an_earlier_provider_sign_in() -> Result<()> {
    // Arrange: a server that doesn't publish a provider, and a config left from when it had one.
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada Lovelace").await?;
    let cli = TestCli::new(&server)?.with_browser(ConsentBrowser::allowing(&server, &ada));
    std::fs::write(
        cli.config_dir.path().join("config.toml"),
        format!(
            "[servers.\"{}\"]\nprovider_issuer = \"https://sso.example.test\"\nprovider_client_id = \"upheap-cli\"\n\
             id_token_header = \"x-cli-id-token\"\nscopes = \"openid\"\n",
            server.url
        ),
    )?;

    // Act
    let login = cli.run(&["auth", "login"]).await;
    let heaps = cli.run(&["heap", "list", "--quiet"]).await;

    // Assert
    expect_that!(login.exited(0), eq(true));
    expect_that!(cli.config_text(), not(contains_substring("servers")));
    expect_that!(cli.stored(&server)?, some(anything()));
    expect_that!(heaps.stdout, eq("ada/personal\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_provider_that_cant_be_reached_on_refresh_exits_5_and_keeps_the_sign_in() -> Result<()> {
    // Arrange: the saved table names an issuer nobody listens at.
    let (_provider, server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    let config = cli.config_text();
    let issuer = config
        .lines()
        .find_map(|line| line.strip_prefix("provider_issuer = \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .context("the saved issuer")?
        .to_owned();
    std::fs::write(
        cli.config_dir.path().join("config.toml"),
        config.replace(&issuer, "http://127.0.0.1:1/realm/"),
    )?;
    let_two_hours_pass(&cli);

    // Act
    let heaps = cli.run(&["heap", "list"]).await;

    // Assert
    expect_that!(heaps.exited(5), eq(true));
    expect_that!(cli.stored_provider(&server)?, some(anything()));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_logout_the_provider_cant_do_keeps_the_sign_in_until_it_is_local() -> Result<()> {
    // Arrange
    let (provider, server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    provider.fail_discovery();

    // Act
    let logout = cli.run(&["auth", "logout"]).await;
    let kept = (cli.stored_provider(&server)?.is_some(), cli.config_text());
    let local = cli.run(&["auth", "logout", "--local"]).await;

    // Assert
    expect_that!(logout.stderr, contains_substring("can't end the sign-in on the server"));
    expect_that!(logout.exited(0), eq(false));
    expect_that!(kept.0, eq(true));
    expect_that!(kept.1, contains_substring("[servers."));
    expect_that!(local.exited(0), eq(true));
    expect_that!(local.stderr, contains_substring("at the identity provider"));
    expect_that!(cli.stored_provider(&server)?, none());
    expect_that!(cli.config_text(), not(contains_substring("servers")));
    expect_that!(provider.revoked(), is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn login_after_a_refused_refresh_uses_the_saved_table_when_the_proxy_blocks_the_settings() -> Result<()> {
    // Arrange: signed in once, the provider ended the session, and the proxy blocks `GET /api/v1/auth/oidc`.
    let (provider, server, switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    provider.refuse_refresh();
    let_two_hours_pass(&cli);
    cli.run(&["heap", "list"]).await;
    switches.block_discovery();
    // The provider's new tokens are stamped by the real clock.
    cli.clock_offset.store(0, Ordering::SeqCst);

    // Act
    let login = cli.run(&["auth", "login"]).await;
    let heaps = cli.run(&["heap", "list", "--quiet"]).await;

    // Assert
    expect_that!(
        login.stdout,
        eq(&format!("Signed in to {} as Sam Doe (@sam).\n", server.url))
    );
    expect_that!(login.exited(0), eq(true));
    expect_that!(cli.stored_provider(&server)?, some(anything()));
    expect_that!(heaps.stdout, eq("sam/personal\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn login_falls_back_to_the_server_when_only_the_settings_are_redirected() -> Result<()> {
    // Arrange: a server with no provider, behind a proxy that redirects `GET /api/v1/auth/oidc` and nothing else.
    let now = domain::Timestamp::from_millis(chrono::Utc::now().timestamp_millis()).context("now in range")?;
    let server = TestServer::start_configured(
        std::sync::Arc::new(service::SystemRandom),
        now,
        |_| {},
        |router| {
            router.layer(axum::middleware::from_fn(
                |request: axum::extract::Request, next: axum::middleware::Next| async move {
                    if request.uri().path() == "/api/v1/auth/oidc" {
                        return (
                            axum::http::StatusCode::FOUND,
                            [(axum::http::header::LOCATION, "/login")],
                        )
                            .into_response();
                    }
                    next.run(request).await
                },
            ))
        },
    )
    .await?;
    let ada = server.register("ada", "Ada Lovelace").await?;
    let cli = TestCli::new(&server)?.with_browser(ConsentBrowser::allowing(&server, &ada));

    // Act
    let login = cli.run(&["auth", "login"]).await;
    let heaps = cli.run(&["heap", "list", "--quiet"]).await;

    // Assert
    expect_that!(login.exited(0), eq(true));
    expect_that!(cli.stored(&server)?, some(anything()));
    expect_that!(heaps.stdout, eq("ada/personal\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_token_endpoint_on_another_host_is_recorded_at_sign_in_and_refreshed_at() -> Result<()> {
    // Arrange
    let (provider, _server, _switches, cli) = machine().await?;
    provider.endpoints_on_localhost();

    // Act
    let login = cli.run(&["auth", "login"]).await;
    let_two_hours_pass(&cli);
    let heaps = cli.run(&["heap", "list", "--quiet"]).await;

    // Assert
    expect_that!(login.exited(0), eq(true));
    expect_that!(
        cli.config_text(),
        contains_substring("provider_hosts = [\"localhost\"]")
    );
    expect_that!(heaps.stdout, eq("sam/personal\n"));
    expect_that!(heaps.exited(0), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_refresh_at_a_token_endpoint_that_moved_to_another_host_is_refused_and_keeps_the_sign_in() -> Result<()> {
    // Arrange: nothing but the issuer's host was recorded, then the provider moves its token endpoint.
    let (provider, server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    let signed_in = cli.stored_provider(&server)?.context("signed in")?;
    provider.endpoints_on_localhost();
    let_two_hours_pass(&cli);

    // Act
    let heaps = cli.run(&["heap", "list"]).await;

    // Assert
    expect_that!(heaps.exited(3), eq(true));
    expect_that!(
        heaps.stderr,
        contains_substring(format!(
            "{}token",
            provider.issuer.replacen("127.0.0.1", "localhost", 1)
        ))
    );
    expect_that!(
        cli.stored_provider(&server)?.map(|tokens| tokens.refresh_token),
        some(eq(&signed_in.refresh_token))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_logout_does_not_call_a_revocation_endpoint_that_moved_to_another_host() -> Result<()> {
    // Arrange
    let (provider, server, _switches, cli) = machine().await?;
    cli.run(&["auth", "login"]).await;
    provider.endpoints_on_localhost();

    // Act
    let logout = cli.run(&["auth", "logout"]).await;

    // Assert
    expect_that!(logout.exited(0), eq(true));
    expect_that!(logout.stdout, eq(&format!("Signed out of {}.\n", server.url)));
    expect_that!(logout.stderr, contains_substring("forgotten here only"));
    expect_that!(provider.revoked(), is_empty());
    expect_that!(cli.stored_provider(&server)?, none());
    expect_that!(cli.config_text(), not(contains_substring("servers")));
    Ok(())
}
