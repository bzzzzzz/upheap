//! A person's agent: the loops that run on one host, named by it.

use crate::oauth::DeviceName;
use crate::{AgentId, Timestamp, UserId};

/// The most live (not removed) agents a person may have.
pub const MAX_AGENTS: usize = 50;

/// One person's agent with a given name, made by the first claim that names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub id: AgentId,
    pub user_id: UserId,
    /// The host name the client sends, with the rules of a device name.
    pub name: DeviceName,
    pub created_at: Timestamp,
    /// When a claim last named it; `None` until one has.
    pub last_claim_at: Option<Timestamp>,
}
