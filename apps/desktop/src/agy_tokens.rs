//! Machine-local Antigravity token history. Run on a blocking worker. Only
//! numeric counters and day numbers are cached under hashed conversation IDs.
//! No prompt, reply, file path or Google account is persisted or logged.
use std::collections::BTreeMap;
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context as _, Result, ensure};
use chrono::{DateTime, Datelike as _, Local, NaiveDate};
use ring::digest::{self, SHA256};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, TransactionBehavior, params};
use serde::Deserialize;

const MAX_FILE: u64 = 512 * 1024 * 1024;
const MAX_LINE: u64 = 16 * 1024 * 1024;

type Days = BTreeMap<NaiveDate, u64>;
type Steps = BTreeMap<i64, (i32, i64)>;

#[derive(Deserialize)]
struct Counters<'a> {
    step_index: i64,
    created_at: &'a str,
    input_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

fn step(line: &[u8]) -> Option<(i64, i32, i64)> {
    // serde skips all unrelated fields, including message text.
    let r: Counters<'_> = serde_json::from_slice(line).ok()?;
    let tokens = r
        .input_tokens
        .unwrap_or_default()
        .checked_add(r.cache_read_tokens.unwrap_or_default())?
        .checked_add(r.output_tokens.unwrap_or_default())?;
    if r.step_index < 0 || tokens == 0 {
        return None;
    }
    let date = DateTime::parse_from_rfc3339(r.created_at)
        .ok()?
        .with_timezone(&Local)
        .date_naive();
    Some((
        r.step_index,
        date.num_days_from_ce(),
        tokens.try_into().ok()?,
    ))
}

fn parse(mut reader: impl BufRead) -> io::Result<Steps> {
    let mut steps = Steps::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if n as u64 > MAX_LINE {
            if !line.ends_with(b"\n") {
                reader.skip_until(b'\n')?;
            }
            continue;
        }
        if let Some((index, day, tokens)) = step(&line) {
            let entry = steps.entry(index).or_insert((day, tokens));
            if tokens > entry.1 {
                *entry = (day, tokens);
            }
        }
    }
    Ok(steps)
}

// symlink_metadata checks the entry itself. On Windows also reject junctions
// and other reparse points at every component below the user's home directory.
fn regular(path: &Path, directory: bool) -> Option<Metadata> {
    let meta = fs::symlink_metadata(path).ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        if meta.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    (if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    })
    .then_some(meta)
}

fn stamp(meta: &Metadata) -> Option<(i64, i64)> {
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let len = meta.len();
    if len > MAX_FILE {
        return None;
    }
    Some((modified.as_nanos().try_into().ok()?, len as i64))
}

fn load(path: &Path, expected: (i64, i64)) -> Option<Steps> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path).ok()?;
    if stamp(&file.metadata().ok()?)? != expected {
        return None;
    }
    let rows = parse(BufReader::new((&file).take(expected.1 as u64))).ok()?;
    // A concurrent append can be picked up on the next refresh.
    (stamp(&file.metadata().ok()?)? == expected).then_some(rows)
}

fn path() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("app", "Quotio", "Quotio")
        .context("No local application directory")?;
    Ok(dirs.data_local_dir().join("antigravity-tokens.sqlite3"))
}

fn init(db: &Connection) -> Result<()> {
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "PRAGMA secure_delete = ON;
         CREATE TABLE IF NOT EXISTS files (
             id INTEGER PRIMARY KEY,
             conversation BLOB NOT NULL,
             source INTEGER NOT NULL,
             modified INTEGER NOT NULL,
             size INTEGER NOT NULL,
             UNIQUE(conversation, source)
         );
         CREATE TABLE IF NOT EXISTS steps (
             file INTEGER NOT NULL,
             step INTEGER NOT NULL,
             day INTEGER NOT NULL,
             tokens INTEGER NOT NULL,
             PRIMARY KEY(file, step)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS totals (
             conversation BLOB NOT NULL,
             day INTEGER NOT NULL,
             tokens INTEGER NOT NULL,
             PRIMARY KEY(conversation, day)
         ) WITHOUT ROWID;",
    )?;
    Ok(())
}

