//! Windows desktop connection to the active Google Antigravity CLI profile.
//! The CLI owns sign-in and credentials. Only quota observations are cached.
use crate::agy::{self, Bucket, Error, Report};
use crate::i18n::tr;
use crate::model::{
    self, AccountView, Allowed, Fix, IssueView, MetricView, Overview, ProviderGroup, Tone,
};
use crate::prefs::{self, ModelAggregation, QuotaDisplay, TotalUsage};
use crate::store::QuotaStore;
use gpui_kit::{App, Context, Global};
use time::{OffsetDateTime, UtcOffset};

pub const ACCOUNT_ID: &str = "official-antigravity-cli";
pub const PROVIDER_ID: &str = "antigravity";
pub const INSTALL_URL: &str = "https://antigravity.google/docs/getting-started/";

pub struct Runtime {
    pub handle: tokio::runtime::Handle,
    pub live: bool,
}
impl Global for Runtime {}

/// A dropped dialog must not leave a sign-in process running.
pub struct Request<T = Report>(tokio::task::JoinHandle<Result<T, Error>>);
impl Request {
    pub fn start(login: bool, cx: &App) -> Self {
        let runtime = cx.global::<Runtime>();
        let live = runtime.live;
        Self(runtime.handle.spawn(async move {
            if !live {
                return Err(Error::Unavailable);
            }
            if login {
                agy::login().await
            } else {
                agy::usage().await
            }
        }))
    }
}
impl<T> Request<T> {
    pub async fn wait(mut self) -> Result<T, Error> {
        (&mut self.0).await.unwrap_or(Err(Error::Unavailable))
    }
}
impl<T> Drop for Request<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub fn error_text(error: Error) -> &'static str {
    match error {
        Error::Missing => tr(
            "Install the official Antigravity CLI to connect.",
            "请先安装 Google 官方 Antigravity CLI。",
        ),
        Error::SignedOut => tr(
            "Sign in to your Google account in the browser.",
            "请在浏览器中登录 Google 账号。",
        ),
        Error::Login => tr(
            "Google sign-in did not finish. Try again.",
            "Google 登录未完成，请重试。",
        ),
        Error::Timeout => tr(
            "Antigravity timed out. Check your network and retry.",
            "Antigravity 请求超时，请检查网络后重试。",
        ),
        Error::Unavailable => tr(
            "Could not get quota from Antigravity. Check your connection and plan.",
            "无法获取 Antigravity 额度，请检查网络及账号套餐。",
        ),
        Error::Invalid => tr(
            "No readable quota. Update the Antigravity CLI and check your plan.",
            "未返回可用额度，请更新 Antigravity CLI 并检查账号套餐。",
        ),
    }
}

#[derive(Default)]
pub struct State {
    result: Option<Result<Report, Error>>,
    checked: Option<OffsetDateTime>,
    started: Option<std::time::Instant>,
    pending: Option<gpui_kit::Task<()>>,
    pub owner: Option<String>,
    pub changed: Option<std::time::Instant>,
    pub write_failed: bool,
    writing: Option<gpui_kit::Task<()>>,
}

