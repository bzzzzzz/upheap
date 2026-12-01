//! `upheap auth login --client-cert` behind a sign-on proxy that demands a client certificate: the certificate is
//! presented from the first request of the login on, kept in the config file, and presented by every command.
//!
//! The proxy is `proxy_sign_in.rs`'s, behind a TLS front that refuses a connection without a certificate.

mod common;
// The API tests use more of the fake provider than these do.
#[allow(dead_code)]
#[path = "../../api/tests/common/oidc.rs"]
mod oidc;
// The fake proxy has switches these tests leave alone.
#[allow(dead_code)]
#[path = "common/proxy.rs"]
mod proxy;

use anyhow::Result;
use cli::HttpClients;
use common::{TestCli, TestServer};
use googletest::prelude::*;
use oidc::{Claims, FakeProvider};
use proxy::{MutualTlsFront, ProviderBrowser, ProxySwitches, make_account, start_behind_proxy, start_mutual_tls_front};

/// Sam's account behind the proxy, the TLS front, and a machine that trusts the front's authority and signs Sam in at
/// the provider. It talks to the front.
async fn machine() -> Result<(MutualTlsFront, TestCli)> {
    let (front, cli, _switches) = machine_with_switches().await?;
    Ok((front, cli))
}

/// [`machine`], with the fake proxy's switches.
async fn machine_with_switches() -> Result<(MutualTlsFront, TestCli, std::sync::Arc<ProxySwitches>)> {
    let provider = FakeProvider::start().await?;
    let (server, switches) = start_behind_proxy(&provider).await?;
    let sam = Claims::verified("sam-sub", "sam@example.test", "Sam Doe");
    make_account(&server, &provider, sam.clone(), "sam").await?;
    let front = start_mutual_tls_front(&server).await?;
    let mut cli = TestCli::new(&server)?
        .with_browser(ProviderBrowser::new(&provider, sam))
        .with_http(HttpClients::trusting(front.root_pem.as_bytes())?);
    cli.env.server = Some(front.url.clone());
    Ok((front, cli, switches))
}

fn path(path: &std::path::Path) -> &str {
    path.to_str().unwrap_or_default()
}

#[gtest]
#[tokio::test]
async fn a_certificate_given_at_login_is_kept_and_presented_by_every_command() -> Result<()> {
    // Arrange
    let (front, cli) = machine().await?;

    // Act
    let login = cli
        .run(&[
            "auth",
            "login",
            "--client-cert",
            path(&front.cert),
            "--client-key",
            path(&front.key),
        ])
        .await;
    let items = cli.run(&["item", "list", "--heap", "sam/personal"]).await;

    // Assert
    expect_that!(login.exited(0), eq(true));
    expect_that!(items.exited(0), eq(true));
    let config = cli.config_text();
    expect_that!(
        config,
        contains_substring(format!("client_cert = {:?}", path(&front.cert)))
    );
    expect_that!(
        config,
        contains_substring(format!("client_key = {:?}", path(&front.key)))
    );
    expect_that!(config, not(contains_substring("client_cert_for_provider")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_login_without_the_certificate_can_not_reach_the_server() -> Result<()> {
    // Arrange
    let (_front, cli) = machine().await?;

    // Act
    let login = cli.run(&["auth", "login"]).await;

    // Assert
    expect_that!(login.stderr, contains_substring("can't reach the server"));
    expect_that!(login.exited(5), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_login_without_the_flags_keeps_the_certificate() -> Result<()> {
    // Arrange
    let (front, cli) = machine().await?;
    let first = cli
        .run(&[
            "auth",
            "login",
            "--client-cert",
            path(&front.cert),
            "--client-key",
            path(&front.key),
        ])
        .await;
    expect_that!(first.exited(0), eq(true));

    // Act
    let again = cli.run(&["auth", "login"]).await;
    let items = cli.run(&["item", "list", "--heap", "sam/personal"]).await;

    // Assert
    expect_that!(again.exited(0), eq(true));
    expect_that!(items.exited(0), eq(true));
    expect_that!(
        cli.config_text(),
        contains_substring(format!("client_cert = {:?}", path(&front.cert)))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_certificate_file_that_is_missing_fails_before_anything_is_written() -> Result<()> {
    // Arrange
    let (front, cli) = machine().await?;
    let missing = front.cert.with_file_name("missing.pem");

    // Act
    let login = cli
        .run(&[
            "auth",
            "login",
            "--client-cert",
            path(&missing),
            "--client-key",
            path(&front.key),
        ])
        .await;

    // Assert
    expect_that!(login.stderr, contains_substring(path(&missing)));
    expect_that!(login.exited(6), eq(true));
    expect_that!(cli.config_text(), eq(""));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_certificate_for_a_server_without_a_sign_on_proxy_is_a_usage_error() -> Result<()> {
    // Arrange: a server that publishes no `proxy.cli`.
    let server = TestServer::start().await?;
    let cli = TestCli::new(&server)?;
    let front = machine().await?.0;

    // Act
    let login = cli
        .run(&[
            "auth",
            "login",
            "--client-cert",
            path(&front.cert),
            "--client-key",
            path(&front.key),
        ])
        .await;

    // Assert
    expect_that!(
        login.stderr,
        contains_substring("--client-cert is only for a server behind a sign-on proxy")
    );
    expect_that!(login.exited(2), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_certificate_where_the_proxy_wont_say_how_to_sign_in_asks_for_the_settings() -> Result<()> {
    // Arrange: the proxy refuses `GET /api/v1/auth/oidc`, and the machine has no saved settings.
    let (front, cli, switches) = machine_with_switches().await?;
    switches.block_discovery();

    // Act
    let login = cli
        .run(&[
            "auth",
            "login",
            "--client-cert",
            path(&front.cert),
            "--client-key",
            path(&front.key),
        ])
        .await;

    // Assert: refused before any browser, pointing at --issuer and --client-id.
    expect_that!(login.exited(2), eq(true));
    expect_that!(login.stderr, contains_substring("--issuer"));
    expect_that!(login.stderr, not(contains_substring("Opening the browser")));
    expect_that!(cli.config_text(), eq(""));
    Ok(())
}
