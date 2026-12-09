//! A person's notifications: what the app tells them the next time they open it. Acknowledging is read state of the
//! person's own view, so it makes no audit entry; writing one is part of the change it tells about
//! (`Services::add_member`).

use std::collections::{HashMap, HashSet};

use domain::audit::AuditAction;
use domain::notification::NotificationKind;
use domain::team::Team;
use domain::user::User;
use domain::{NotificationId, TeamId, Timestamp, UserId};
use store::audit::{AuditQuery, AuditScope};
use store::notifications::Notification;
use store::{ConnectionTrait, StoreError, TransactionTrait};

use crate::{Principal, ServiceError, Services};

/// Most notifications a list holds. A person has few, so the latest ones are all they see.
const LATEST: u64 = 50;

/// The caller's notifications.
#[derive(Debug)]
pub struct NotificationsView {
    /// How many are unacknowledged, whether or not they all fit in `rows`.
    pub unacknowledged: u32,
    /// The latest [`LATEST`]: unacknowledged first, then acknowledged, newest first in each group.
    pub rows: Vec<NotificationView>,
}

#[derive(Debug)]
pub struct NotificationView {
    pub id: NotificationId,
    pub created_at: Timestamp,
    pub acknowledged_at: Option<Timestamp>,
    pub subject: NotificationSubject,
}

/// What a notification tells about.
#[derive(Debug)]
pub enum NotificationSubject {
    /// An admin added the person to a team.
    TeamAdded {
        /// The team as it is now.
        team: Team,
        /// The admin who added the person, as they are now.
        actor: User,
        membership: TeamMembership,
    },
}

/// Whether the person is still in the team a notification is about, and if not, how they went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeamMembership {
    Member,
    Left,
    Removed,
}

impl Services {
    /// The caller's unacknowledged count and latest notifications.
    pub async fn list_notifications(&self, principal: Principal) -> Result<NotificationsView, ServiceError> {
        notifications_view(&self.db, principal.user_id).await
    }

    /// Acknowledges one of the caller's notifications and returns the list. One already acknowledged keeps its time.
    /// Fails with [`ServiceError::NotFound`] when it doesn't exist or isn't the caller's.
    pub async fn acknowledge_notification(
        &self,
        principal: Principal,
        id: NotificationId,
    ) -> Result<NotificationsView, ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        if !store::notifications::acknowledge(&txn, principal.user_id, id, self.now()).await? {
            return Err(ServiceError::NotFound);
        }
        let view = notifications_view(&txn, principal.user_id).await?;
        txn.commit().await.map_err(StoreError::from)?;
        Ok(view)
    }

    /// Acknowledges all the caller's notifications and returns the list.
    pub async fn acknowledge_all_notifications(&self, principal: Principal) -> Result<NotificationsView, ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        store::notifications::acknowledge_all(&txn, principal.user_id, self.now()).await?;
        let view = notifications_view(&txn, principal.user_id).await?;
        txn.commit().await.map_err(StoreError::from)?;
        Ok(view)
    }
}

async fn notifications_view(db: &impl ConnectionTrait, user_id: UserId) -> Result<NotificationsView, ServiceError> {
    let unacknowledged = store::notifications::count_unacknowledged(db, user_id).await?;
    let rows = store::notifications::list_latest(db, user_id, LATEST).await?;

    let team_ids: Vec<TeamId> = rows.iter().filter_map(|row| row.team_id).collect();
    let actor_ids: Vec<UserId> = rows.iter().filter_map(|row| row.actor_id).collect();
    let teams: HashMap<TeamId, Team> = store::teams::list_teams(db, &team_ids)
        .await?
        .into_iter()
        .map(|team| (team.id, team))
        .collect();
    let actors: HashMap<UserId, User> = store::users::list_users(db, &actor_ids)
        .await?
        .into_iter()
        .map(|user| (user.id, user))
        .collect();
    let member_of: HashSet<TeamId> = store::teams::member_teams_among(db, user_id, &team_ids).await?;

    let mut views = Vec::with_capacity(rows.len());
    for row in rows {
        let subject = match row.kind {
            NotificationKind::TeamAdded => {
                let corrupt = |problem: &str| StoreError::corrupt("notifications", &row.id.to_string(), problem);
                let team_id = row.team_id.ok_or_else(|| corrupt("a team_added has no team"))?;
                let actor_id = row.actor_id.ok_or_else(|| corrupt("a team_added has no actor"))?;
                let team = teams.get(&team_id).ok_or_else(|| corrupt("the team is gone"))?.clone();
                let actor = actors
                    .get(&actor_id)
                    .ok_or_else(|| corrupt("the actor is gone"))?
                    .clone();
                let membership = if member_of.contains(&team_id) {
                    TeamMembership::Member
                } else {
                    left_how(db, team_id, user_id).await?
                };
                NotificationSubject::TeamAdded {
                    team,
                    actor,
                    membership,
                }
            }
        };
        views.push(view(row, subject));
    }
    Ok(NotificationsView {
        unacknowledged,
        rows: views,
    })
}

fn view(row: Notification, subject: NotificationSubject) -> NotificationView {
    NotificationView {
        id: row.id,
        created_at: row.created_at,
        acknowledged_at: row.acknowledged_at,
        subject,
    }
}

/// How `user_id` went from `team_id`, from the team's log: the newest of their leaving or removal. Every
/// membership deletion writes one in its transaction, so none is a corrupt store.
async fn left_how(db: &impl ConnectionTrait, team_id: TeamId, user_id: UserId) -> Result<TeamMembership, ServiceError> {
    let newest = store::audit::list_audit_entries(
        db,
        AuditQuery {
            scope: AuditScope::Team(team_id),
            entity_id: Some(*user_id.as_uuid()),
            actions: &[
                AuditAction::MemberLeft,
                AuditAction::MemberRemoved,
                AuditAction::GroupMemberRemoved,
            ],
            after: None,
            limit: 1,
        },
    )
    .await?;
    match newest.first().map(|entry| entry.action) {
        Some(AuditAction::MemberRemoved | AuditAction::GroupMemberRemoved) => Ok(TeamMembership::Removed),
        Some(_) => Ok(TeamMembership::Left),
        None => Err(StoreError::corrupt(
            "teams",
            &team_id.to_string(),
            "a former member has no leaving or removal entry",
        )
        .into()),
    }
}
