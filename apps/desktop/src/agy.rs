//! Windows Antigravity integration through Google's unmodified CLI.
//! The CLI owns sign-in, OAuth callbacks and session refresh. Only its public
//! account label and quota data cross into the desktop app.
use std::{path::PathBuf, process::Stdio, time::Duration};

use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::{io::AsyncReadExt as _, process::Command, time::timeout};

#[derive(Debug, Clone)]
pub struct Report {
    pub email: Option<String>,
    pub buckets: Vec<Bucket>,
}

#[derive(Debug, Clone)]
pub struct Bucket {
    pub id: String,
    pub group: String,
    pub window: String,
    pub remaining: Option<f64>,
    pub amount: Option<f64>,
    pub reset: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Missing,
    SignedOut,
    Login,
    Timeout,
    Unavailable,
    Invalid,
}

fn executable() -> Result<PathBuf, Error> {
    // Never resolve a login command against PATH or a project's working directory.
    if !cfg!(windows) {
        return Err(Error::Missing);
    }
    directories::BaseDirs::new()
        .map(|dirs| dirs.data_local_dir().join("agy/bin/agy.exe"))
        .filter(|path| path.is_absolute() && path.is_file())
        .ok_or(Error::Missing)
}

pub fn installed() -> bool {
    executable().is_ok()
}

enum Action {
    Status,
    Usage,
    Login,
}

async fn run(action: Action) -> Result<Vec<u8>, Error> {
    let exe = executable()?;
    let mut cmd = Command::new(&exe);
    // Use a neutral cwd. In particular, never run with a repository's project
    // configuration or forward unrelated provider secrets to this child.
    cmd.current_dir(exe.parent().ok_or(Error::Missing)?)
        .env_clear()
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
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
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW; agy opens the browser.
    let (args, seconds, limit): (&[&str], u64, u64) = match action {
        Action::Status => (&["login", "--status"], 20, 8192),
        Action::Usage => (&["usage", "--json"], 60, 1024 * 1024),
        Action::Login => (&["login"], 300, 0),
    };
    cmd.args(args).stdout(if limit == 0 {
        Stdio::null()
    } else {
        Stdio::piped()
    });
    timeout(Duration::from_secs(seconds), async {
        let mut child = cmd.spawn().map_err(|_| Error::Unavailable)?;
        let mut bytes = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            stdout
                .take(limit + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| Error::Unavailable)?;
            if bytes.len() as u64 > limit {
                return Err(Error::Invalid);
            }
        }
        let status = child.wait().await.map_err(|_| Error::Unavailable)?;
        if status.success() {
            Ok(bytes)
        } else {
            Err(match action {
                Action::Status if status.code() == Some(1) => Error::SignedOut,
                Action::Login => Error::Login,
                _ => Error::Unavailable,
            })
        }
    })
    .await
    .map_err(|_| Error::Timeout)?
}

/// Only an explicit user action may launch the interactive browser flow.
pub async fn login() -> Result<Report, Error> {
    run(Action::Login).await?;
    usage().await
}

/// Scheduled refresh is noninteractive, even after the CLI session expires.
pub async fn usage() -> Result<Report, Error> {
    usage_for(status().await?).await
}

/// Identify the local CLI session without requesting a quota update.
pub(crate) async fn status() -> Result<Option<String>, Error> {
    Ok(account_label(&run(Action::Status).await?))
}

pub(crate) async fn usage_for(email: Option<String>) -> Result<Report, Error> {
    parse(&run(Action::Usage).await?, email)
}

fn account_label(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    // Do not use the whole command output as a UI label or error message.
    text.split_whitespace().find_map(|part| {
        let value = part.trim_matches(['(', ')', '<', '>', '"', ',', ';']);
        let (user, domain) = value.split_once('@')?;
        (!user.is_empty()
            && domain.contains('.')
            && !domain.contains('@')
            && value.len() <= 254
            && !value.chars().any(char::is_control))
        .then(|| value.to_owned())
    })
}

fn field(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 160 && !s.chars().any(char::is_control))
}

fn number(value: &Value) -> Result<Option<f64>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| n.is_finite() && *n >= 0.0)
        .map(Some)
        .ok_or(Error::Invalid)
}

