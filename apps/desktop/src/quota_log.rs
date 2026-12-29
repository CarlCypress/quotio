//! Local Antigravity observations. Call these synchronous functions on a blocking
//! worker. A single successful refresh is one transaction, including retention.
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use ring::digest::{self, Digest, SHA256};
use rusqlite::{Connection, TransactionBehavior, params};

use crate::agy::Bucket;

const RETENTION: i64 = 400 * 86_400;

#[derive(Clone, Debug)]
pub struct Sample {
    pub at: i64,
    pub id: String,
    pub remaining: f64,
    pub reset: Option<i64>,
}

// Never group unidentified profiles together or store the original account name.
fn account_key(email: &str) -> Result<Digest> {
    let email = email.trim().to_lowercase();
    ensure!(
        email.len() <= 254
            && !email
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
            && email.split_once('@').is_some_and(|(local, domain)| {
                !local.is_empty()
                    && !domain.contains('@')
                    && domain
                        .split_once('.')
                        .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
            }),
        "missing Antigravity account identity"
    );
    Ok(digest::digest(&SHA256, email.as_bytes()))
}

fn open(create: bool) -> Result<Option<Connection>> {
    let dirs = directories::ProjectDirs::from("app", "Quotio", "Quotio")
        .context("no local application directory")?;
    let dir = dirs.data_local_dir();
    let path = dir.join("antigravity-history.sqlite3");
    if create {
        std::fs::create_dir_all(dir)?;
    } else if !path.try_exists()? {
        return Ok(None);
    }
    let db = Connection::open(path)?;
    init(&db)?;
    Ok(Some(db))
}

fn init(db: &Connection) -> Result<()> {
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "PRAGMA secure_delete = ON;
         CREATE TABLE IF NOT EXISTS quota (
             account BLOB NOT NULL,
             at INTEGER NOT NULL,
             id TEXT NOT NULL,
             remaining REAL NOT NULL CHECK (remaining BETWEEN 0 AND 1),
             reset INTEGER,
             PRIMARY KEY (account, at, id)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS quota_age ON quota(at);",
    )?;
    Ok(())
}

pub fn record(email: &str, at: i64, buckets: &[Bucket]) -> Result<()> {
    let key = account_key(email)?;
    let mut db = open(true)?.context("could not open Antigravity history")?;
    insert(&mut db, &key, at, buckets)
}

fn insert(db: &mut Connection, key: &Digest, at: i64, buckets: &[Bucket]) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    {
        let mut stmt = tx.prepare(
            "INSERT INTO quota (account, at, id, remaining, reset)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (account, at, id) DO UPDATE SET
                remaining = excluded.remaining, reset = excluded.reset",
        )?;
        for bucket in buckets {
            // Count-based limits and missing values have no comparable percentage.
            let Some(value) = bucket.remaining.filter(|v| (0.0..=1.0).contains(v)) else {
                continue;
            };
            let id = bucket.id.trim();
            if id.is_empty() || id.contains('@') || id.chars().any(char::is_control) {
                continue;
            }
            let reset = bucket.reset.map(|t| t.unix_timestamp());
            stmt.execute(params![key.as_ref(), at, id, value, reset])?;
        }
    }
    tx.execute(
        "DELETE FROM quota WHERE at < ?1",
        [at.saturating_sub(RETENTION)],
    )?;
    tx.commit()?;
    Ok(())
}

/// All observations for the active account since this Unix second, inclusive.
pub fn read(email: &str, since: i64) -> Result<Vec<Sample>> {
    read_from(email, Some(since))
}

/// Fetch just the last observation, even when manual refresh has no age limit.
pub fn latest(email: &str) -> Result<Vec<Sample>> {
    read_from(email, None)
}

fn read_from(email: &str, since: Option<i64>) -> Result<Vec<Sample>> {
    let key = account_key(email)?;
    match open(false)? {
        Some(db) => samples(&db, &key, since),
        None => Ok(Vec::new()),
    }
}

