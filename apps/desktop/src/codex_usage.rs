//! Account-wide Codex daily tokens. The official app-server owns authentication.
//! Only the display label and daily totals are kept, never raw RPC responses.
use std::{collections::BTreeMap, path::PathBuf, process::Stdio, time::Duration};

use chrono::NaiveDate;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    time::timeout,
};

#[derive(Clone)]
pub struct Report {
    pub days: BTreeMap<NaiveDate, u64>,
    pub email: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Missing,
    SignedOut,
    Unsupported,
    Empty,
    Timeout,
    Unavailable,
    Invalid,
}

#[cfg(windows)]
fn executable() -> Result<PathBuf, Error> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr::null_mut};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetPackagesByPackageFamily(
            family: *const u16,
            count: *mut u32,
            names: *mut *mut u16,
            chars: *mut u32,
            buffer: *mut u16,
        ) -> i32;
        fn GetPackagePathByFullName(name: *const u16, chars: *mut u32, path: *mut u16) -> i32;
    }

    // Ask Windows for the current user's registered Store package, including
    // its publisher ID. Never search the working directory or arbitrary PATHs.
    let family = "OpenAI.Codex_2p2nqsd0c76g0\0"
        .encode_utf16()
        .collect::<Vec<_>>();
    let mut names = [null_mut(); 32];
    let mut buffer = vec![0u16; 8192];
    let mut count = names.len() as u32;
    let mut chars = buffer.len() as u32;
    // SAFETY: family is NUL terminated and both outputs have their stated capacity.
    let status = unsafe {
        GetPackagesByPackageFamily(
            family.as_ptr(),
            &mut count,
            names.as_mut_ptr(),
            &mut chars,
            buffer.as_mut_ptr(),
        )
    };
    if status != 0 || count == 0 {
        return Err(Error::Missing);
    }
    let mut path = vec![0u16; 32768];
    for name in names.into_iter().take(count as usize) {
        let mut len = path.len() as u32;
        // SAFETY: Windows populated these pointers into the still-live buffer.
        // len is the allocated path capacity in UTF-16 code units.
        if name.is_null()
            || unsafe { GetPackagePathByFullName(name, &mut len, path.as_mut_ptr()) } != 0
        {
            continue;
        }
        let Some(end) = path.iter().position(|&ch| ch == 0) else {
            continue;
        };
        let exe = PathBuf::from(OsString::from_wide(&path[..end])).join("app/resources/codex.exe");
        if exe.is_absolute() && exe.is_file() {
            return Ok(exe);
        }
    }
    Err(Error::Missing)
}

#[cfg(not(windows))]
fn executable() -> Result<PathBuf, Error> {
    Err(Error::Missing)
}

