//! Pure domain logic for Upheap.
//!
//! Nothing in this crate does IO, reads the clock or uses randomness. Time is always passed in, so every
//! result is reproducible.

pub mod agent;
pub mod audit;
mod chart;
pub mod comment;
pub mod data;
pub mod document;
pub mod document_diff;
pub mod document_image;
pub mod due;
pub mod email_change;
pub mod handle;
pub mod heap;
pub mod html_tail;
pub mod ids;
pub mod invite_link;
pub mod item;
pub mod item_move;
pub mod jira;
pub mod list_view;
pub mod notification;
pub mod oauth;
pub mod oidc;
pub mod parameter;
pub mod password_reset;
pub mod permission;
pub mod personal_token;
pub mod question;
pub mod ranking;
pub mod run;
pub mod saved_view;
pub mod sign_in;
pub mod step;
pub mod tag;
pub mod team;
pub mod text;
pub mod text_diff;
pub mod time;
pub mod turn;
pub mod user;
pub mod validation;

pub use ids::{
    AgentId, CommentId, DocumentCommentId, DocumentId, DocumentVersionId, HeapId, InviteLinkId, ItemId, NotificationId,
    OptionId, ParameterId, PersonalTokenId, QuestionId, RunId, SavedViewId, StepId, TagId, TeamId, TokenFamilyId,
    TurnId, UserId,
};
pub use time::{Duration, Timestamp};
pub use validation::ValidationError;

/// Optimistic-concurrency version of a mutable row. Starts at 1 and goes up by one on every write.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(u32);

impl Version {
    pub const INITIAL: Self = Self(1);

    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u32 {
        self.0
    }

    /// The version a row has after one more write. Saturates instead of wrapping, which no real row reaches.
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}