impl QuotaStore {
    // Do not write history if we cannot confirm the user's recording preference.
    fn record_google(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(report)) = &self.google.result else {
            if self.google.owner.is_some() {
                self.google.owner = None;
                self.google.changed = Some(std::time::Instant::now());
            }
            return;
        };
        self.google.owner = report.email.clone();
        self.google.write_failed = false;
        let Some(owner) = report.email.clone() else {
            self.google.write_failed = true;
            self.google.changed = Some(std::time::Instant::now());
            return;
        };
        let buckets = report.buckets.clone();
        let at = self.now().unix_timestamp();
        let runtime = cx.global::<Runtime>().handle.clone();
        let settings = self
            .host()
            .call(crate::host::Method::GET, "/v2/settings".into(), None);
        self.google.writing = Some(cx.spawn(async move |this, cx| {
            let ok = match settings
                .await
                .ok()
                .and_then(|s| s["quota_history_enabled"].as_bool())
            {
                Some(true) => matches!(
                    runtime
                        .spawn_blocking(move || {
                            crate::quota_log::record(&owner, at, &buckets)?;
                            let _ = crate::agy_tokens::daily();
                            Ok::<_, anyhow::Error>(())
                        })
                        .await,
                    Ok(Ok(()))
                ),
                Some(false) => true,
                None => false,
            };
            let _ = this.update(cx, |store, cx| {
                store.google.write_failed = !ok;
                store.google.changed = Some(std::time::Instant::now());
                cx.notify();
            });
        }));
    }

    pub fn sync_google(&mut self, cx: &mut Context<Self>) {
        self.read_google(None, cx);
    }

    pub(crate) fn restore_google(&mut self, interval: u64, cx: &mut Context<Self>) {
        // A manual refresh or connection may have finished during host startup.
        if self.google.started.is_none() {
            self.read_google(Some(interval), cx);
        }
    }

    fn read_google(&mut self, startup: Option<u64>, cx: &mut Context<Self>) {
        if !cx.global::<Runtime>().live
            || !prefs::get(cx).track_antigravity
            || self.google.pending.is_some()
        {
            return;
        }
        let request = Request(cx.global::<Runtime>().handle.spawn(async move {
            let email = agy::status().await?;
            if let (Some(interval), Some(owner)) = (startup, email.as_deref()) {
                let key = owner.to_owned();
                if let Ok(Ok(rows)) =
                    tokio::task::spawn_blocking(move || crate::quota_log::latest(&key)).await
                    && let Some((report, at)) =
                        cached_report(owner, rows, OffsetDateTime::now_utc(), interval)
                {
                    return Ok((report, Some(at)));
                }
            }
            Ok((agy::usage_for(email).await?, None))
        }));
        self.google.started = Some(std::time::Instant::now());
        self.google.pending = Some(cx.spawn(async move |this, cx| {
            let result = request.wait().await;
            let _ = this.update(cx, |store, cx| {
                store.google.pending = None;
                if prefs::get(cx).track_antigravity {
                    match result {
                        Ok((report, Some(at))) => {
                            store.google.owner = report.email.clone();
                            store.google.result = Some(Ok(report));
                            store.google.checked = Some(at);
                            let now = std::time::Instant::now();
                            store.google.changed = Some(now);
                            // The next poll is due relative to the observation, not startup.
                            store.google.started =
                                now.checked_sub((store.now() - at).unsigned_abs());
                        }
                        fresh => {
                            store.google.result = Some(fresh.map(|(report, _)| report));
                            store.google.checked = Some(store.now());
                            store.record_google(cx);
                        }
                    }
                    store.rebuild(cx);
                }
            });
        }));
        self.rebuild(cx);
    }

    pub fn connect_google(&mut self, report: Report, cx: &mut Context<Self>) {
        prefs::update(cx, |p| p.track_antigravity = true);
        self.google = State {
            result: Some(Ok(report)),
            checked: Some(self.now()),
            started: Some(std::time::Instant::now()),
            ..Default::default()
        };
        self.record_google(cx);
        self.rebuild(cx);
    }

    pub fn disconnect_google(&mut self, cx: &mut Context<Self>) {
        prefs::update(cx, |p| {
            p.track_antigravity = false;
            p.menu_bar.accounts.retain(|id| id != ACCOUNT_ID);
        });
        if let Some(owner) = self.google.owner.take() {
            cx.global::<Runtime>().handle.spawn_blocking(move || {
                if crate::quota_log::clear(&owner).is_err() {
                    eprintln!("Could not clear local Antigravity history");
                }
            });
        }
        self.google = State::default();
        self.rebuild(cx);
    }
}

fn cached_report(
    owner: &str,
    rows: Vec<crate::quota_log::Sample>,
    now: OffsetDateTime,
    interval: u64,
) -> Option<(Report, OffsetDateTime)> {
    let at = OffsetDateTime::from_unix_timestamp(rows.first()?.at).ok()?;
    if at > now
        || rows.len() > 64
        || (interval > 0 && (now - at).unsigned_abs().as_secs() >= interval)
    {
        return None;
    }
    let mut buckets = Vec::with_capacity(rows.len());
    for row in rows {
        if row.at != at.unix_timestamp() || !(0.0..=1.0).contains(&row.remaining) {
            return None;
        }
        let reset = row
            .reset
            .map(OffsetDateTime::from_unix_timestamp)
            .transpose()
            .ok()?;
        if interval > 0 && reset.is_some_and(|t| t <= now) {
            return None;
        }
        let (prefix, window) = row.id.rsplit_once('-').unwrap_or((&row.id, "Quota"));
        let group = match prefix {
            "gemini" => "Gemini Models",
            "3p" => "Claude and GPT models",
            other => other,
        };
        buckets.push(Bucket {
            group: group.to_owned(),
            window: window.to_owned(),
            id: row.id,
            remaining: Some(row.remaining),
            amount: None,
            reset,
        });
    }
    // SQLite orders by bucket ID, while the CLI lists Gemini first.
    buckets.sort_by_key(|b| !b.id.starts_with("gemini-"));
    Some((
        Report {
            email: Some(owner.to_owned()),
            buckets,
        },
        at,
    ))
}