fn parse(bytes: &[u8], email: Option<String>) -> Result<Report, Error> {
    let root: Value = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
    if root["status"] != "SUCCESS" {
        return Err(Error::Unavailable);
    }
    if root["command"]["name"] != "usage" {
        return Err(Error::Invalid);
    }
    // The top-level usage object counts the command's tokens, not quota.
    let groups = root["command"]["data"]["groups"]
        .as_array()
        .ok_or(Error::Unavailable)?;
    let mut buckets = Vec::new();
    for group in groups {
        if group["disabled"] == true {
            continue;
        }
        let start = buckets.len();
        for item in group["buckets"].as_array().into_iter().flatten() {
            if item["disabled"] == true {
                continue;
            }
            let remaining = number(&item["remaining_fraction"])?;
            let amount = number(&item["remaining_amount"])?;
            if remaining.is_none() && amount.is_none() {
                continue;
            }
            if remaining.is_some_and(|n| n > 1.0) || buckets.len() >= 64 {
                return Err(Error::Invalid);
            }
            let raw_id = field(&item["id"]);
            let name = field(&group["name"]).unwrap_or("Antigravity");
            let window = field(&item["window"])
                .or_else(|| raw_id?.rsplit_once('-').map(|(_, tail)| tail))
                .or_else(|| field(&item["name"]))
                .unwrap_or("Quota");
            let id = raw_id.map_or_else(|| format!("{name}-{window}"), str::to_owned);
            let reset = field(&item["reset_time"])
                .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
                .filter(|at| at.unix_timestamp() > 0);
            buckets.push(Bucket {
                id,
                group: name.to_owned(),
                window: window.to_owned(),
                remaining,
                amount,
                reset,
            });
        }
        buckets[start..].sort_by_key(|b| match b.window.as_str() {
            "5h" | "session" => 0,
            "weekly" => 1,
            _ => 2,
        });
    }
    if buckets.is_empty() {
        return Err(Error::Unavailable);
    }
    Ok(Report { email, buckets })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(groups: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "status":"SUCCESS", "usage":{"total_tokens": 999},
            "command":{"name":"usage","data":{"groups":groups}}
        }))
        .unwrap()
    }

    #[test]
    fn keeps_zero_and_separate_model_windows() {
        let email = account_label(b"Signed in as someone@example.test (Google)\r\n");
        let result = parse(&fixture(json!([
            {"name":"Gemini Models","buckets":[
                {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.954,"reset_time":"2027-01-03T01:02:04Z"},
                {"id":"gemini-5h","window":"5h","remaining_fraction":0,"reset_time":"1970-01-01T00:00:00Z"}
            ]},
            {"name":"Claude and GPT models","buckets":[
                {"id":"3p-weekly","remaining_fraction":1},
                {"id":"3p-5h","remaining_fraction":0.5}
            ]}
        ])),email).unwrap();
        assert_eq!(result.email.as_deref(), Some("someone@example.test"));
        assert_eq!(result.buckets.len(), 4);
        assert_eq!(result.buckets[0].remaining, Some(0.0));
        assert!(result.buckets[0].reset.is_none());
        assert_eq!(result.buckets[1].remaining, Some(0.954));
        assert!(result.buckets[1].reset.is_some());
        assert_eq!(result.buckets[2].id, "3p-5h");
        assert_eq!(result.buckets[3].group, "Claude and GPT models");
    }

    #[test]
    fn count_limits_do_not_become_percentages() {
        let report = parse(
            &fixture(json!([{"name":"Team","buckets":[
                {"name":"Requests","remaining_amount":"42"},
                {"disabled":true,"remaining_fraction":0},
                {"name":"Unknown"}
            ]}])),
            None,
        )
        .unwrap();
        assert_eq!(report.buckets.len(), 1);
        assert_eq!(report.buckets[0].amount, Some(42.0));
        assert_eq!(report.buckets[0].remaining, None);
    }

    #[test]
    fn invalid_or_unavailable_quota_is_never_shown_as_zero() {
        assert_eq!(parse(b"not JSON", None).unwrap_err(), Error::Invalid);
        assert_eq!(
            parse(&fixture(json!([])), None).unwrap_err(),
            Error::Unavailable
        );
        for value in [json!(-0.1), json!(1.2), json!("NaN")] {
            let bytes = fixture(json!([{"buckets":[{"remaining_fraction":value}]}]));
            assert_eq!(parse(&bytes, None).unwrap_err(), Error::Invalid);
        }
        assert_eq!(account_label(b"No user"), None);
    }
}
