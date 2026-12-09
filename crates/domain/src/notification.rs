//! Notifications: what the app tells a person the next time they open it. Each is kept until the person marks it
//! seen, and stays listed after.

use crate::ids::coded_enum;

coded_enum! {
    /// What a notification tells. More kinds can join, each with the subject columns it needs.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum NotificationKind {
        /// An admin added the person to a team.
        TeamAdded = "team_added",
    }
}
