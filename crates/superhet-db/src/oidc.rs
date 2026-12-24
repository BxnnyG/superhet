//! OpenID Connect identities: which provider identity belongs to which account
//! (docs/adr/0019-oidc-login.md).
//!
//! The decisions (link, provision, deny) live in superhet-api; this module only stores and looks
//! things up. Accounts created through OIDC get [`LOCKED_PASSWORD_HASH`], which no password
//! verifies against, so they can sign in through the provider only (an admin can still set a
//! local password for them).

use sqlx::Row;

use crate::users::Role;
use crate::{Error, PgPool};

/// Stored instead of a PHC string for accounts without a local password. It is not a valid PHC
/// string, so Argon2 verification always fails.
pub const LOCKED_PASSWORD_HASH: &str = "!";

/// The account an identity or email address resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedUser {
    /// Primary key.
    pub id: i64,
    /// Login name.
    pub username: String,
    /// Current role.
    pub role: Role,
    /// Disabled accounts cannot log in.
    pub disabled: bool,
}

fn linked_user(row: &sqlx::postgres::PgRow) -> LinkedUser {
    LinkedUser {
        id: row.get("id"),
        username: row.get("username"),
        role: Role::parse(row.get::<&str, _>("role")).unwrap_or(Role::Listener),
        disabled: row.get("disabled"),
    }
}

const USER_COLUMNS: &str = "u.id, u.username, u.role, u.disabled_at IS NOT NULL AS disabled";

/// The account linked to `(issuer, subject)`.
///
/// # Errors
/// Fails if the query fails.
pub async fn find_by_identity(
    pool: &PgPool,
    issuer: &str,
    subject: &str,
) -> Result<Option<LinkedUser>, Error> {
    let sql = format!(
        "SELECT {USER_COLUMNS} FROM superhet.oidc_identities i \
         JOIN superhet.users u ON u.id = i.user_id WHERE i.issuer = $1 AND i.subject = $2"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(issuer)
        .bind(subject)
        .fetch_optional(pool)
        .await?;
    Ok(row.as_ref().map(linked_user))
}

/// The account with this email address (case-insensitive).
///
/// # Errors
/// Fails if the query fails.
pub async fn find_by_email(pool: &PgPool, email: &str) -> Result<Option<LinkedUser>, Error> {
    let sql =
        format!("SELECT {USER_COLUMNS} FROM superhet.users u WHERE lower(u.email) = lower($1)");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(email)
        .fetch_optional(pool)
        .await?;
    Ok(row.as_ref().map(linked_user))
}

/// Whether the account already has an identity at `issuer`.
///
/// # Errors
/// Fails if the query fails.
pub async fn has_identity_at(pool: &PgPool, user_id: i64, issuer: &str) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM superhet.oidc_identities WHERE user_id = $1 AND issuer = $2)",
    )
    .bind(user_id)
    .bind(issuer)
    .fetch_one(pool)
    .await?)
}

/// Outcome of storing an identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linked {
    /// Stored.
    Done,
    /// The identity or the account's identity at that issuer exists already.
    Conflict,
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .is_some_and(|e| e.is_unique_violation())
}