pub async fn fetch() -> Result<Report, Error> {
    let exe = executable()?;
    let mut cmd = Command::new(&exe);
    cmd.args(["app-server", "--listen", "stdio://"])
        .current_dir(exe.parent().ok_or(Error::Missing)?)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_clear();
    // Match the user's OS profile and networking without forwarding API keys.
    for key in [
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "PATH",
        "PATHEXT",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "USERNAME",
        "USERDOMAIN",
        "HOMEDRIVE",
        "HOMEPATH",
        "LANG",
        "LC_ALL",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "NO_PROXY",
        "ALL_PROXY",
        "SSL_CERT_DIR",
        "SSL_CERT_FILE",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    if let Some(home) = std::env::var_os("CODEX_HOME").map(PathBuf::from)
        && home.is_absolute()
    {
        cmd.env("CODEX_HOME", home);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = cmd.spawn().map_err(|_| Error::Unavailable)?;
    let input = child.stdin.take().ok_or(Error::Unavailable)?;
    let output = child.stdout.take().ok_or(Error::Unavailable)?;
    let result = timeout(Duration::from_secs(60), exchange(input, output))
        .await
        .unwrap_or(Err(Error::Timeout));
    // Dropping exchange closes stdin on every return path. Allow a clean exit
    // before stopping this specific subprocess if it is still waiting.
    if !matches!(
        timeout(Duration::from_secs(3), child.wait()).await,
        Ok(Ok(_))
    ) {
        let _ = timeout(Duration::from_secs(2), child.kill()).await;
    }
    result
}

async fn exchange(mut input: ChildStdin, output: ChildStdout) -> Result<Report, Error> {
    // Bound the entire exchange, including notifications and unterminated lines.
    let mut reader = BufReader::new(output.take(2 * 1024 * 1024));
    send(
        &mut input,
        json!({
            "id": 1, "method": "initialize",
            "params": {
                "clientInfo": {"name": "quotio", "version": env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi": false}
            }
        }),
    )
    .await?;
    reply(&mut reader, 1).await?;
    send(&mut input, json!({"method": "initialized"})).await?;
    let account =
        |id| json!({"id": id, "method": "account/read", "params": {"refreshToken": false}});
    send(&mut input, account(2)).await?;
    let email = account_label(&reply(&mut reader, 2).await?)?;
    send(&mut input, json!({"id": 3, "method": "account/usage/read"})).await?;
    let days = daily_usage(&reply(&mut reader, 3).await?)?;
    send(&mut input, account(4)).await?;
    if email != account_label(&reply(&mut reader, 4).await?)? {
        // The active account changed while the query was running.
        return Err(Error::Unavailable);
    }
    Ok(Report { days, email })
}

async fn send(input: &mut ChildStdin, request: Value) -> Result<(), Error> {
    let mut bytes = serde_json::to_vec(&request).map_err(|_| Error::Invalid)?;
    bytes.push(b'\n');
    input
        .write_all(&bytes)
        .await
        .map_err(|_| Error::Unavailable)
}

async fn reply(reader: &mut (impl AsyncBufRead + Unpin), id: u64) -> Result<Value, Error> {
    let mut line = Vec::new();
    for _ in 0..128 {
        line.clear();
        if reader
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| Error::Unavailable)?
            == 0
        {
            return Err(Error::Unavailable);
        }
        if line.last() != Some(&b'\n') {
            return Err(Error::Invalid);
        }
        let mut msg: Value = serde_json::from_slice(&line).map_err(|_| Error::Invalid)?;
        if msg["id"].as_u64() != Some(id) {
            continue;
        }
        if let Some(error) = msg.get("error").filter(|e| !e.is_null()) {
            return Err(match error["code"].as_i64() {
                Some(-32601) => Error::Unsupported,
                Some(401) => Error::SignedOut,
                _ => Error::Unavailable,
            });
        }
        return msg.get_mut("result").map(Value::take).ok_or(Error::Invalid);
    }
    Err(Error::Invalid)
}

fn account_label(result: &Value) -> Result<Option<String>, Error> {
    let account = result.get("account").ok_or(Error::Invalid)?;
    if account.is_null() {
        return Err(Error::SignedOut);
    }
    if account["type"] == "apiKey" || account["type"] == "bedrock" {
        return Err(Error::Unsupported);
    }
    Ok(account["email"]
        .as_str()
        .map(str::trim)
        .filter(|s| s.contains('@') && s.len() <= 254 && !s.chars().any(char::is_control))
        .map(str::to_owned))
}

fn daily_usage(result: &Value) -> Result<BTreeMap<NaiveDate, u64>, Error> {
    let rows = &result["dailyUsageBuckets"];
    if rows.is_null() {
        return Err(Error::Empty);
    }
    let mut days = BTreeMap::new();
    let mut total = 0u64;
    for row in rows.as_array().ok_or(Error::Invalid)? {
        if row.is_null() || row.get("tokens").is_some_and(Value::is_null) {
            continue;
        }
        let day: NaiveDate = row["startDate"]
            .as_str()
            .ok_or(Error::Invalid)?
            .parse()
            .map_err(|_| Error::Invalid)?;
        let tokens = row["tokens"].as_u64().ok_or(Error::Invalid)?;
        total = total.checked_add(tokens).ok_or(Error::Invalid)?;
        if days.insert(day, tokens).is_some() {
            return Err(Error::Invalid);
        }
    }
    if days.is_empty() {
        return Err(Error::Empty);
    }
    Ok(days)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_sorted_and_zero_is_not_an_absent_sample() {
        let days = daily_usage(&json!({"dailyUsageBuckets": [
            {"startDate":"2026-01-03","tokens":5000000000u64},
            {"startDate":"2026-01-01","tokens":0},
            {"startDate":"2026-01-02","tokens":null}
        ]}))
        .unwrap();
        assert_eq!(
            days.values().copied().collect::<Vec<_>>(),
            vec![0, 5000000000u64]
        );
        assert_eq!(
            daily_usage(&json!({"dailyUsageBuckets":null})),
            Err(Error::Empty)
        );
        assert_eq!(
            daily_usage(&json!({"summary":{"lifetimeTokens":100}})),
            Err(Error::Empty)
        );
    }

    #[test]
    fn invalid_or_duplicate_days_never_inflate_totals() {
        for rows in [
            json!([{"startDate":"2026-02-29","tokens":1}]),
            json!([{"startDate":"2026-02-01","tokens":-1}]),
            json!([{"startDate":"2026-02-01","tokens":1},{"startDate":"2026-02-01","tokens":1}]),
            json!([{"startDate":"2026-02-01","tokens":u64::MAX},{"startDate":"2026-02-02","tokens":1}]),
        ] {
            assert_eq!(
                daily_usage(&json!({"dailyUsageBuckets":rows})),
                Err(Error::Invalid)
            );
        }
    }

    #[tokio::test]
    async fn ignores_notifications_and_recognizes_old_servers() {
        let mut stream = &b"{\"method\":\"initialized\"}\n{\"id\":1,\"result\":{}}\n{\"id\":2,\"error\":{\"code\":-32601}}\n"[..];
        assert_eq!(reply(&mut stream, 1).await, Ok(json!({})));
        assert_eq!(reply(&mut stream, 2).await, Err(Error::Unsupported));
        assert_eq!(
            account_label(&json!({"account":null})),
            Err(Error::SignedOut)
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "requires an installed Codex desktop app with an authenticated account"]
    async fn live_codex_usage() {
        let report = fetch().await.expect("account history unavailable");
        assert!(!report.days.is_empty());
        println!("Daily Codex usage records: {}", report.days.len());
    }
}