pub fn label(bucket: &Bucket) -> String {
    let group = if bucket.id.starts_with("3p-") || bucket.group == "Claude and GPT models" {
        "Claude/GPT"
    } else if bucket.group == "Gemini Models" {
        "Gemini"
    } else {
        &bucket.group
    };
    let period = match bucket.window.as_str() {
        "5h" | "session" => tr("5h", "5 小时"),
        "weekly" => tr("weekly", "每周"),
        other => other,
    };
    format!("{group} · {period}")
}

fn metric(b: &Bucket, used: bool, now: OffsetDateTime, offset: UtcOffset) -> MetricView {
    let remaining = b.remaining.map(|v| v as f32);
    let fill = remaining.map(|r| if used { 1. - r } else { r });
    let value = match (fill, b.amount) {
        (Some(f), _) => {
            let n = f * 100.;
            if n.fract().abs() < 0.01 {
                format!("{n:.0}%")
            } else {
                format!("{n:.1}%")
            }
        }
        (_, Some(count)) => format!("{} {count}", tr("Left", "剩余")),
        _ => "—".to_owned(),
    };
    MetricView {
        id: b.id.clone(),
        label: label(b),
        value,
        remaining,
        fill,
        tone: b.remaining.map_or(Tone::Neutral, |x| model::tone(x * 100.)),
        reset: b.reset.map(|at| model::compact_reset(at, now, offset)),
        pace: None,
        tick: None,
        empties: None,
    }
}

fn aggregate(metrics: &[MetricView], prefs: &prefs::Prefs) -> Option<f32> {
    let mut values: Vec<f32> = metrics
        .iter()
        .filter(|m| prefs.total_usage == TotalUsage::Combined || !m.id.ends_with("-weekly"))
        .filter_map(|m| m.remaining)
        .collect();
    if values.is_empty() {
        values.extend(metrics.iter().filter_map(|m| m.remaining));
    }
    match prefs.model_aggregation {
        ModelAggregation::Average if !values.is_empty() => {
            Some(values.iter().sum::<f32>() / values.len() as f32)
        }
        _ => values.into_iter().reduce(f32::min),
    }
}

impl State {
    pub fn report(&self) -> Option<&Report> {
        self.result.as_ref()?.as_ref().ok()
    }

    pub fn refreshing(&self) -> bool {
        self.pending.is_some()
    }

    pub fn error(&self) -> Option<Error> {
        self.result.as_ref()?.as_ref().err().copied()
    }

    pub fn due(&self, seconds: u64) -> bool {
        seconds > 0
            && self.pending.is_none()
            && self
                .started
                .is_none_or(|at| at.elapsed().as_secs() >= seconds)
    }

