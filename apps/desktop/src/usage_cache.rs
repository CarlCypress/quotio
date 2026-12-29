//! Daily totals from the official Codex service, retained locally as its
//! reporting window moves. No conversation data or plaintext email is stored.
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use ring::digest::{SHA256, digest};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::codex_usage::Report;

#[derive(Clone)]
pub struct Cached {
    pub days: BTreeMap<NaiveDate, u64>,
    pub fetched: i64,
    pub key: String,
}

pub fn key(email: &str) -> String {
    digest(&SHA256, email.trim().to_lowercase().as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn path() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("app", "Quotio", "Quotio")
        .context("no desktop data directory")?;
    Ok(dirs.data_local_dir().join("codex-usage.sqlite3"))
}

fn open(path: &std::path::Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    Ok(db)
}

// Token totals are decimal strings so that the entire u64 range survives
// SQLite's signed 64-bit integer and floating-point affinities.
fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS daily (
            id INTEGER PRIMARY KEY,
            account TEXT NOT NULL,
            day TEXT NOT NULL,
            tokens TEXT NOT NULL,
            fetched INTEGER NOT NULL,
            UNIQUE(account, day)
        );
        CREATE INDEX IF NOT EXISTS recent ON daily(fetched DESC, id DESC);",
    )?;
    Ok(())
}

pub fn read(email: Option<&str>) -> Result<Option<Cached>> {
    let path = path()?;
    if !path.try_exists()? {
        return Ok(None);
    }
    let mut db = open(&path)?;
    let tx = db.transaction()?;
    let result = load(&tx, email.map(key).as_deref())?;
    tx.commit()?;
    Ok(result)
}

fn load(db: &Connection, owner: Option<&str>) -> Result<Option<Cached>> {
    // A requested identity must never fall back to the last synced account.
    let latest = db
        .query_row(
            "SELECT account, fetched FROM daily
         WHERE ?1 IS NULL OR account = ?1 ORDER BY fetched DESC, id DESC LIMIT 1",
            [owner],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?;
    let Some((key, fetched)) = latest else {
        return Ok(None);
    };
    let mut statement = db.prepare("SELECT day, tokens FROM daily WHERE account = ?1")?;
    let mut rows = statement.query([&key])?;
    let mut days = BTreeMap::new();
    let mut total = 0u64;
    while let Some(row) = rows.next()? {
        let day = row.get::<_, String>(0)?.parse::<NaiveDate>()?;
        let tokens = row.get::<_, String>(1)?.parse::<u64>()?;
        total = total
            .checked_add(tokens)
            .context("Codex total exceeds u64")?;
        ensure!(days.insert(day, tokens).is_none(), "duplicate Codex date");
    }
    Ok(Some(Cached { days, fetched, key }))
}

fn report_key(report: &Report) -> Result<String> {
    let email = report
        .email
        .as_deref()
        .map(str::trim)
        .filter(|email| !email.is_empty() && email.contains('@'))
        .context("missing Codex account identity")?;
    ensure!(!report.days.is_empty(), "empty Codex daily usage");
    Ok(key(email))
}

pub fn save(report: &Report, at: i64) -> Result<Cached> {
    let owner = report_key(report)?;
    let path = path()?;
    std::fs::create_dir_all(path.parent().context("invalid cache path")?)?;
    let mut db = open(&path)?;
    setup(&db)?;
    merge(&mut db, &owner, &report.days, at)
}

fn merge(
    db: &mut Connection,
    owner: &str,
    days: &BTreeMap<NaiveDate, u64>,
    at: i64,
) -> Result<Cached> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    {
        // The service gives daily totals, not deltas. A late response may
        // fill a gap but must never overwrite a fresher observation. Replacing
        // a row assigns a new id to order account switches in the same second.
        let mut write = tx.prepare(
            "INSERT OR REPLACE INTO daily (account, day, tokens, fetched)
             SELECT ?1, ?2, ?3, ?4 WHERE NOT EXISTS (
               SELECT 1 FROM daily WHERE account = ?1 AND day = ?2 AND fetched > ?4
             )",
        )?;
        for (day, tokens) in days {
            write.execute(params![owner, day.to_string(), tokens.to_string(), at])?;
        }
    }
    let result = load(&tx, Some(owner))?.context("missing Codex history after merge")?;
    tx.commit()?;
    Ok(result)
}

pub fn clear_all() -> Result<()> {
    let path = path()?;
    if path.try_exists()? {
        clear(&open(&path)?)?;
    }
    Ok(())
}

fn clear(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA secure_delete = ON; DELETE FROM daily;")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        setup(&db).unwrap();
        db
    }

    fn sample(day: u32, count: u64) -> BTreeMap<NaiveDate, u64> {
        BTreeMap::from([(NaiveDate::from_ymd_opt(2026, 11, day).unwrap(), count)])
    }

    #[test]
    fn updates_replace_daily_totals_and_late_reports_only_fill_gaps() {
        let mut db = database();
        let owner = key("a@example.org");
        merge(&mut db, &owner, &sample(2, 4), 10).unwrap();
        merge(&mut db, &owner, &sample(2, 7), 20).unwrap();
        let mut late = sample(1, 0);
        late.extend(sample(2, 5));
        let result = merge(&mut db, &owner, &late, 15).unwrap();
        assert_eq!(result.fetched, 20);
        assert_eq!(result.days.values().copied().collect::<Vec<_>>(), [0, 7]);
        let result = merge(&mut db, &owner, &sample(3, 9), 30).unwrap();
        assert_eq!(result.days.len(), 3);
        assert_eq!(result.days.values().sum::<u64>(), 16);
    }

    #[test]
    fn account_isolation_last_sync_and_clear() {
        let mut db = database();
        let a = key("a@example.org");
        let b = key("b@example.org");
        assert_eq!(a, key(" A@Example.ORG "));
        assert_eq!(a.len(), 64);
        merge(&mut db, &a, &sample(1, 1), 20).unwrap();
        assert!(load(&db, Some(&b)).unwrap().is_none());
        merge(&mut db, &b, &sample(1, 2), 20).unwrap();
        assert_eq!(load(&db, None).unwrap().unwrap().key, b);
        assert_eq!(load(&db, Some(&a)).unwrap().unwrap().days, sample(1, 1));
        merge(&mut db, &a, &sample(1, 3), 21).unwrap();
        assert_eq!(load(&db, None).unwrap().unwrap().key, a);
        clear(&db).unwrap();
        assert!(load(&db, None).unwrap().is_none());
        assert!(load(&db, Some(&a)).unwrap().is_none());
        assert!(load(&db, Some(&b)).unwrap().is_none());
    }

    #[test]
    fn refuses_anonymous_data_and_rolls_back_an_invalid_merge() {
        let report = Report {
            email: None,
            days: sample(1, 1),
        };
        assert!(report_key(&report).is_err());
        let mut db = database();
        let owner = key("a@example.org");
        merge(&mut db, &owner, &sample(1, u64::MAX), 1).unwrap();
        assert!(merge(&mut db, &owner, &sample(2, 1), 2).is_err());
        assert_eq!(load(&db, None).unwrap().unwrap().days, sample(1, u64::MAX));
    }
}