fn samples(db: &Connection, key: &Digest, since: Option<i64>) -> Result<Vec<Sample>> {
    let mut stmt = db.prepare(
        "SELECT at, id, remaining, reset FROM quota
         WHERE account = ?1 AND at >= COALESCE(?2,
            (SELECT MAX(at) FROM quota WHERE account = ?1))
         ORDER BY at, id",
    )?;
    let rows = stmt.query_map(params![key.as_ref(), since], |row| {
        Ok(Sample {
            at: row.get(0)?,
            id: row.get(1)?,
            remaining: row.get(2)?,
            reset: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn clear(email: &str) -> Result<()> {
    delete(Some(account_key(email)?))
}

pub fn clear_all() -> Result<()> {
    delete(None)
}

fn delete(key: Option<Digest>) -> Result<()> {
    if let Some(db) = open(false)? {
        remove(&db, key.as_ref())?;
    }
    Ok(())
}

fn remove(db: &Connection, key: Option<&Digest>) -> Result<()> {
    if let Some(key) = key {
        db.execute("DELETE FROM quota WHERE account = ?1", [key.as_ref()])?;
    } else {
        db.execute("DELETE FROM quota", [])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(id: &str, remaining: Option<f64>) -> Bucket {
        Bucket {
            id: id.to_owned(),
            group: "Gemini".into(),
            window: "weekly".into(),
            remaining,
            amount: None,
            reset: None,
        }
    }

    #[test]
    fn identities_and_account_specific_clear() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        init(&db)?;
        init(&db)?;
        for missing in ["", "  ", "Google account", "@example.org", "a@b@c.org"] {
            assert!(account_key(missing).is_err());
        }
        let a = account_key("  Alice@Example.org ")?;
        let b = account_key("bob@example.org")?;
        insert(&mut db, &a, 10, &[bucket("gemini-weekly", Some(0.6))])?;
        insert(&mut db, &b, 10, &[bucket("gemini-weekly", Some(0.2))])?;
        let same = account_key("alice@example.org")?;
        let rows = samples(&db, &same, Some(10))?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].remaining, 0.6);
        remove(&db, Some(&a))?;
        assert!(samples(&db, &same, Some(0))?.is_empty());
        assert_eq!(samples(&db, &b, Some(0))?[0].remaining, 0.2);
        remove(&db, None)?;
        assert!(samples(&db, &b, Some(0))?.is_empty());
        Ok(())
    }

    #[test]
    fn latest_only_returns_one_observation_for_the_current_account() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        init(&db)?;
        let a = account_key("alice@example.org")?;
        let b = account_key("bob@example.org")?;
        insert(&mut db, &a, 10, &[bucket("old", Some(0.6))])?;
        insert(
            &mut db,
            &a,
            20,
            &[
                bucket("gemini-5h", Some(0.0)),
                bucket("gemini-weekly", Some(0.4)),
            ],
        )?;
        assert!(samples(&db, &b, None)?.is_empty());
        insert(&mut db, &b, 30, &[bucket("gemini-5h", Some(1.0))])?;
        let rows = samples(&db, &a, None)?;
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.at == 20));
        assert_eq!(rows[0].remaining, 0.0);
        assert_eq!(rows[1].remaining, 0.4);
        Ok(())
    }

    #[test]
    fn only_percentages_and_latest_same_second_value() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        init(&db)?;
        let key = account_key("account@example.org")?;
        let mut count = bucket("credits", None);
        count.amount = Some(100.0);
        insert(
            &mut db,
            &key,
            12,
            &[
                bucket("gemini-5h", Some(0.5)),
                bucket("gemini-weekly", Some(1.0)),
                bucket("missing", None),
                bucket("infinite", Some(f64::INFINITY)),
                bucket("negative", Some(-0.01)),
                bucket("overflow", Some(1.01)),
                bucket("nan", Some(f64::NAN)),
                count,
            ],
        )?;
        let mut corrected = bucket("gemini-5h", Some(0.0));
        corrected.reset = Some(time::OffsetDateTime::from_unix_timestamp(200)?);
        insert(&mut db, &key, 12, &[corrected])?;
        let rows = samples(&db, &key, Some(12))?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "gemini-5h");
        assert_eq!(rows[0].remaining, 0.0);
        assert_eq!(rows[0].reset, Some(200));
        assert_eq!(rows[1].remaining, 1.0);
        assert!(samples(&db, &key, Some(13))?.is_empty());
        Ok(())
    }

    #[test]
    fn retention_and_chronological_order() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        init(&db)?;
        let key = account_key("account@example.org")?;
        let buckets = [bucket("gemini-weekly", Some(0.7))];
        for at in [2, 3, 1, 2 + RETENTION] {
            insert(&mut db, &key, at, &buckets)?;
        }
        let rows = samples(&db, &key, Some(0))?;
        assert_eq!(
            rows.iter().map(|r| r.at).collect::<Vec<_>>(),
            [2, 3, 2 + RETENTION]
        );
        Ok(())
    }
}
