//! Users and their local password credentials.
//!
//! A user's username is the slug of their personal team (`teams.personal_user_id`), so one unique index covers
//! both and no team can take a username. Every function that returns a user reads it from there.

use std::collections::HashMap;

use domain::handle::Handle;
use domain::user::{DisplayName, Email, ItemOpening, User, UserQuery};
use domain::{HeapId, Timestamp, UserId, Version};
use sea_orm::ExprTrait;
use sea_orm::sea_query::{BinOper, Expr, Func, LikeExpr};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
};

use crate::StoreError;
use crate::codes::{RowReader, id_to_db, version_to_db};
use crate::entities::{password_credentials, teams, users};

const TABLE: &str = "users";

/// Inserts `user`. Fails with [`StoreError::Duplicate`] when the email is taken. Their username is held by their
/// personal team, which the caller inserts next ([`crate::teams::insert_team`]).
pub async fn insert_user(db: &impl ConnectionTrait, user: &User) -> Result<(), StoreError> {
    let id = id_to_db(user.id.as_uuid());
    let row = users::ActiveModel {
        version: Set(version_to_db(user.version, TABLE, &id)?),
        id: Set(id),
        email: Set(user.email.as_str().to_owned()),
        display_name: Set(user.display_name.as_str().to_owned()),
        created_at: Set(user.created_at.as_millis()),
        unconfirmed_since: Set(None),
        operator_since: Set(None),
        deactivated_at: Set(None),
        last_sign_in_at: Set(None),
        default_heap_id: Set(None),
        item_opening: Set(ItemOpening::default().code().to_owned()),
    };
    users::Entity::insert(row).exec_without_returning(db).await?;
    Ok(())
}

pub async fn find_user(db: &impl ConnectionTrait, id: UserId) -> Result<Option<User>, StoreError> {
    let row = users::Entity::find_by_id(id_to_db(id.as_uuid())).one(db).await?;
    Ok(to_users(db, row.into_iter().collect()).await?.pop())
}

/// The user whose username is `username`, or `None` if there is none.
pub async fn find_user_by_username(db: &impl ConnectionTrait, username: &Handle) -> Result<Option<User>, StoreError> {
    let team = teams::Entity::find()
        .filter(teams::Column::Slug.eq(username.as_str()))
        .filter(teams::Column::PersonalUserId.is_not_null())
        .one(db)
        .await?;
    let Some(user_id) = team.and_then(|team| team.personal_user_id) else {
        return Ok(None);
    };
    let row = users::Entity::find_by_id(user_id).one(db).await?;
    Ok(to_users(db, row.into_iter().collect()).await?.pop())
}

pub async fn find_user_by_email(db: &impl ConnectionTrait, email: &Email) -> Result<Option<User>, StoreError> {
    let row = users::Entity::find()
        .filter(users::Column::Email.eq(email.as_str()))
        .one(db)
        .await?;
    Ok(to_users(db, row.into_iter().collect()).await?.pop())
}

/// The users among `ids`, in no particular order. Unknown IDs are left out.
pub async fn list_users(db: &impl ConnectionTrait, ids: &[UserId]) -> Result<Vec<User>, StoreError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = users::Entity::find()
        .filter(users::Column::Id.is_in(ids.iter().map(|id| id_to_db(id.as_uuid()))))
        .all(db)
        .await?;
    to_users(db, rows).await
}