/// Attach an identity to an existing account.
///
/// # Errors
/// Fails if the query fails for any reason other than a uniqueness conflict.
pub async fn link(
    pool: &PgPool,
    user_id: i64,
    issuer: &str,
    subject: &str,
    email: Option<&str>,
) -> Result<Linked, Error> {
    let result = sqlx::query(
        "INSERT INTO superhet.oidc_identities (user_id, issuer, subject, email) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(user_id)
    .bind(issuer)
    .bind(subject)
    .bind(email)
    .execute(pool)
    .await;
    match result {
        Ok(_) => Ok(Linked::Done),
        Err(err) if is_unique_violation(&err) => Ok(Linked::Conflict),
        Err(err) => Err(err.into()),
    }
}

/// Attach an identity for the session that asked for it. The account and the session stay locked
/// until the link is stored, so a sign-out, a disable or a password reset either happens first
/// (`None`: nothing is linked) or waits for the link.
///
/// # Errors
/// Fails if a query fails for any reason other than a uniqueness conflict.
pub async fn link_from_session(
    pool: &PgPool,
    user_id: i64,
    session: &[u8],
    issuer: &str,
    subject: &str,
    email: Option<&str>,
) -> Result<Option<Linked>, Error> {
    let mut tx = pool.begin().await?;
    // The account first, its session second: the order disabling and resetting lock them in.
    let account: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM superhet.users WHERE id = $1 AND disabled_at IS NULL \
         AND NOT must_change_password FOR SHARE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if account.is_none() {
        return Ok(None);
    }
    let alive: Option<i64> = sqlx::query_scalar(
        "SELECT user_id FROM superhet.sessions WHERE id = $1 AND user_id = $2 FOR SHARE",
    )
    .bind(session)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if alive.is_none() {
        return Ok(None);
    }
    let result = sqlx::query(
        "INSERT INTO superhet.oidc_identities (user_id, issuer, subject, email) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(user_id)
    .bind(issuer)
    .bind(subject)
    .bind(email)
    .execute(&mut *tx)
    .await;
    match result {
        Ok(_) => {
            tx.commit().await?;
            Ok(Some(Linked::Done))
        }
        Err(err) if is_unique_violation(&err) => Ok(Some(Linked::Conflict)),
        Err(err) => Err(err.into()),
    }
}

/// A freshly provisioned account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provisioned {
    /// New user id.
    pub id: i64,
    /// The login name that was free.
    pub username: String,
}

/// How many `-2`, `-3`, ... suffixes are tried before falling back to a random one.
const SUFFIX_TRIES: u32 = 20;

/// Create an account for a new identity: the first free name out of `base`, `base-2`, ...; no
/// local password; `email` is stored only while no other account has it. Returns `None` if the
/// identity was created concurrently (the caller looks it up again).
///
/// # Errors
/// Fails if a query fails.
pub async fn provision(
    pool: &PgPool,
    base: &str,
    role: Role,
    issuer: &str,
    subject: &str,
    email: Option<&str>,
) -> Result<Option<Provisioned>, Error> {
    let mut tx = pool.begin().await?;
    let mut username = base.to_owned();
    let mut id = None;
    for attempt in 1..=SUFFIX_TRIES + 1 {
        let row = sqlx::query(
            "INSERT INTO superhet.users (username, password_hash, role, email) \
             VALUES ($1, $2, $3, (SELECT $4::text WHERE NOT EXISTS \
                 (SELECT 1 FROM superhet.users WHERE lower(email) = lower($4::text)))) \
             ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(&username)
        .bind(LOCKED_PASSWORD_HASH)
        .bind(role.as_str())
        .bind(email)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(row) = row {
            id = Some(row.get::<i64, _>("id"));
            break;
        }
        username = if attempt <= SUFFIX_TRIES {
            suffixed(base, attempt + 1)
        } else {
            suffixed(base, 1000 + attempt)
        };
    }
    let Some(id) = id else {
        return Err(sqlx::Error::Protocol("no free username".to_owned()).into());
    };
    let linked = sqlx::query(
        "INSERT INTO superhet.oidc_identities (user_id, issuer, subject, email) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(issuer)
    .bind(subject)
    .bind(email)
    .execute(&mut *tx)
    .await;
    match linked {
        Ok(_) => {}
        Err(err) if is_unique_violation(&err) => return Ok(None),
        Err(err) => return Err(err.into()),
    }
    tx.commit().await?;
    Ok(Some(Provisioned { id, username }))
}

/// `base-n`, with `base` shortened so that the result stays within 64 characters.
fn suffixed(base: &str, n: u32) -> String {
    let suffix = format!("-{n}");
    let keep = 64 - suffix.len();
    let head: String = base.chars().take(keep).collect();
    format!("{head}{suffix}")
}

/// Record a login through the identity and refresh the stored email (kept if none was sent).
///
/// # Errors
/// Fails if the query fails.
pub async fn touch_login(
    pool: &PgPool,
    issuer: &str,
    subject: &str,
    email: Option<&str>,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE superhet.oidc_identities SET last_login_at = now(), email = COALESCE($3, email) \
         WHERE issuer = $1 AND subject = $2",
    )
    .bind(issuer)
    .bind(subject)
    .bind(email)
    .execute(pool)
    .await?;
    Ok(())
}

/// One linked identity, as shown to its owner and to admins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityInfo {
    /// Primary key of the link.
    pub id: i64,
    /// Owning account.
    pub user_id: i64,
    /// Issuer.
    pub issuer: String,
    /// The provider's `sub`.
    pub subject: String,
    /// Address the provider sent last, if it was verified.
    pub email: Option<String>,
    /// Unix milliseconds.
    pub linked_at_ms: i64,
    /// Unix milliseconds of the last sign-in through this identity.
    pub last_login_ms: Option<i64>,
}

/// The linked identities of one account, or of all accounts.
///
/// # Errors
/// Fails if the query fails.
pub async fn list_identities(
    pool: &PgPool,
    user_id: Option<i64>,
) -> Result<Vec<IdentityInfo>, Error> {
    let rows = sqlx::query(
        "SELECT id, user_id, issuer, subject, email, \
         (extract(epoch FROM created_at) * 1000)::bigint AS linked_at_ms, \
         (extract(epoch FROM last_login_at) * 1000)::bigint AS last_login_ms \
         FROM superhet.oidc_identities WHERE $1::bigint IS NULL OR user_id = $1 ORDER BY id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| IdentityInfo {
            id: r.get("id"),
            user_id: r.get("user_id"),
            issuer: r.get("issuer"),
            subject: r.get("subject"),
            email: r.get("email"),
            linked_at_ms: r.get("linked_at_ms"),
            last_login_ms: r.get("last_login_ms"),
        })
        .collect())
}

