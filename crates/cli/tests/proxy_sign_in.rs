//! `upheap auth login` behind a sign-on proxy: signing in at the identity provider, and every command sending its
//! tokens in the headers the proxy expects, refreshing them, and ending the sign-in.
//!
//! The provider is the API tests' fake one, and the proxy a stand-in in front of the real router.

mod common;
// The API tests use more of the fake provider than these do.
#[allow(dead_code)]
#[path = "../../api/tests/common/oidc.rs"]
mod oidc;
#[path = "common/proxy.rs"]
mod proxy;

use std::sync::atomic::Ordering;

use anyhow::{Context, Result};
use common::{ConsentBrowser, TestCli, TestServer};
use googletest::prelude::*;
use oidc::{Claims, FakeProvider};
use proxy::{CLI_CLIENT_ID, ProviderBrowser, make_account, start_behind_proxy};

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
async fn login_without_the_published_settings_asks_for_the_issuer_and_the_client() -> Result<()> {
    // Arrange: the proxy blocks `GET /api/v1/auth/oidc` too.
    let (provider, server, switches, cli) = machine().await?;
    switches.block_discovery();

    // Act
    let without = cli.run(&["auth", "login"]).await;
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
