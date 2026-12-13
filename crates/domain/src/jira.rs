//! The Jira account the server was set up with.

use crate::ids::coded_enum;

coded_enum! {
    /// How the last check of the Jira account went.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum JiraCheckStatus {
        /// Jira accepted the token.
        Ok = "ok",
        /// Jira refused the token.
        Refused = "refused",
        /// The check couldn't finish: Jira was unreachable or answered something unusable.
        Failed = "failed",
    }
}
