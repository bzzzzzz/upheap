//! Sends plain-text mail: over SMTP, or for development and CI to files or the log. Built once at startup from the
//! server's `MAIL_URL` and `MAIL_FROM` settings; see architecture.md, Configuration and deployment.

use std::path::{Path, PathBuf};

use lettre::message::Mailbox;
use lettre::message::header::ContentType;
use lettre::transport::smtp::AsyncSmtpTransport;
use lettre::{AsyncTransport, Message, Tokio1Executor};
use tokio::io::AsyncWriteExt;
use url::Url;
use uuid::Uuid;

/// One plain-text mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub to: String,
    pub subject: String,
    pub body: String,
}

/// Why a mailer couldn't be built from its settings. None of them holds the SMTP password.
#[derive(Debug, thiserror::Error)]
pub enum MailerError {
    /// The mail URL isn't one this crate can use; the reason never repeats the URL.
    #[error("{0}")]
    InvalidUrl(String),
    #[error("the sender isn't an email address")]
    InvalidSender(#[source] lettre::address::AddressError),
}

/// Why a mail wasn't sent.
#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("the recipient isn't an email address")]
    InvalidRecipient(#[source] lettre::address::AddressError),
    #[error("the mail wasn't sent")]
    Transport(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Where a mailer's mail goes.
#[derive(Debug)]
enum Transport {
    Smtp(AsyncSmtpTransport<Tokio1Executor>),
    /// The directory each mail is written into, as its own file.
    File(PathBuf),
    Log,
}

/// Sends mail from one configured sender.
#[derive(Debug)]
pub struct Mailer {
    from: Mailbox,
    transport: Transport,
    description: String,
}

impl Mailer {
    /// Builds a mailer from `MAIL_URL` (`smtps://`, `smtp://`, `file://` or `log:`) and `MAIL_FROM`. Does no network
    /// IO.
    pub fn new(url: &str, from: &str) -> Result<Self, MailerError> {
        let from: Mailbox = from.parse().map_err(MailerError::InvalidSender)?;
        let (transport, description) = if url == "log:" {
            (Transport::Log, url.to_owned())
        } else if let Some(dir) = url.strip_prefix("file://") {
            if !Path::new(dir).is_dir() {
                return Err(MailerError::InvalidUrl(format!("directory {dir} doesn't exist")));
            }
            (Transport::File(PathBuf::from(dir)), url.to_owned())
        } else if url.starts_with("smtps://") || url.starts_with("smtp://") {
            build_smtp(url)?
        } else {
            return Err(MailerError::InvalidUrl(
                "must start with smtps://, smtp://, file:// or log:".to_owned(),
            ));
        };
        Ok(Self {
            from,
            transport,
            description,
        })
    }

    /// Sends `mail` from the configured sender. Fails when `mail.to` isn't an address or the transport fails.
    pub async fn send(&self, mail: Mail) -> Result<(), SendError> {
        let to: Mailbox = mail.to.parse().map_err(SendError::InvalidRecipient)?;
        // From and To are set, and those are all the builder requires.
        #[allow(clippy::expect_used)]
        let message = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(mail.subject.as_str())
            .header(ContentType::TEXT_PLAIN)
            .body(mail.body.clone())
            .expect("a message with a sender and a recipient builds");
        match &self.transport {
            Transport::Smtp(transport) => transport.send(message).await.map(drop).map_err(boxed),
            Transport::File(dir) => write_mail(dir, &message).await.map_err(boxed),
            Transport::Log => {
                tracing::info!(to = %mail.to, subject = %mail.subject, body = %mail.body, "mail written to the log");
                Ok(())
            }
        }
    }

    /// Where mail goes: the transport's scheme, and for SMTP its host and port, never the user or password. For logs
    /// and the test command.
    pub fn describe(&self) -> &str {
        &self.description
    }

    /// Whether mail is written to the log or to files here instead of being sent.
    pub fn is_local(&self) -> bool {
        matches!(self.transport, Transport::Log | Transport::File(_))
    }

    /// The sender.
    pub fn from(&self) -> &Mailbox {
        &self.from
    }
}

/// An SMTP transport from an `smtps://` or `smtp://` URL, and its description: scheme, host and port only, since a
/// password with an unencoded `/`, `?` or `#` can end up in any other part. Such a URL is refused: a password that
/// starts with digits would otherwise be read as the port, with the user as the host, and both would be logged as
/// the description. `smtp://` always requires STARTTLS:
/// lettre's `tls=opportunistic`, or no `tls=` at all, would send the password in cleartext to a server, or a
/// man in the middle, that doesn't offer it.
fn build_smtp(url: &str) -> Result<(Transport, String), MailerError> {
    let mut parsed = Url::parse(url).map_err(|error| MailerError::InvalidUrl(error.to_string()))?;
    if !matches!(parsed.path(), "" | "/")
        || parsed.fragment().is_some()
        || parsed.query().is_some_and(|query| query.contains('@'))
    {
        return Err(MailerError::InvalidUrl(
            "has a path or a stray @: percent-encode /, ?, # and @ in the user and password".to_owned(),
        ));
    }
    let starttls = parsed.scheme() == "smtp";
    if starttls {
        match parsed
            .query_pairs()
            .find(|(key, _)| key == "tls")
            .map(|(_, value)| value.into_owned())
        {
            None => {
                parsed.query_pairs_mut().append_pair("tls", "required");
            }
            Some(value) if value == "required" => {}
            Some(_) => {
                return Err(MailerError::InvalidUrl(
                    "smtp:// always requires STARTTLS; leave tls= out, or use smtps://".to_owned(),
                ));
            }
        }
    }
    let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(parsed.as_str())
        .map_err(|error| MailerError::InvalidUrl(error.to_string()))?
        .build();
    let port = parsed.port().unwrap_or(if starttls { 587 } else { 465 });
    let description = format!("{}://{}:{port}", parsed.scheme(), parsed.host_str().unwrap_or_default());
    Ok((Transport::Smtp(transport), description))
}

/// Writes `message` as a new `<uuid v7>.eml` in `dir`. On Unix the file is made with mode 0600, so it is never
/// readable by anyone else: it holds links that sign people in.
///
/// The mail is written to `<uuid v7>.eml.tmp` first and renamed once whole. A rename within a directory is atomic,
/// so whoever reads `*.eml` (the tests, an operator watching the folder) never sees an empty or partial mail.
async fn write_mail(dir: &Path, message: &Message) -> std::io::Result<()> {
    let name = format!("{}.eml", Uuid::now_v7());
    let (temp, path) = (dir.join(format!("{name}.tmp")), dir.join(name));
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&temp).await?;
    let written = async {
        file.write_all(&message.formatted()).await?;
        file.flush().await?;
        drop(file);
        tokio::fs::rename(&temp, &path).await
    }
    .await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(&temp).await;
    }
    written
}

fn boxed(error: impl std::error::Error + Send + Sync + 'static) -> SendError {
    SendError::Transport(Box::new(error))
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    const FROM: &str = "Upheap <upheap@example.com>";

    #[gtest]
    fn smtp_urls_show_their_tls_and_never_the_credentials() -> Result<()> {
        // Arrange
        let urls = [
            "smtps://user:s3cret@smtp.example.com",
            "smtp://user:s3cret@smtp.example.com:2525",
            "smtp://user:s3cret@smtp.example.com?tls=required",
        ];

        // Act
        let described: Vec<String> = urls
            .iter()
            .map(|url| Mailer::new(url, FROM).map(|mailer| mailer.describe().to_owned()))
            .collect::<std::result::Result<_, _>>()
            .or_fail()?;

        // Assert
        expect_that!(
            described,
            elements_are![
                eq("smtps://smtp.example.com:465"),
                eq("smtp://smtp.example.com:2525"),
                eq("smtp://smtp.example.com:587"),
            ]
        );
        expect_that!(described.concat(), not(contains_substring("s3cret")));
        expect_that!(Mailer::new(urls[0], FROM).or_fail()?.is_local(), eq(false));
        Ok(())
    }

    #[gtest]
    fn the_other_urls_are_described_as_given() -> Result<()> {
        // Arrange
        let dir = tempfile::tempdir().or_fail()?;
        let url = format!("file://{}", dir.path().display());

        // Act
        let (file, log) = (Mailer::new(&url, FROM).or_fail()?, Mailer::new("log:", FROM).or_fail()?);

        // Assert
        expect_that!(file.describe(), eq(&url));
        expect_that!(log.describe(), eq("log:"));
        expect_that!((file.is_local(), log.is_local()), eq((true, true)));
        Ok(())
    }

    #[gtest]
    fn bad_settings_are_named() {
        expect_that!(
            Mailer::new("http://x", FROM),
            err(matches_pattern!(MailerError::InvalidUrl(contains_substring(
                "must start with"
            ))))
        );
        expect_that!(
            Mailer::new("smtps://", FROM),
            err(matches_pattern!(MailerError::InvalidUrl(_)))
        );
        expect_that!(
            Mailer::new("smtp://apikey:4821/xyz@smtp.example.com", FROM),
            err(matches_pattern!(MailerError::InvalidUrl(contains_substring(
                "percent-encode"
            ))))
        );
        expect_that!(
            Mailer::new("smtps://apikey:4821?x@smtp.example.com", FROM),
            err(matches_pattern!(MailerError::InvalidUrl(contains_substring(
                "percent-encode"
            ))))
        );
        expect_that!(
            Mailer::new("smtp://u:p@smtp.example.com?tls=opportunistic", FROM),
            err(matches_pattern!(MailerError::InvalidUrl(contains_substring(
                "STARTTLS"
            ))))
        );
        expect_that!(
            Mailer::new("file:///no/such/upheap/dir", FROM),
            err(matches_pattern!(MailerError::InvalidUrl(contains_substring(
                "doesn't exist"
            ))))
        );
        expect_that!(
            Mailer::new("log:", "not an address"),
            err(matches_pattern!(MailerError::InvalidSender(_)))
        );
    }

    #[gtest]
    #[tokio::test]
    async fn a_file_mailer_writes_one_plain_text_eml() -> Result<()> {
        // Arrange
        let dir = tempfile::tempdir().or_fail()?;
        let mailer = Mailer::new(&format!("file://{}", dir.path().display()), FROM).or_fail()?;
        let mail = Mail {
            to: "ana@example.com".into(),
            subject: "Hello Ana".into(),
            body: "A line of text.".into(),
        };

        // Act
        mailer.send(mail).await.or_fail()?;

        // Assert
        let files: Vec<_> = std::fs::read_dir(dir.path())
            .or_fail()?
            .collect::<std::result::Result<_, _>>()
            .or_fail()?;
        verify_that!(files, len(eq(1)))?;
        let text = std::fs::read_to_string(files[0].path()).or_fail()?;
        expect_that!(text, contains_substring("To: ana@example.com"));
        expect_that!(text, contains_substring("From: Upheap <upheap@example.com>"));
        expect_that!(text, contains_substring("Subject: Hello Ana"));
        expect_that!(text, contains_substring("text/plain"));
        expect_that!(text, contains_substring("A line of text."));
        Ok(())
    }

    #[gtest]
    #[tokio::test]
    async fn a_file_mailer_leaves_only_whole_eml_files_behind() -> Result<()> {
        // Arrange
        let dir = tempfile::tempdir().or_fail()?;
        let mailer = Mailer::new(&format!("file://{}", dir.path().display()), FROM).or_fail()?;
        let mail = |n: usize| Mail {
            to: "ana@example.com".into(),
            subject: format!("Mail {n}"),
            body: format!("Body {n}"),
        };

        // Act
        for n in 0..3 {
            mailer.send(mail(n)).await.or_fail()?;
        }

        // Assert
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .or_fail()?
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
            .collect::<std::result::Result<_, _>>()
            .or_fail()?;
        verify_that!(names, each(ends_with(".eml")))?;
        verify_that!(names, len(eq(3)))?;
        for name in &names {
            let text = std::fs::read_to_string(dir.path().join(name)).or_fail()?;
            expect_that!(text, contains_substring("Body "));
        }
        Ok(())
    }

    #[cfg(unix)]
    #[gtest]
    #[tokio::test]
    async fn a_file_mailer_writes_files_only_its_user_can_read() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        // Arrange
        let dir = tempfile::tempdir().or_fail()?;
        let mailer = Mailer::new(&format!("file://{}", dir.path().display()), FROM).or_fail()?;
        let mail = Mail {
            to: "ana@example.com".into(),
            subject: "Hello Ana".into(),
            body: "A line of text.".into(),
        };

        // Act
        mailer.send(mail).await.or_fail()?;

        // Assert
        let file = std::fs::read_dir(dir.path()).or_fail()?.next().or_fail()?.or_fail()?;
        let mode = file.metadata().or_fail()?.permissions().mode() & 0o777;
        expect_that!(mode, eq(0o600));
        Ok(())
    }

    #[gtest]
    #[tokio::test]
    async fn a_recipient_that_isnt_an_address_writes_nothing() -> Result<()> {
        // Arrange
        let dir = tempfile::tempdir().or_fail()?;
        let mailer = Mailer::new(&format!("file://{}", dir.path().display()), FROM).or_fail()?;
        let mail = Mail {
            to: "nobody".into(),
            subject: "Hi".into(),
            body: "Hi".into(),
        };

        // Act
        let result = mailer.send(mail).await;

        // Assert
        expect_that!(result, err(matches_pattern!(SendError::InvalidRecipient(_))));
        expect_that!(std::fs::read_dir(dir.path()).or_fail()?.count(), eq(0));
        Ok(())
    }
}