    pub fn append(
        &self,
        overview: &mut Overview,
        now: OffsetDateTime,
        offset: UtcOffset,
        prefs: &prefs::Prefs,
    ) {
        if !prefs.track_antigravity || (self.result.is_none() && self.pending.is_none()) {
            return;
        }
        let report = self.result.as_ref().and_then(|r| r.as_ref().ok());
        let metrics: Vec<_> = report
            .into_iter()
            .flat_map(|r| &r.buckets)
            .map(|b| metric(b, prefs.quota_display == QuotaDisplay::Used, now, offset))
            .collect();
        let issue = self
            .result
            .as_ref()
            .and_then(|r| r.as_ref().err())
            .map(|e| {
                let login = matches!(e, Error::Missing | Error::SignedOut | Error::Login);
                IssueView {
                    title: if login {
                        tr("Connect Antigravity", "连接 Antigravity")
                    } else {
                        tr("Quota unavailable", "暂时无法获取额度")
                    }
                    .to_owned(),
                    detail: error_text(*e).to_owned(),
                    action: if login {
                        tr("Sign in", "登录")
                    } else {
                        tr("Retry", "重试")
                    }
                    .to_owned(),
                    fix: if login { Fix::SignIn } else { Fix::Retry },
                }
            });
        let updated = self.checked.map(|at| model::compact_ago(now - at));
        let account = AccountView {
            id: ACCOUNT_ID.into(),
            provider_id: PROVIDER_ID.into(),
            name: report
                .and_then(|r| r.email.clone())
                .unwrap_or_else(|| tr("Google account", "Google 账号").to_owned()),
            user_label: None,
            plan: Some(
                if self.pending.is_some() {
                    tr("Refreshing…", "刷新中…")
                } else {
                    "Antigravity CLI"
                }
                .into(),
            ),
            pinned: false,
            enabled: true,
            allowed: Allowed {
                remove: true,
                ..Default::default()
            },
            key_source: None,
            updated: updated.clone(),
            total: aggregate(&metrics, prefs),
            pair: metrics.iter().filter_map(|m| m.remaining).take(2).collect(),
            metrics,
            issue,
        };
        if overview.account_count == 0 {
            overview.updated = updated;
        }
        overview.account_count += 1;
        if let Some(group) = overview
            .groups
            .iter_mut()
            .find(|g| g.provider_id == PROVIDER_ID)
        {
            group.accounts.insert(0, account);
        } else {
            overview.groups.insert(
                0,
                ProviderGroup {
                    provider_id: PROVIDER_ID.into(),
                    name: "Antigravity".into(),
                    accounts: vec![account],
                    issue: None,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(report: Report, display: QuotaDisplay) -> AccountView {
        let settings = prefs::Prefs {
            track_antigravity: true,
            quota_display: display,
            ..Default::default()
        };
        let mut overview = Overview::default();
        let state = State {
            result: Some(Ok(report)),
            ..Default::default()
        };
        let now = OffsetDateTime::now_utc();
        state.append(&mut overview, now, UtcOffset::UTC, &prefs::Prefs::default());
        assert_eq!(overview.account_count, 0);
        state.append(&mut overview, now, UtcOffset::UTC, &settings);
        assert_eq!(overview.account_count, 1);
        overview.groups.remove(0).accounts.remove(0)
    }

    #[test]
    fn restored_report_keeps_timestamp_zero_and_reset() {
        let now = OffsetDateTime::from_unix_timestamp(120).unwrap();
        let rows = vec![
            crate::quota_log::Sample {
                at: 100,
                id: "3p-weekly".into(),
                remaining: 0.25,
                reset: None,
            },
            crate::quota_log::Sample {
                at: 100,
                id: "gemini-5h".into(),
                remaining: 0.0,
                reset: Some(200),
            },
        ];
        let (report, checked) = cached_report("a@example.org", rows, now, 60).unwrap();
        assert_eq!(checked.unix_timestamp(), 100);
        assert_eq!(report.email.as_deref(), Some("a@example.org"));
        assert_eq!(report.buckets[0].remaining, Some(0.0));
        assert_eq!(report.buckets[0].window, "5h");
        assert_eq!(report.buckets[0].group, "Gemini Models");
        assert_eq!(report.buckets[0].reset.unwrap().unix_timestamp(), 200);
        assert_eq!(report.buckets[1].group, "Claude and GPT models");
        assert_eq!(report.buckets[1].remaining, Some(0.25));
    }

    #[test]
    fn startup_respects_interval_reset_and_manual_mode() {
        let now = OffsetDateTime::from_unix_timestamp(120).unwrap();
        let restore = |at, reset, interval| {
            let row = crate::quota_log::Sample {
                at,
                id: "gemini-weekly".into(),
                remaining: 0.6,
                reset,
            };
            cached_report("a@example.org", vec![row], now, interval)
        };
        assert!(cached_report("a@example.org", vec![], now, 0).is_none());
        assert!(restore(121, None, 0).is_none());
        assert!(restore(61, Some(121), 60).is_some());
        assert!(restore(60, None, 60).is_none());
        assert!(restore(61, Some(120), 60).is_none());
        assert!(restore(1, Some(2), 0).is_some());
    }

    #[test]
    fn manual_mode_and_refresh_interval() {
        let mut state = State::default();
        assert!(!state.due(0));
        assert!(state.due(60));
        state.started = Some(std::time::Instant::now());
        assert!(!state.due(60));
        state.started = Some(std::time::Instant::now() - std::time::Duration::from_secs(61));
        assert!(state.due(60));
        assert!(!state.due(0));
    }

    #[test]
    fn account_obeys_tracking_and_quota_preferences() {
        let report = Report {
            email: None,
            buckets: vec![Bucket {
                group: "Gemini Models".into(),
                id: "gemini-5h".into(),
                remaining: Some(0.25),
                amount: None,
                window: "5h".into(),
                reset: None,
            }],
        };
        let left = account(report.clone(), QuotaDisplay::Remaining);
        let used = account(report, QuotaDisplay::Used);
        assert_eq!(left.metrics[0].value, "25%");
        assert_eq!(used.metrics[0].value, "75%");
        assert_eq!(used.total, Some(0.25));
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "requires the official Antigravity CLI and a signed-in Windows user"]
    async fn live_antigravity_quota() {
        let report = agy::usage().await.expect("Antigravity quota");
        assert!(report.email.is_some(), "missing Google account label");
        let expected = report.buckets.len();
        let result = account(report, QuotaDisplay::Remaining);
        assert!(!result.metrics.is_empty() && result.metrics.len() == expected);
        for metric in &result.metrics {
            if let Some(remaining) = metric.remaining {
                assert!((0.0..=1.0).contains(&remaining));
                println!(
                    "{} {} reset={}",
                    metric.label,
                    metric.value,
                    metric.reset.is_some()
                );
            }
        }
    }
}