/// Only call the loader if this specific file's timestamp or length changed.
/// Keep numeric step counts so a mirror can change without re-reading its peer.
fn update(
    db: &Connection,
    key: &[u8],
    source: i64,
    (modified, size): (i64, i64),
    loader: impl FnOnce() -> Option<Steps>,
) -> Result<()> {
    let previous: Option<(i64, i64)> = db
        .query_row(
            "SELECT modified, size FROM files WHERE conversation=?1 AND source=?2",
            params![key, source],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if previous == Some((modified, size)) {
        return Ok(());
    }
    let Some(rows) = loader() else {
        return Ok(());
    };
    let id: i64 = db.query_row(
        "INSERT INTO files(conversation,source,modified,size) VALUES(?1,?2,?3,?4)
         ON CONFLICT(conversation,source) DO UPDATE SET
             modified=excluded.modified, size=excluded.size RETURNING id",
        params![key, source, modified, size],
        |r| r.get(0),
    )?;
    db.execute("DELETE FROM steps WHERE file=?1", [id])?;
    let mut insert = db.prepare("INSERT INTO steps VALUES(?1,?2,?3,?4)")?;
    for (index, (day, value)) in rows {
        insert.execute(params![id, index, day, value])?;
    }
    db.execute("DELETE FROM totals WHERE conversation=?1", [key])?;
    // One row per conversation + step, even with overlapping copies in both roots.
    db.execute(
        "INSERT INTO totals(conversation,day,tokens)
         SELECT ?1, day, SUM(tokens) FROM (
             SELECT day, tokens, ROW_NUMBER() OVER (
                 PARTITION BY step ORDER BY tokens DESC, source
             ) AS rank
             FROM files JOIN steps ON files.id=steps.file WHERE conversation=?1
         ) WHERE rank=1 GROUP BY day",
        [key],
    )?;
    Ok(())
}

fn scan(db: &Connection, home: &Path) -> Result<()> {
    let gemini = home.join(".gemini");
    if regular(&gemini, true).is_none() {
        return Ok(());
    }
    for (source, folder) in ["antigravity", "antigravity-cli"].iter().enumerate() {
        let base = gemini.join(folder);
        let brain = base.join("brain");
        if regular(&base, true).is_none() || regular(&brain, true).is_none() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&brain) else {
            continue;
        };
        for entry in entries.flatten() {
            let session = entry.path();
            let generated = session.join(".system_generated");
            let logs = generated.join("logs");
            if [&session, &generated, &logs]
                .iter()
                .any(|p| regular(p, true).is_none())
            {
                continue;
            }
            let file = logs.join("transcript.jsonl");
            let Some(info) = regular(&file, false).and_then(|m| stamp(&m)) else {
                continue;
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let key = digest::digest(&SHA256, name.to_ascii_lowercase().as_bytes());
            update(db, key.as_ref(), source as i64, info, || load(&file, info))?;
        }
    }
    // Deleting or moving a transcript does not erase already observed days.
    Ok(())
}

fn totals(db: &Connection) -> Result<Days> {
    let mut stmt = db.prepare("SELECT day, SUM(tokens) FROM totals GROUP BY day")?;
    let mut rows = stmt.query([])?;
    let mut result = Days::new();
    while let Some(row) = rows.next()? {
        let date = NaiveDate::from_num_days_from_ce_opt(row.get(0)?).context("Invalid day")?;
        result.insert(date, u64::try_from(row.get::<_, i64>(1)?)?);
    }
    Ok(result)
}

pub fn daily() -> Result<Days> {
    let home = directories::BaseDirs::new().context("No home directory")?;
    let path = path()?;
    fs::create_dir_all(path.parent().context("Missing cache directory")?)?;
    ensure!(
        !path.try_exists()? || regular(&path, false).is_some(),
        "Invalid usage cache"
    );
    let mut db = Connection::open(path)?;
    init(&db)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    scan(&tx, home.home_dir())?;
    let result = totals(&tx)?;
    tx.commit()?;
    Ok(result)
}

/// Used at startup and on navigation. Never looks at the transcript directories.
pub fn cached() -> Result<Option<Days>> {
    let path = path()?;
    if !path.try_exists()? {
        return Ok(None);
    }
    ensure!(regular(&path, false).is_some(), "Invalid usage cache");
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    Ok(Some(totals(&db)?))
}

fn erase(db: &Connection) -> Result<()> {
    db.execute_batch("DELETE FROM steps; DELETE FROM files; DELETE FROM totals;")?;
    Ok(())
}

pub fn clear() -> Result<()> {
    let path = path()?;
    if !path.try_exists()? {
        return Ok(());
    }
    ensure!(regular(&path, false).is_some(), "Invalid usage cache");
    let mut db = Connection::open(path)?;
    init(&db)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    erase(&tx)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day() -> NaiveDate {
        DateTime::parse_from_rfc3339("2026-04-12T22:15:34.123456789Z")
            .unwrap()
            .with_timezone(&Local)
            .date_naive()
    }

    #[test]
    fn totals_use_all_three_independent_values_and_skip_unfinished_records() -> Result<()> {
        let data = br#"{"step_index":1,"created_at":"2026-04-12T22:15:34.123456789Z","input_tokens":8,"cache_read_tokens":7,"output_tokens":3,"other":{"input_tokens":9999}}
{"step_index":1,"created_at":"2026-04-12T22:15:34Z","input_tokens":8}
{"step_index":2,"created_at":"2026-04-12T22:15:34+00:00","output_tokens":42}
{"step_index":3,"created_at":"2026-04-12T22:15:34Z","output_tokens":null}
{"step_index":4,"created_at":"not a time","input_tokens":123}
{"step_index":5,"input_tokens":10}
{"step_index":6,"created_at":"2026-04-12T22:15:34Z","input_tokens":18446744073709551615,"output_tokens":2}
{"created_at":"2026-04-12T22:15:34Z","input_tokens":10}
{"step_index":7,"created_at":"2026-04-12T22:15:34Z","input_tokens":-1}
{"step_index":8,"created_at":"2026-04-12T22:15:34Z","input_tokens":5"#;
        let d = day().num_days_from_ce();
        assert_eq!(parse(&data[..])?, Steps::from([(1, (d, 18)), (2, (d, 42))]));
        Ok(())
    }

    #[test]
    fn oversized_line_does_not_hide_the_next_complete_record() -> Result<()> {
        let mut bytes = vec![b'x'; MAX_LINE as usize + 2];
        bytes.extend_from_slice(b"\n");
        bytes.extend_from_slice(
            br#"{"step_index":0,"created_at":"2026-04-12T22:15:34Z","cache_read_tokens":9}"#,
        );
        assert_eq!(parse(&bytes[..])?[&0].1, 9);
        Ok(())
    }

    #[test]
    fn unchanged_files_are_skipped_and_mirrors_deduplicated() -> Result<()> {
        let db = Connection::open_in_memory()?;
        init(&db)?;
        let d = day().num_days_from_ce();
        let next = day().succ_opt().unwrap();
        update(&db, b"one", 0, (1, 100), || {
            Some(Steps::from([(1, (d, 16)), (2, (d, 30))]))
        })?;
        update(&db, b"one", 1, (1, 200), || {
            Some(Steps::from([(1, (d, 16)), (3, (d + 1, 7))]))
        })?;
        update(&db, b"two", 0, (1, 50), || Some(Steps::from([(1, (d, 2))])))?;
        assert_eq!(totals(&db)?, Days::from([(day(), 48), (next, 7)]));
        update(&db, b"one", 1, (1, 200), || panic!("read unchanged file"))?;
        update(&db, b"one", 0, (1, 150), || {
            Some(Steps::from([(1, (d, 16)), (2, (d, 30)), (4, (d + 1, 9))]))
        })?;
        assert_eq!(totals(&db)?, Days::from([(day(), 48), (next, 16)]));
        // A rewrite with the same size, followed by a failed read of another file.
        update(&db, b"two", 0, (2, 50), || Some(Steps::from([(1, (d, 5))])))?;
        update(&db, b"one", 1, (3, 250), || None)?;
        init(&db)?;
        assert_eq!(totals(&db)?, Days::from([(day(), 51), (next, 16)]));
        erase(&db)?;
        assert!(totals(&db)?.is_empty());
        update(&db, b"one", 1, (1, 200), || {
            Some(Steps::from([(1, (d, 16))]))
        })?;
        assert_eq!(totals(&db)?, Days::from([(day(), 16)]));
        Ok(())
    }
}