/// Up to `limit` users with a word of their display name starting with `query`, ignoring case, by display name.
/// Only users whose address is confirmed are returned.
///
/// Both the name and the pattern go through the database's `LOWER`, so they are lowercased alike: ASCII only on
/// SQLite, all of Unicode on Postgres and MySQL.
pub async fn find_users_by_name(
    db: &impl ConnectionTrait,
    query: &UserQuery,
    limit: u64,
) -> Result<Vec<User>, StoreError> {
    let text = escape_like(query.as_str());
    let name = || Expr::expr(Func::lower(Expr::col(users::Column::DisplayName)));
    // `LOWER(pattern) ESCAPE '\'`, built by hand because `LikeExpr` takes only a literal pattern.
    let like = |pattern: String| {
        Expr::Binary(
            Box::new(Func::lower(Expr::val(pattern)).into()),
            BinOper::Escape,
            Box::new(Expr::Constant('\\'.into())),
        )
    };
    let rows = users::Entity::find()
        .filter(
            Condition::any()
                .add(name().binary(BinOper::Like, like(format!("{text}%"))))
                .add(name().binary(BinOper::Like, like(format!("% {text}%")))),
        )
        .filter(users::Column::UnconfirmedSince.is_null())
        .order_by_asc(users::Column::DisplayName)
        .order_by_asc(users::Column::Id)
        .limit(limit)
        .all(db)
        .await?;
    to_users(db, rows).await
}

/// Up to `limit` users whose email starts with `prefix`, by email. Emails are stored lowercased. Only users whose
/// address is confirmed are returned.
pub async fn find_users_by_email_prefix(
    db: &impl ConnectionTrait,
    prefix: &str,
    limit: u64,
) -> Result<Vec<User>, StoreError> {
    let pattern = format!("{}%", escape_like(prefix));
    let rows = users::Entity::find()
        .filter(Expr::col(users::Column::Email).like(LikeExpr::new(pattern).escape('\\')))
        .filter(users::Column::UnconfirmedSince.is_null())
        .order_by_asc(users::Column::Email)
        .limit(limit)
        .all(db)
        .await?;
    to_users(db, rows).await
}

/// Writes the display name if the stored row still has version `expected`, and returns the user with its new
/// version. Returns `None` when the stored version differs.
pub async fn update_user(
    db: &impl ConnectionTrait,
    user: &User,
    expected: Version,
) -> Result<Option<User>, StoreError> {
    let id = id_to_db(user.id.as_uuid());
    let saved = User {
        version: expected.next(),
        ..user.clone()
    };
    let row = users::ActiveModel {
        display_name: Set(saved.display_name.as_str().to_owned()),
        version: Set(version_to_db(saved.version, TABLE, &id)?),
        ..Default::default()
    };
    let result = users::Entity::update_many()
        .set(row)
        .filter(users::Column::Id.eq(id.as_str()))
        .filter(users::Column::Version.eq(version_to_db(expected, TABLE, &id)?))
        .exec(db)
        .await?;
    Ok((result.rows_affected == 1).then_some(saved))
}

