use std::time::Duration;

use sqlx::postgres::{PgPool, PgPoolOptions, PgRow};
use sqlx::{Row, query, query_scalar};

use crate::Error;
use crate::secret::random;

pub(crate) const MOST_PEOPLE: i64 = 1_000;
const JOINING: i64 = 0x006F_7065_6E62_656C;
const FIRST_ACCOUNT: u32 = 1_000;
const ACCOUNT_PAIRS: u32 = 499_500;
const ACCOUNT_TRIES: u32 = 20;
const PATIENCE: Duration = Duration::from_secs(5);
const CONNECTIONS: u32 = 5;

pub(crate) struct Member {
    pub(crate) account: u32,
    pub(crate) has_bot: bool,
    pub(crate) key_hash: Option<[u8; 32]>,
}

pub(crate) struct Person {
    pub(crate) github_id: i64,
    pub(crate) username: String,
    pub(crate) member: Member,
    pub(crate) seconds_left: u64,
}

pub(crate) async fn open(url: &str) -> Result<PgPool, Error> {
    let pool = PgPoolOptions::new()
        .max_connections(CONNECTIONS)
        .acquire_timeout(PATIENCE)
        .connect(url)
        .await
        .map_err(Error::Database)?;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .map_err(Error::Migration)?;
    Ok(pool)
}

fn member_from(row: &PgRow) -> Result<Member, sqlx::Error> {
    let account: i32 = row.try_get("account")?;
    let key_hash: Option<Vec<u8>> = row.try_get("key_hash")?;
    Ok(Member {
        account: account.unsigned_abs(),
        has_bot: row.try_get("has_bot")?,
        key_hash: key_hash.and_then(|hash| hash.try_into().ok()),
    })
}

pub(crate) async fn members(pool: &PgPool) -> Result<Vec<Member>, sqlx::Error> {
    query("SELECT account, has_bot, key_hash FROM people ORDER BY account")
        .fetch_all(pool)
        .await?
        .iter()
        .map(member_from)
        .collect()
}

pub(crate) async fn member(pool: &PgPool, account: u32) -> Result<Option<Member>, sqlx::Error> {
    query("SELECT account, has_bot, key_hash FROM people WHERE account = $1")
        .bind(i32::try_from(account).unwrap_or(0))
        .fetch_optional(pool)
        .await?
        .as_ref()
        .map(member_from)
        .transpose()
}

fn random_account() -> u32 {
    let pair = u32::from_be_bytes(random()) % ACCOUNT_PAIRS;
    pair.saturating_mul(2).saturating_add(FIRST_ACCOUNT)
}

pub(crate) enum Joining {
    Account(u32),
    Full,
}

pub(crate) async fn join(
    pool: &PgPool,
    github_id: i64,
    username: &str,
) -> Result<Joining, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    query("SELECT pg_advisory_xact_lock($1)")
        .bind(JOINING)
        .execute(&mut *transaction)
        .await?;
    let known: Option<i32> =
        query_scalar("UPDATE people SET username = $2 WHERE github_id = $1 RETURNING account")
            .bind(github_id)
            .bind(username)
            .fetch_optional(&mut *transaction)
            .await?;
    let account = if let Some(account) = known {
        account.unsigned_abs()
    } else {
        let people: i64 = query_scalar("SELECT count(*) FROM people")
            .fetch_one(&mut *transaction)
            .await?;
        if people >= MOST_PEOPLE {
            return Ok(Joining::Full);
        }
        let mut tries = 0_u32;
        loop {
            let account = random_account();
            let added = query(
                "INSERT INTO people (github_id, username, account) VALUES ($1, $2, $3) \
                 ON CONFLICT (account) DO NOTHING",
            )
            .bind(github_id)
            .bind(username)
            .bind(i32::try_from(account).unwrap_or(0))
            .execute(&mut *transaction)
            .await?;
            if added.rows_affected() == 1 {
                break account;
            }
            tries = tries.saturating_add(1);
            if tries == ACCOUNT_TRIES {
                return Ok(Joining::Full);
            }
        }
    };
    transaction.commit().await?;
    Ok(Joining::Account(account))
}

pub(crate) async fn log_in(
    pool: &PgPool,
    token_hash: [u8; 32],
    github_id: i64,
    lasts: Duration,
) -> Result<(), sqlx::Error> {
    query("DELETE FROM logins WHERE expires_at <= now()")
        .execute(pool)
        .await?;
    query(
        "INSERT INTO logins (token_hash, github_id, expires_at) \
         VALUES ($1, $2, now() + make_interval(secs => $3::bigint))",
    )
    .bind(token_hash.as_slice())
    .bind(github_id)
    .bind(i64::try_from(lasts.as_secs()).unwrap_or(i64::MAX))
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn person(
    pool: &PgPool,
    token_hash: [u8; 32],
) -> Result<Option<Person>, sqlx::Error> {
    let row = query(
        "SELECT p.github_id, p.username, p.account, p.has_bot, p.key_hash, \
         ceil(extract(epoch FROM l.expires_at - now()))::bigint AS seconds_left \
         FROM logins l JOIN people p USING (github_id) \
         WHERE l.token_hash = $1 AND l.expires_at > now()",
    )
    .bind(token_hash.as_slice())
    .fetch_optional(pool)
    .await?;
    row.map(|row| {
        let seconds_left: i64 = row.try_get("seconds_left")?;
        Ok(Person {
            github_id: row.try_get("github_id")?,
            username: row.try_get("username")?,
            member: member_from(&row)?,
            seconds_left: seconds_left.unsigned_abs(),
        })
    })
    .transpose()
}

pub(crate) async fn log_out(pool: &PgPool, token_hash: [u8; 32]) -> Result<(), sqlx::Error> {
    query("DELETE FROM logins WHERE token_hash = $1")
        .bind(token_hash.as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

pub(crate) async fn set_key(
    pool: &PgPool,
    github_id: i64,
    key_hash: Option<[u8; 32]>,
) -> Result<(), sqlx::Error> {
    query(
        "UPDATE people SET key_hash = $2, has_bot = has_bot OR $2 IS NOT NULL \
         WHERE github_id = $1",
    )
    .bind(github_id)
    .bind(key_hash.as_ref().map(<[u8; 32]>::as_slice))
    .execute(pool)
    .await?;
    Ok(())
}