/// Result of an admin removing a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unlinked {
    /// Removed; `ended` are the ids of the SSO sessions that ended with it.
    Done {
        /// Issuer of the removed identity.
        issuer: String,
        /// Subject of the removed identity.
        subject: String,
        /// Session ids.
        ended: Vec<Vec<u8>>,
    },
    /// The account has no such link.
    NotFound,
    /// Refused: no enabled admin could sign in afterwards.
    LastAdmin,
}

/// Delete the sessions of `user_id` that came from `issuer`.
async fn end_identity_sessions(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: i64,
    issuer: &str,
) -> Result<Vec<Vec<u8>>, Error> {
    Ok(sqlx::query_scalar(
        "DELETE FROM superhet.sessions WHERE user_id = $1 AND oidc_issuer = $2 RETURNING id",
    )
    .bind(user_id)
    .bind(issuer)
    .fetch_all(&mut **tx)
    .await?)
}

/// Remove one link of an account and end its SSO sessions, unless that would leave no enabled
/// admin able to sign in. `sso_issuer` is the issuer people can currently sign in through (`None`
/// while single sign-on is off). An admin can sign in with an identity at that issuer or with a
/// password: the password form comes back once no admin has an identity any more.
///
/// # Errors
/// Fails if a query fails.
pub async fn unlink(
    pool: &PgPool,
    user_id: i64,
    identity_id: i64,
    sso_issuer: Option<&str>,
) -> Result<Unlinked, Error> {
    let mut tx = pool.begin().await?;
    // The same lock as the last-admin checks in `users`, so concurrent changes are serialised.
    let admins: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM superhet.users WHERE role = 'admin' AND disabled_at IS NULL \
         ORDER BY id FOR UPDATE",
    )
    .fetch_all(&mut *tx)
    .await?;
    let removed = sqlx::query(
        "DELETE FROM superhet.oidc_identities WHERE id = $1 AND user_id = $2 \
         RETURNING issuer, subject",
    )
    .bind(identity_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(removed) = removed else {
        return Ok(Unlinked::NotFound);
    };
    if admins.contains(&user_id) {
        let can_sign_in: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM superhet.users u WHERE u.id = ANY($1) \
             AND (u.password_hash <> $2 OR EXISTS (SELECT 1 FROM superhet.oidc_identities i \
                  WHERE i.user_id = u.id AND rtrim(i.issuer, '/') = rtrim($3, '/'))))",
        )
        .bind(&admins)
        .bind(LOCKED_PASSWORD_HASH)
        .bind(sso_issuer)
        .fetch_one(&mut *tx)
        .await?;
        if !can_sign_in {
            // Dropping the transaction rolls the delete back.
            return Ok(Unlinked::LastAdmin);
        }
    }
    let issuer: String = removed.get("issuer");
    let ended = end_identity_sessions(&mut tx, user_id, &issuer).await?;
    tx.commit().await?;
    Ok(Unlinked::Done {
        subject: removed.get("subject"),
        issuer,
        ended,
    })
}

/// Remove every link of an account (self-service; the caller has checked that the password
/// keeps working). All its SSO sessions end, also the one asking if it is one. Returns the
/// removed `(issuer, subject)` pairs and the ids of the ended sessions.
///
/// # Errors
/// Fails if a query fails.
pub async fn unlink_own(
    pool: &PgPool,
    user_id: i64,
) -> Result<(Vec<(String, String)>, Vec<Vec<u8>>), Error> {
    let mut tx = pool.begin().await?;
    let rows = sqlx::query(
        "DELETE FROM superhet.oidc_identities WHERE user_id = $1 RETURNING issuer, subject",
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;
    let mut removed = Vec::new();
    let mut ended = Vec::new();
    for row in rows {
        let issuer: String = row.get("issuer");
        ended.extend(end_identity_sessions(&mut tx, user_id, &issuer).await?);
        removed.push((issuer, row.get("subject")));
    }
    tx.commit().await?;
    Ok((removed, ended))
}

/// Whether an enabled admin account is linked to an identity at `issuer`, the one people can
/// sign in through now (the precondition for switching local logins off).
///
/// # Errors
/// Fails if the query fails.
pub async fn has_active_oidc_admin(pool: &PgPool, issuer: &str) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM superhet.users u WHERE u.role = 'admin' \
         AND u.disabled_at IS NULL \
         AND EXISTS (SELECT 1 FROM superhet.oidc_identities i WHERE i.user_id = u.id \
                     AND rtrim(i.issuer, '/') = rtrim($1, '/')))",
    )
    .bind(issuer)
    .fetch_one(pool)
    .await?)
}