/// Sets the user's email and bumps their version, so an edit made from the old value fails with a conflict. The new
/// address is one a mailed link proved, so the user's address counts as confirmed. Fails with
/// [`StoreError::Duplicate`] when another user has the email.
pub async fn set_email(db: &impl ConnectionTrait, user_id: UserId, email: &Email) -> Result<(), StoreError> {
    users::Entity::update_many()
        .col_expr(users::Column::Email, email.as_str().into())
        .col_expr(users::Column::UnconfirmedSince, Expr::value(Option::<i64>::None))
        .col_expr(users::Column::Version, Expr::col(users::Column::Version).add(1))
        .filter(users::Column::Id.eq(id_to_db(user_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// Sets the address of a user whose address isn't confirmed, and bumps their version. The address stays unconfirmed:
/// nothing has proven it. Returns whether it changed: `false` means the address is confirmed, and nothing was set.
/// Fails with [`StoreError::Duplicate`] when another user has the email.
pub async fn set_unconfirmed_email(
    db: &impl ConnectionTrait,
    user_id: UserId,
    email: &Email,
) -> Result<bool, StoreError> {
    let result = users::Entity::update_many()
        .col_expr(users::Column::Email, email.as_str().into())
        .col_expr(users::Column::Version, Expr::col(users::Column::Version).add(1))
        .filter(users::Column::Id.eq(id_to_db(user_id.as_uuid())))
        .filter(users::Column::UnconfirmedSince.is_not_null())
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}

/// Marks the user's address as not confirmed since `since`, for an account made while the server has mail set up.
pub async fn set_unconfirmed(db: &impl ConnectionTrait, user_id: UserId, since: Timestamp) -> Result<(), StoreError> {
    users::Entity::update_many()
        .col_expr(users::Column::UnconfirmedSince, since.as_millis().into())
        .filter(users::Column::Id.eq(id_to_db(user_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// Marks the user's address as confirmed. Returns whether it changed: `false` means it already was.
pub async fn confirm_email(db: &impl ConnectionTrait, user_id: UserId) -> Result<bool, StoreError> {
    let result = users::Entity::update_many()
        .col_expr(users::Column::UnconfirmedSince, Expr::value(Option::<i64>::None))
        .filter(users::Column::Id.eq(id_to_db(user_id.as_uuid())))
        .filter(users::Column::UnconfirmedSince.is_not_null())
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}

/// Whether the user's address is confirmed. A missing user is an error: the caller has just loaded it.
pub async fn is_email_confirmed(db: &impl ConnectionTrait, user_id: UserId) -> Result<bool, StoreError> {
    let row = users::Entity::find_by_id(id_to_db(user_id.as_uuid()))
        .one(db)
        .await?
        .ok_or_else(|| StoreError::corrupt("users", &user_id.to_string(), "user vanished"))?;
    Ok(row.unconfirmed_since.is_none())
}

/// An account as an operator lists it: the user and the columns only operators read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRecord {
    pub user: User,
    /// Whether the address isn't confirmed.
    pub unconfirmed: bool,
    /// Whether the server command made the user an operator.
    pub operator: bool,
    /// Whether an operator turned the account off.
    pub turned_off: bool,
    /// When a session was last opened for the user; `None` until one is.
    pub last_sign_in_at: Option<Timestamp>,
}

/// Every account, by display name ignoring case, then username. The whole table is read and sorted in memory, which
/// is fine for the tens to few hundreds of accounts a server has; a server with thousands needs a paged read.
pub async fn list_accounts(db: &impl ConnectionTrait) -> Result<Vec<AccountRecord>, StoreError> {
    let rows = users::Entity::find().all(db).await?;
    let columns: HashMap<String, (bool, bool, bool, Option<i64>)> = rows
        .iter()
        .map(|row| {
            (
                row.id.clone(),
                (
                    row.unconfirmed_since.is_some(),
                    row.operator_since.is_some(),
                    row.deactivated_at.is_some(),
                    row.last_sign_in_at,
                ),
            )
        })
        .collect();
    let mut accounts = Vec::with_capacity(rows.len());
    for user in to_users(db, rows).await? {
        let id = id_to_db(user.id.as_uuid());
        let (unconfirmed, operator, turned_off, last_sign_in_at) = columns
            .get(&id)
            .copied()
            .ok_or_else(|| StoreError::corrupt(TABLE, &id, "user vanished"))?;
        let read = RowReader { table: TABLE, id: &id };
        accounts.push(AccountRecord {
            last_sign_in_at: read.optional_timestamp(last_sign_in_at)?,
            user,
            unconfirmed,
            operator,
            turned_off,
        });
    }
    accounts.sort_by_cached_key(|account| {
        (
            account.user.display_name.as_str().to_lowercase(),
            account.user.username.as_str().to_owned(),
        )
    });
    Ok(accounts)
}

/// Whether the user is an operator. A missing user isn't.
pub async fn is_operator(db: &impl ConnectionTrait, user_id: UserId) -> Result<bool, StoreError> {
    let row = users::Entity::find_by_id(id_to_db(user_id.as_uuid())).one(db).await?;
    Ok(row.is_some_and(|row| row.operator_since.is_some()))
}

/// Whether an operator turned the user's account off. A missing user isn't.
pub async fn is_turned_off(db: &impl ConnectionTrait, user_id: UserId) -> Result<bool, StoreError> {
    let row = users::Entity::find_by_id(id_to_db(user_id.as_uuid())).one(db).await?;
    Ok(row.is_some_and(|row| row.deactivated_at.is_some()))
}

/// Makes the user an operator from `since`. Returns whether it changed: `false` means they already were.
pub async fn set_operator(db: &impl ConnectionTrait, user_id: UserId, since: Timestamp) -> Result<bool, StoreError> {
    let result = users::Entity::update_many()
        .col_expr(users::Column::OperatorSince, since.as_millis().into())
        .filter(users::Column::Id.eq(id_to_db(user_id.as_uuid())))
        .filter(users::Column::OperatorSince.is_null())
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}

/// Takes the operator role from the user. Returns whether it changed: `false` means they weren't one.
pub async fn clear_operator(db: &impl ConnectionTrait, user_id: UserId) -> Result<bool, StoreError> {
    let result = users::Entity::update_many()
        .col_expr(users::Column::OperatorSince, Expr::value(Option::<i64>::None))
        .filter(users::Column::Id.eq(id_to_db(user_id.as_uuid())))
        .filter(users::Column::OperatorSince.is_not_null())
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}

/// Turns the user's account off at `at`. Returns whether it changed: `false` means it already was off.
pub async fn set_turned_off(db: &impl ConnectionTrait, user_id: UserId, at: Timestamp) -> Result<bool, StoreError> {
    let result = users::Entity::update_many()
        .col_expr(users::Column::DeactivatedAt, at.as_millis().into())
        .filter(users::Column::Id.eq(id_to_db(user_id.as_uuid())))
        .filter(users::Column::DeactivatedAt.is_null())
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}

/// Turns the user's account back on. Returns whether it changed: `false` means it wasn't off.
pub async fn clear_turned_off(db: &impl ConnectionTrait, user_id: UserId) -> Result<bool, StoreError> {
    let result = users::Entity::update_many()
        .col_expr(users::Column::DeactivatedAt, Expr::value(Option::<i64>::None))
        .filter(users::Column::Id.eq(id_to_db(user_id.as_uuid())))
        .filter(users::Column::DeactivatedAt.is_not_null())
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}

/// The heap the user marked as their default, as stored: it may be archived, or of a team they have left. A missing
/// user has none.
pub async fn find_default_heap(db: &impl ConnectionTrait, user_id: UserId) -> Result<Option<HeapId>, StoreError> {
    let id = id_to_db(user_id.as_uuid());
    let row = users::Entity::find_by_id(id.clone()).one(db).await?;
    let read = RowReader { table: TABLE, id: &id };
    row.and_then(|row| row.default_heap_id)
        .map(|raw| read.uuid(&raw).map(HeapId::from_uuid))
        .transpose()
}

/// Sets the user's default heap, or clears it with `None`. Doesn't touch the user's `version`.
pub async fn set_default_heap(
    db: &impl ConnectionTrait,
    user_id: UserId,
    heap_id: Option<HeapId>,
) -> Result<(), StoreError> {
    users::Entity::update_many()
        .col_expr(
            users::Column::DefaultHeapId,
            Expr::value(heap_id.map(|id| id_to_db(id.as_uuid()))),
        )
        .filter(users::Column::Id.eq(id_to_db(user_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// How the user opens items from a list. A missing user has the default.
pub async fn find_item_opening(db: &impl ConnectionTrait, user_id: UserId) -> Result<ItemOpening, StoreError> {
    let id = id_to_db(user_id.as_uuid());
    let row = users::Entity::find_by_id(id.clone()).one(db).await?;
    let read = RowReader { table: TABLE, id: &id };
    row.map_or(Ok(ItemOpening::default()), |row| {
        ItemOpening::from_code(&row.item_opening)
            .ok_or_else(|| read.corrupt(format!("unknown item_opening {:?}", row.item_opening)))
    })
}

/// Sets how the user opens items from a list. Doesn't touch the user's `version`.
pub async fn set_item_opening(
    db: &impl ConnectionTrait,
    user_id: UserId,
    item_opening: ItemOpening,
) -> Result<(), StoreError> {
    users::Entity::update_many()
        .col_expr(users::Column::ItemOpening, Expr::value(item_opening.code()))
        .filter(users::Column::Id.eq(id_to_db(user_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// Records that a session was opened for the user at `now`.
pub async fn touch_last_sign_in(db: &impl ConnectionTrait, user_id: UserId, now: Timestamp) -> Result<(), StoreError> {
    users::Entity::update_many()
        .col_expr(users::Column::LastSignInAt, now.as_millis().into())
        .filter(users::Column::Id.eq(id_to_db(user_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// Makes `%`, `_` and the escape character itself match literally in a `LIKE` pattern.
fn escape_like(text: &str) -> String {
    text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// Stores the argon2 PHC string for `user_id`.
pub async fn insert_password(
    db: &impl ConnectionTrait,
    user_id: UserId,
    password_hash: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    let row = password_credentials::ActiveModel {
        user_id: Set(id_to_db(user_id.as_uuid())),
        password_hash: Set(password_hash.to_owned()),
        updated_at: Set(now.as_millis()),
    };
    password_credentials::Entity::insert(row)
        .exec_without_returning(db)
        .await?;
    Ok(())
}

/// The argon2 PHC string for `user_id`, or `None` for users without a local password.
pub async fn find_password_hash(db: &impl ConnectionTrait, user_id: UserId) -> Result<Option<String>, StoreError> {
    let row = password_credentials::Entity::find_by_id(id_to_db(user_id.as_uuid()))
        .one(db)
        .await?;
    Ok(row.map(|r| r.password_hash))
}

/// Replaces the argon2 PHC string of `user_id` with `password_hash`, only while the stored one is still
/// `expected_hash`, and returns whether it did. `false` means the user has none or it changed since it was read.
pub async fn update_password(
    db: &impl ConnectionTrait,
    user_id: UserId,
    expected_hash: &str,
    password_hash: &str,
    now: Timestamp,
) -> Result<bool, StoreError> {
    let result = password_credentials::Entity::update_many()
        .col_expr(password_credentials::Column::PasswordHash, password_hash.into())
        .col_expr(password_credentials::Column::UpdatedAt, now.as_millis().into())
        .filter(password_credentials::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .filter(password_credentials::Column::PasswordHash.eq(expected_hash))
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}

/// Sets the argon2 PHC string of `user_id` to `password_hash`, whatever it was, and inserts it for a user who has
/// none. For a password reset, which doesn't know the old one ([`update_password`] does).
pub async fn set_password(
    db: &impl ConnectionTrait,
    user_id: UserId,
    password_hash: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    let result = password_credentials::Entity::update_many()
        .col_expr(password_credentials::Column::PasswordHash, password_hash.into())
        .col_expr(password_credentials::Column::UpdatedAt, now.as_millis().into())
        .filter(password_credentials::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .exec(db)
        .await?;
    if result.rows_affected == 0 {
        insert_password(db, user_id, password_hash, now).await?;
    }
    Ok(())
}

/// The users of `rows`, in the same order, with their usernames from their personal teams.
async fn to_users(db: &impl ConnectionTrait, rows: Vec<users::Model>) -> Result<Vec<User>, StoreError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let usernames: HashMap<String, String> = teams::Entity::find()
        .filter(teams::Column::PersonalUserId.is_in(rows.iter().map(|row| row.id.as_str())))
        .all(db)
        .await?
        .into_iter()
        .filter_map(|team| Some((team.personal_user_id?, team.slug)))
        .collect();
    rows.into_iter()
        .map(|row| {
            let username = usernames.get(&row.id).cloned();
            to_user(row, username)
        })
        .collect()
}

fn to_user(row: users::Model, username: Option<String>) -> Result<User, StoreError> {
    let read = RowReader {
        table: TABLE,
        id: &row.id,
    };
    let username = username.ok_or_else(|| read.corrupt("user has no personal team".to_owned()))?;
    Ok(User {
        id: UserId::from_uuid(read.uuid(&row.id)?),
        username: read.handle(&username)?,
        email: Email::parse(&row.email).map_err(|e| read.corrupt(e.to_string()))?,
        display_name: DisplayName::parse(&row.display_name).map_err(|e| read.corrupt(e.to_string()))?,
        created_at: read.timestamp(row.created_at)?,
        version: read.version(row.version)?,
    })
}
