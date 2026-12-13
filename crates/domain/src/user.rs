//! Users and their credentials rules.

use crate::handle::Handle;
use crate::ids::coded_enum;
use crate::text::{parse_name, parse_required};
use crate::validation::{Field, ValidationError};
use crate::{Timestamp, UserId, Version};

/// A normalised email address: trimmed and lowercased, with one `@` and something on both sides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Email(String);

impl Email {
    /// RFC 5321 limits a forward path to 254 characters.
    pub const MAX_CHARS: usize = 254;

    pub fn parse(raw: &str) -> Result<Self, ValidationError> {
        let normalised = raw.trim().to_lowercase();
        let Some((local, domain)) = normalised.split_once('@') else {
            return Err(ValidationError::EmailInvalid);
        };
        let well_formed = !local.is_empty()
            && !domain.is_empty()
            && !domain.contains('@')
            && !normalised.chars().any(|c| c.is_whitespace() || c.is_control())
            && normalised.chars().count() <= Self::MAX_CHARS;
        if !well_formed {
            return Err(ValidationError::EmailInvalid);
        }
        Ok(Self(normalised))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The name shown for a user: trimmed, 1 to 100 characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayName(String);

impl DisplayName {
    pub const MAX_CHARS: usize = 100;

    pub fn parse(raw: &str) -> Result<Self, ValidationError> {
        parse_name(raw, Field::DisplayName, Self::MAX_CHARS).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: UserId,
    /// The slug of the user's personal team, so no team can take it. Never changes.
    pub username: Handle,
    pub email: Email,
    pub display_name: DisplayName,
    pub created_at: Timestamp,
    pub version: Version,
}

coded_enum! {
    /// How an item opens from a list on a tablet or a wide screen: in the pane beside the list, or full screen.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum ItemOpening {
        #[default]
        Pane = "pane",
        FullScreen = "full_screen",
    }
}

impl ItemOpening {
    /// The words the audit log shows the way in.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pane => "Beside the list",
            Self::FullScreen => "Full screen",
        }
    }
}

/// The shortest text a user lookup matches on, so a lookup can't list every user one letter at a time.
pub const USER_QUERY_MIN_CHARS: usize = 3;

/// A user lookup: trimmed, ASCII letters lowercased, at least [`USER_QUERY_MIN_CHARS`] characters, or a whole
/// username shorter than that, which then matches only that username.
///
/// Only ASCII is lowercased because SQLite's `LOWER` changes nothing else: a fully lowercased `öla` could never match
/// a stored `Ölaf` there, while `Öla` does. The store lowercases the query again with the database's `LOWER`, as it
/// does the names, so Postgres, which lowercases all of Unicode, matches `Öla` too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserQuery(String);

impl UserQuery {
    pub const MAX_CHARS: usize = Email::MAX_CHARS;

    pub fn parse(raw: &str) -> Result<Self, ValidationError> {
        let text = parse_required(raw, Field::Query, Self::MAX_CHARS)?.to_ascii_lowercase();
        if text.chars().count() < USER_QUERY_MIN_CHARS && Handle::parse(&text, Field::Username).is_err() {
            return Err(ValidationError::TooShort {
                field: Field::Query,
                min: USER_QUERY_MIN_CHARS,
            });
        }
        Ok(Self(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether names may match the query. A query shorter than [`USER_QUERY_MIN_CHARS`] matches only a username
    /// exactly.
    pub fn matches_names(&self) -> bool {
        self.0.chars().count() >= USER_QUERY_MIN_CHARS
    }

    /// The query as a whole email address, when it is one. Emails match only typed in full, so a lookup can't
    /// collect addresses by guessing their start (`info@g`).
    pub fn as_email(&self) -> Option<Email> {
        Email::parse(&self.0).ok()
    }
}

pub const PASSWORD_MIN_CHARS: usize = 10;
/// Bounds the argon2 work an attacker can cause with one request.
pub const PASSWORD_MAX_CHARS: usize = 1024;

/// Checks a new password against the length rules. The password itself is never stored or logged.
pub fn validate_new_password(password: &str) -> Result<(), ValidationError> {
    let chars = password.chars().count();
    if chars < PASSWORD_MIN_CHARS {
        return Err(ValidationError::PasswordTooShort {
            min: PASSWORD_MIN_CHARS,
        });
    }
    if chars > PASSWORD_MAX_CHARS {
        return Err(ValidationError::PasswordTooLong {
            max: PASSWORD_MAX_CHARS,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    #[gtest]
    fn email_is_normalised() {
        let email = Email::parse("  Ada@Example.COM ").expect("valid");
        expect_that!(email.as_str(), eq("ada@example.com"));
    }

    #[gtest]
    fn email_without_at_is_rejected() {
        expect_that!(Email::parse("ada.example.com"), err(eq(&ValidationError::EmailInvalid)));
        expect_that!(Email::parse("a@b@c"), err(eq(&ValidationError::EmailInvalid)));
        expect_that!(Email::parse("@b"), err(eq(&ValidationError::EmailInvalid)));
    }

    #[gtest]
    fn email_with_a_control_character_is_rejected() {
        for raw in [
            "a\u{1b}b@x.io",
            "a\0b@x.io",
            "a\u{7}b@x.io",
            "ab@x.io\u{7f}",
            "a\u{85}b@x.io",
        ] {
            expect_that!(Email::parse(raw), err(eq(&ValidationError::EmailInvalid)), "{raw:?}");
        }
    }

    #[gtest]
    fn user_query_needs_three_characters_or_a_whole_username() {
        expect_that!(
            UserQuery::parse(" a- "),
            err(eq(&ValidationError::TooShort {
                field: Field::Query,
                min: USER_QUERY_MIN_CHARS
            }))
        );
        expect_that!(UserQuery::parse(" Ada ").map(|q| q.matches_names()), ok(eq(&true)));
        expect_that!(UserQuery::parse(" Ab ").map(|q| q.as_str().to_owned()), ok(eq("ab")));
        expect_that!(UserQuery::parse("ab").map(|q| q.matches_names()), ok(eq(&false)));
        expect_that!(UserQuery::parse("Öla").map(|q| q.as_str().to_owned()), ok(eq("Öla")));
    }

    #[gtest]
    fn only_a_whole_address_is_an_email() {
        let email = |raw: &str| {
            UserQuery::parse(raw)
                .ok()
                .and_then(|q| q.as_email().map(|e| e.as_str().to_owned()))
        };
        expect_that!(email("Ada@Example.test"), some(eq("ada@example.test")));
        expect_that!(email("@gmail"), none());
        expect_that!(email("ada@"), none());
        expect_that!(email("com"), none());
    }

    #[gtest]
    fn short_password_is_rejected() {
        expect_that!(
            validate_new_password("short"),
            err(eq(&ValidationError::PasswordTooShort {
                min: PASSWORD_MIN_CHARS
            }))
        );
        expect_that!(validate_new_password("long enough password"), ok(eq(&())));
    }
}