/// What a session remembers about the OIDC login it came from (docs/adr/0024-oidc-logout.md).
#[derive(Debug, Clone, Copy)]
pub struct SessionOidc<'a> {
    /// Issuer that authenticated the user.
    pub issuer: &'a str,
    /// The identity that signed in; the session is only stored while it is linked.
    pub subject: &'a str,
    /// The provider's session id (`sid` claim), if the ID token had one.
    pub sid: Option<&'a str>,
    /// The ID token, kept as `id_token_hint` for the provider logout.
    pub id_token: Option<&'a str>,
}

/// Store a new session that came from an OIDC login, if the identity is still linked to the
/// account (`false` otherwise). `client` is user agent, client address and TCP peer address.
///
/// The link stays locked until the session is stored, so an unlink running at the same time
/// either prevents the session or ends it.
///
/// # Errors
/// Fails if the insert fails.
pub async fn create_session(
    pool: &PgPool,
    id: &[u8],
    user_id: i64,
    client: (Option<&str>, Option<&str>, Option<&str>),
    oidc: &SessionOidc<'_>,
) -> Result<bool, Error> {
    let (user_agent, ip, peer) = client;
    let mut tx = pool.begin().await?;
    // The account first, the link second: the order unlinking locks them in.
    sqlx::query("SELECT 1 FROM superhet.users WHERE id = $1 FOR KEY SHARE")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let stored = sqlx::query(
        "INSERT INTO superhet.sessions \
         (id, user_id, user_agent, ip, peer_ip, oidc_issuer, oidc_sid, oidc_id_token) \
         SELECT $1, i.user_id, $3, $4, $5, i.issuer, $7, $8 FROM superhet.oidc_identities i \
         WHERE i.user_id = $2 AND i.issuer = $6 AND i.subject = $9 FOR SHARE",
    )
    .bind(id)
    .bind(user_id)
    .bind(user_agent)
    .bind(ip)
    .bind(peer)
    .bind(oidc.issuer)
    .bind(oidc.sid)
    .bind(oidc.id_token)
    .bind(oidc.subject)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(stored > 0)
}

/// The OIDC part of a session that was just ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedSession {
    /// Issuer of the login, `None` for a password session.
    pub issuer: Option<String>,
    /// The stored ID token (the `id_token_hint`).
    pub id_token: Option<String>,
}

/// Delete one session (logout) and report what it knew about its OIDC login.
///
/// # Errors
/// Fails if the query fails.
pub async fn end_session(pool: &PgPool, id: &[u8]) -> Result<Option<EndedSession>, Error> {
    let row = sqlx::query(
        "DELETE FROM superhet.sessions WHERE id = $1 RETURNING oidc_issuer, oidc_id_token",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| EndedSession {
        issuer: r.get("oidc_issuer"),
        id_token: r.get("oidc_id_token"),
    }))
}

/// End the OIDC sessions a back-channel logout names: those of `issuer` with provider session
/// `sid` and/or belonging to the account linked to `subject`. With both, a session must match
/// both. Without either nothing is deleted. Returns the ids of the sessions that ended (so open
/// connections of them can be closed).
///
/// # Errors
/// Fails if the query fails.
pub async fn end_sessions_for_logout(
    pool: &PgPool,
    issuer: &str,
    sid: Option<&str>,
    subject: Option<&str>,
) -> Result<Vec<Vec<u8>>, Error> {
    if sid.is_none() && subject.is_none() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(
        "DELETE FROM superhet.sessions s WHERE s.oidc_issuer = $1 \
           AND ($2::text IS NULL OR s.oidc_sid = $2) \
           AND ($3::text IS NULL OR s.user_id IN \
                (SELECT i.user_id FROM superhet.oidc_identities i \
                 WHERE i.issuer = $1 AND i.subject = $3)) \
         RETURNING s.id",
    )
    .bind(issuer)
    .bind(sid)
    .bind(subject)
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(|r| r.get("id")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffixed_names_stay_within_the_limit() {
        assert_eq!(suffixed("anna", 2), "anna-2");
        let long = "a".repeat(64);
        let s = suffixed(&long, 12);
        assert_eq!(s.len(), 64);
        assert!(s.ends_with("-12"));
    }
}
