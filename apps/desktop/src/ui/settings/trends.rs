//! Token totals share a calendar and persistent caches. Quota observations remain
//! separate because a balance cannot be converted to a token count.
use super::{
    Page, SettingsWindow,
    widgets::{page_with, segmented, select},
};
use crate::antigravity::{self, Runtime};
use crate::codex_usage::{self, Error};
use crate::i18n::{tr, tr_format, zh};
use crate::theme::{Palette, palette};
use crate::trend::{Bin, Period, Series, local_time};
use crate::ui::{ButtonKind, button, button_with_icon, note, shown_name};
use crate::{agy_tokens, model::AccountView, usage_cache};
use gpui_kit::assets::IconName;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, Task, div, prelude::FluentBuilder as _, px, relative,
};
use std::{collections::BTreeMap, time::Instant};

type Days = BTreeMap<chrono::NaiveDate, u64>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Total,
    Codex,
    Antigravity,
}

#[derive(Default)]
pub(super) struct State {
    period: Period,
    pages_back: i64,
    hovered: Option<i64>,
    metric: String,
    name: Option<String>,
    query: Option<Task<()>>,
    quotas: BTreeMap<String, Series>,
    read_failed: bool,
    seen: Option<Instant>,
    codex_request: Option<Task<()>>,
    requested: bool,
    selected: Option<AccountView>,
    active_email: Option<String>,
    days: Option<usage_cache::Cached>,
    codex_error: Option<Error>,
    cache_error: bool,
    local_request: Option<Task<()>>,
    local_days: Option<Days>,
    local_error: bool,
    excluded: [bool; 2],
}

impl State {
    fn reset_range(&mut self) {
        self.pages_back = 0;
        self.hovered = None;
    }
    fn matches(&self) -> bool {
        let email = self
            .selected
            .as_ref()
            .map(|a| a.name.as_str())
            .filter(|s| s.contains('@'));
        match (email, &self.days) {
            (Some(owner), Some(cached)) => usage_cache::key(owner) == cached.key,
            _ => true,
        }
    }
}

impl SettingsWindow {
    pub(super) fn codex_detail(&mut self, account: &AccountView, cx: &mut Context<Self>) {
        self.trends.selected = Some(account.clone());
        self.show(Page::Trends(Source::Codex), cx);
    }
    pub(super) fn start_trends(&mut self, tab: Source, cx: &mut Context<Self>) {
        if tab != Source::Codex {
            self.trends.selected = None;
        }
        self.trends.reset_range();
        if tab == Source::Antigravity {
            self.trends.period = Period::Hour;
        } else if self.trends.period == Period::Hour {
            self.trends.period = Period::Day;
        }
        if !cx.global::<Runtime>().live {
            return;
        }
        if tab != Source::Antigravity && !self.trends.requested {
            self.load_codex(false, cx);
        }
        if tab == Source::Total && self.trends.local_days.is_none() && !self.trends.local_error {
            self.load_local(false, cx);
        }
        self.update_google_chart(cx);
    }

    fn load_codex(&mut self, sync: bool, cx: &mut Context<Self>) {
        if self.trends.codex_request.is_some() || !cx.global::<Runtime>().live {
            return;
        }
        self.trends.requested = true;
        self.trends.codex_error = None;
        let runtime = cx.global::<Runtime>().handle.clone();
        let work = runtime.spawn(async move {
            if !sync {
                match tokio::task::spawn_blocking(|| usage_cache::read(None)).await {
                    Ok(Ok(Some(cache))) => return Ok((cache, None, false)),
                    Ok(Ok(None)) => {}
                    _ => return Err(Error::Invalid),
                }
            }
            let report = codex_usage::fetch().await?;
            let at = chrono::Local::now().timestamp();
            let email = report.email.clone();
            let (cached, failed) =
                tokio::task::spawn_blocking(move || match usage_cache::save(&report, at) {
                    Ok(cache) => (cache, false),
                    Err(_) => (
                        usage_cache::Cached {
                            key: report
                                .email
                                .as_deref()
                                .map(usage_cache::key)
                                .unwrap_or_default(),
                            fetched: at,
                            days: report.days,
                        },
                        true,
                    ),
                })
                .await
                .map_err(|_| Error::Unavailable)?;
            Ok((cached, email, failed))
        });
        self.trends.codex_request = Some(cx.spawn(async move |this, cx| {
            let result = work.await.unwrap_or(Err(Error::Unavailable));
            let _ = this.update(cx, |this, cx| {
                let t = &mut this.trends;
                t.codex_request = None;
                match result {
                    Ok((cache, email, failed)) => {
                        if t.days.as_ref().is_some_and(|d| d.key != cache.key) {
                            t.reset_range();
                        }
                        t.active_email = email;
                        t.days = Some(cache);
                        t.cache_error = failed;
                    }
                    Err(e) => t.codex_error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    // Only a first sync or explicit sync reads local counters here. A completed
    // scheduled refresh publishes its updated aggregate via the SQLite cache.
    fn load_local(&mut self, sync: bool, cx: &mut Context<Self>) {
        if !cx.global::<Runtime>().live || self.trends.local_request.is_some() {
            return;
        }
        let enabled = crate::prefs::get(cx).track_antigravity;
        if !enabled {
            self.trends.local_days = None;
            return;
        }
        let job = cx.global::<Runtime>().handle.spawn_blocking(move || {
            if !sync && let Some(days) = agy_tokens::cached()? {
                return Ok(days);
            }
            agy_tokens::daily()
        });
        self.trends.local_request = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let t = &mut this.trends;
                t.local_request = None;
                if let Ok(Ok(days)) = result {
                    t.local_days = Some(days);
                    t.local_error = false;
                } else {
                    t.local_error = true;
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn update_google_chart(&mut self, cx: &mut Context<Self>) {
        let owner = self.store.read(cx).google.owner.clone();
        let revision = self.store.read(cx).google.changed;
        if !crate::prefs::get(cx).track_antigravity {
            self.trends.local_days = None;
            self.trends.local_request = None;
        }
        if self.trends.seen == revision && self.trends.name == owner {
            return;
        }
        if revision.is_some()
            && (self.trends.local_days.is_some() || self.page == Page::Trends(Source::Total))
        {
            self.load_local(false, cx);
        }
        let state = &mut self.trends;
        if state.name != owner {
            state.quotas.clear();
            state.metric.clear();
            state.name = owner;
            if self.page == Page::Trends(Source::Antigravity) {
                state.reset_range();
            }
        }
        state.seen = revision;
        state.query = None;
        let Some(owner) = state.name.clone() else {
            return;
        };
        let since = chrono::Local::now().timestamp() - 400 * 86400;
        let task = cx
            .global::<Runtime>()
            .handle
            .spawn_blocking(move || crate::quota_log::read(&owner, since).map(Series::quotas));
        state.query = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.trends;
                state.query = None;
                if let Ok(Ok(data)) = result {
                    state.read_failed = false;
                    state.quotas = data;
                    if !state.quotas.contains_key(&state.metric) {
                        state.metric = if state.quotas.contains_key("gemini-5h") {
                            "gemini-5h".into()
                        } else {
                            state.quotas.keys().next().cloned().unwrap_or_default()
                        };
                    }
                } else {
                    state.read_failed = true;
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn trends_page(&self, tab: Source, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx).clone();
        let state = &self.trends;
        let store = self.store.read(cx);
        let live = cx.global::<Runtime>().live;
        let enabled = crate::prefs::get(cx).track_antigravity;
        let google = tab == Source::Antigravity;
        let total = tab == Source::Total;
        let busy = if google {
            store.google.refreshing() || state.query.is_some()
        } else {
            state.codex_request.is_some() || (total && state.local_request.is_some())
        };
        let recording_off = self
            .host_settings
            .as_ref()
            .is_some_and(|s| s["quota_history_enabled"] == false);
        let subtitle = match tab {
            Source::Total => tr(
                "Stacked tokens by date and tool",
                "按日期汇总各工具的 Token 用量，悬停查看明细",
            ),
            Source::Codex => tr(
                "Daily tokens across devices, from your Codex account",
                "Codex 账号的跨设备每日 Token 用量",
            ),
            Source::Antigravity => tr(
                "Remaining quota recorded on this computer",
                "按刷新时间记录账号剩余额度，保存在本机",
            ),
        };
        let refresh = button_with_icon(
            "refresh-trends",
            IconName::RefreshCw,
            if busy {
                tr("Syncing…", "同步中…")
            } else if google {
                tr("Refresh", "刷新")
            } else {
                tr("Sync", "同步")
            },
            ButtonKind::Secondary,
            &p,
        )
        .when(!live || busy || (google && !enabled), |s| s.opacity(0.55))
        .on_click(cx.listener(move |this, _, _, cx| {
            if !live || busy {
                return;
            }
            if google {
                this.store.update(cx, |s, cx| s.sync_google(cx));
            } else {
                this.load_codex(true, cx);
                if total {
                    this.load_local(true, cx);
                }
            }
        }));
        let mut page = page_with(tr("Usage trends", "用量趋势"), subtitle, refresh, &p)
            .gap(px(if total { 12. } else { 17. }));
        let providers = segmented(
            "usage-source",
            &[
                (Source::Total, tr("Total", "总量")),
                (Source::Codex, "Codex"),
                (Source::Antigravity, "Antigravity"),
            ],
            &tab,
            &p,
            cx.listener(|this, value: &Source, _, cx| this.show(Page::Trends(*value), cx)),
        );
        let owner = if google {
            state.name.as_deref()
        } else if total {
            None
        } else {
            state
                .selected
                .as_ref()
                .map(|a| a.name.as_str())
                .or(state.active_email.as_deref())
        };
        let who = owner.map(|s| shown_name(s, cx)).unwrap_or_default();
        let mut tabs = div()
            .flex()
            .gap(px(12.))
            .items_center()
            .child(providers)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(p.text_sub)
                    .child(who),
            );
        if tab == Source::Codex
            && let Some(account) = state.selected.clone()
        {
            tabs = tabs.child(
                button(
                    "codex-quotas",
                    tr("Quota history", "额度历史"),
                    ButtonKind::Secondary,
                    &p,
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.quota_dialog(&account, window, cx)),
                ),
            );
        } else if !google && let Some(d) = &state.days {
            let stamp = local_time(d.fetched, "%m-%d %H:%M");
            tabs = tabs.child(label(
                &tr_format!("Codex synced {stamp}", "Codex 同步于 {stamp}"),
                12.,
                &p,
            ));
        }
        page = page.child(tabs);
        if !live {
            return page
                .child(note(
                    tr(
                        "Open the normal app to see account usage.",
                        "请正常启动应用以查看账号用量。",
                    ),
                    p.text_sub,
                ))
                .into_any_element();
        }
        if google && !enabled {
            return page
                .child(note(
                    tr(
                        "Connect Antigravity to start tracking balances.",
                        "绑定反重力后开始记录额度变化。",
                    ),
                    p.text_sub,
                ))
                .child(
                    div().flex().child(
                        button(
                            "track-google",
                            tr("Connect Antigravity", "绑定反重力"),
                            ButtonKind::Primary,
                            &p,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.connect(Some(antigravity::PROVIDER_ID), window, cx)
                        })),
                    ),
                )
                .into_any_element();
        }
        if !google && !state.matches() {
            return page.child(note(tr("This account differs from the last sync. Sign in to it in Codex and select Sync.",
                "所选账号与上次同步的账号不同，请先在 Codex 中切换到该账号，再点击同步。"),p.text_sub)).into_any_element();
        }
        let issue = if google {
            if recording_off {
                Some(tr(
                    "Recording is off. Turn on Record quota history in Tray settings.",
                    "已暂停记录。可在「托盘」开启「记录额度历史」。",
                ))
            } else if state.read_failed || store.google.write_failed {
                Some(tr(
                    "Could not access local quota history.",
                    "无法读写本地额度记录，请检查账号和磁盘空间。",
                ))
            } else {
                store.google.error().map(antigravity::error_text)
            }
        } else if state.cache_error {
            Some(tr(
                "Could not persist these totals. Check disk space and account identity.",
                "用量未能写入缓存，请检查磁盘空间和账号标识。",
            ))
        } else if total && state.local_error {
            Some(tr(
                "Unable to update local Antigravity tokens.",
                "无法更新本机反重力 Token 统计。",
            ))
        } else {
            state.codex_error.map(codex_error)
        };
        if let Some(text) = issue {
            page = page.child(note(text, p.error));
        }
        let empty = Days::default();
        let codex = state.days.as_ref().map(|d| &d.days).unwrap_or(&empty);
        let local = state
            .local_days
            .as_ref()
            .filter(|_| enabled)
            .unwrap_or(&empty);
        let assembled;
        let series = if google {
            state.quotas.get(&state.metric)
        } else {
            assembled = if total {
                Series::stacked(
                    if state.excluded[0] { &empty } else { codex },
                    if state.excluded[1] { &empty } else { local },
                )
            } else {
                Series::tokens(codex)
            };
            (!assembled.bins(Period::Day).is_empty()).then_some(&assembled)
        };
        if total {
            let legend =
                |idx: usize, text: &'static str, color: gpui_kit::Hsla, cx: &mut Context<Self>| {
                    div()
                        .id(("source-legend", idx))
                        .rounded(px(7.))
                        .px(px(6.))
                        .py(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(p.bg_weak))
                        .when(state.excluded[idx], |s| s.opacity(0.45))
                        .child(div().size(px(10.)).rounded(px(3.)).bg(color))
                        .child(label(text, 13., &p))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let excluded = &mut this.trends.excluded;
                            excluded[idx] = !excluded[idx];
                            if excluded[0] && excluded[1] {
                                excluded[1 - idx] = false;
                            }
                            this.trends.reset_range();
                            cx.notify();
                        }))
                };
            page = page.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(legend(
                        0,
                        tr("Codex · account", "Codex · 账号"),
                        p.primary,
                        cx,
                    ))
                    .child(legend(
                        1,
                        tr("Antigravity · this PC", "Antigravity · 本机"),
                        p.info,
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(label(
                        tr("Click a source to filter", "点击图例筛选"),
                        12.,
                        &p,
                    )),
            );
        }
        let Some(data) = series else {
            if issue.is_none() {
                page = page.child(note(
                    if busy {
                        tr("Loading usage…", "正在读取用量…")
                    } else if google {
                        tr(
                            "Waiting for the first refresh.",
                            "等待首次刷新成功后记录额度。",
                        )
                    } else {
                        tr(
                            "No records for the selected source. Choose another or sync.",
                            "当前来源没有记录，请切换图例或点击同步。",
                        )
                    },
                    p.text_sub,
                ));
            }
            return page.into_any_element();
        };
        let mut periods = vec![
            (Period::Day, tr("Day", "日")),
            (Period::Week, tr("Week", "周")),
            (Period::Month, tr("Month", "月")),
        ];
        if google {
            periods.insert(0, (Period::Hour, tr("24h", "24 小时")));
        }
        let frequency = segmented(
            "usage-period",
            &periods,
            &state.period,
            &p,
            cx.listener(|this, v: &Period, _, cx| {
                this.trends.period = *v;
                this.trends.reset_range();
                cx.notify();
            }),
        );
        let mut controls = div().flex().flex_wrap().items_center().gap(px(12.));
        if google {
            let mut choices = Vec::new();
            if let Some(report) = self.store.read(cx).google.report() {
                for bucket in &report.buckets {
                    if state.quotas.contains_key(&bucket.id) {
                        choices.push((bucket.id.clone(), antigravity::label(bucket)));
                    }
                }
            }
            for k in state.quotas.keys() {
                if !choices.iter().any(|(id, _)| id == k) {
                    choices.push((k.clone(), k.clone()));
                }
            }
            controls = controls.child(select(
                "usage-metric",
                choices,
                &state.metric,
                true,
                cx.listener(|this, id: &String, _, cx| {
                    this.trends.metric = id.clone();
                    this.trends.reset_range();
                    cx.notify();
                }),
            ));
        } else {
            let days = data.bins(Period::Day);
            let count = days.len();
            let first = days
                .keys()
                .next()
                .map(|k| Period::Day.label(*k, true))
                .unwrap_or_default();
            let last = days
                .keys()
                .next_back()
                .map(|k| Period::Day.label(*k, true))
                .unwrap_or_default();
            controls = controls.child(label(
                &format!(
                    "{first}  –  {last}   ·   {}",
                    tr_format!("{count} recorded days", "共 {count} 天有记录")
                ),
                13.,
                &p,
            ));
        }
        page = page.child(controls.child(div().flex_1()).child(frequency));
        let detail = if google {
            tr(
                "Each bar shows the last balance. A marker shows its low. Local history is kept for 400 days.",
                "柱高表示各时段最后一次记录的余额，标记表示最低值。空白表示未采集。记录在本机保留 400 天。",
            )
        } else if total {
            tr(
                "Codex includes all devices. Antigravity counts local input, cache reads and output by local date. Missing records are left blank.",
                "Codex 为跨设备账号用量。反重力按本机日期统计输入、缓存读取和输出，未采集的日期留空。",
            )
        } else {
            tr(
                "Saved on this PC. Sync to update. Weeks start on Monday. Token counts do not indicate charges.",
                "显示上次同步的账号缓存，点击「同步」更新。每周从周一开始，Token 数不能直接换算成费用。",
            )
        };
        page.child(self.chart(data, google, total, &p, cx))
            .child(note(detail, p.text_sub).text_size(px(12.)))
            .into_any_element()
    }

    fn chart(
        &self,
        series: &Series,
        google: bool,
        total: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &self.trends;
        let period = t.period;
        let bins = series.bins(period);
        let latest = bins
            .keys()
            .next_back()
            .copied()
            .unwrap_or_default()
            .max(period.current());
        let earliest = bins.keys().next().copied().unwrap_or(latest);
        let page = t.pages_back.min((latest - earliest) / period.width());
        let end = latest - page * period.width();
        let start = end - period.width() + 1;
        let values: Vec<&Bin> = bins.range(start..=end).map(|(_, b)| b).collect();
        let observations: usize = values.iter().map(|b| b.count).sum();
        let sum: u64 = values.iter().fold(0u64, |a, b| a.saturating_add(b.tokens));
        let peak = values.iter().map(|b| b.tokens).max().unwrap_or(0);
        let max = if google { 100. } else { ceiling(peak as f64) };
        let active = t
            .hovered
            .filter(|i| (start..=end).contains(i))
            .or_else(|| bins.range(start..=end).next_back().map(|(k, _)| *k));
        let color = if google { p.info } else { p.primary };
        let stat = |title: &str, value: String, accent: bool| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(label(title, 12., p))
                .child(
                    div()
                        .text_color(if accent {
                            color
                        } else if total && title == "Antigravity" {
                            p.info
                        } else {
                            p.text_strong
                        })
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(21.))
                        .child(if observations == 0 {
                            "—".to_string()
                        } else {
                            value
                        }),
                )
        };
        let stats = div()
            .flex()
            .gap(px(14.))
            .px(px(18.))
            .py(px(14.))
            .rounded(px(14.))
            .bg(p.bg_weak);
        let stats = if total {
            let by_source = |i: usize| {
                let values = values.iter().filter_map(|b| b.parts[i]);
                values
                    .reduce(u64::saturating_add)
                    .map(|n| short(n as f64))
                    .unwrap_or_else(|| "—".to_owned())
            };
            stats
                .child(stat(
                    tr("Total tokens", "合计 Token"),
                    short(sum as f64),
                    false,
                ))
                .child(stat("Codex", by_source(0), true))
                .child(stat("Antigravity", by_source(1), false))
        } else if google {
            let last = values.last().map_or(0., |b| b.last);
            let low = values.iter().map(|b| b.low).reduce(f64::min).unwrap_or(0.);
            stats
                .child(stat(tr("Last balance", "期末剩余"), pct(last), true))
                .child(stat(tr("Lowest balance", "最低剩余"), pct(low), false))
                .child(stat(
                    tr("Observations", "采集次数"),
                    commas(observations as u64),
                    false,
                ))
        } else {
            let high = match period {
                Period::Week => tr("Peak week", "单周最高"),
                Period::Month => tr("Peak month", "单月最高"),
                _ => tr("Peak day", "单日最高"),
            };
            stats
                .child(stat(
                    tr("Total tokens", "累计 Token"),
                    short(sum as f64),
                    true,
                ))
                .child(stat(
                    tr("Per reported day", "有记录日均值"),
                    short(sum as f64 / observations.max(1) as f64),
                    false,
                ))
                .child(stat(high, short(peak as f64), false))
        };
        let nav = |id: &'static str,
                   text: &'static str,
                   next: i64,
                   enabled: bool,
                   cx: &mut Context<Self>| {
            div()
                .id(id)
                .text_size(px(12.))
                .text_color(p.text_sub)
                .font_weight(FontWeight::MEDIUM)
                .px(px(9.))
                .py(px(5.))
                .rounded(px(7.))
                .border_1()
                .border_color(p.stroke_soft)
                .when(enabled, |s| {
                    s.cursor_pointer()
                        .hover(|s| s.bg(p.bg_weak))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.trends.pages_back = next;
                            this.trends.hovered = None;
                            cx.notify();
                        }))
                })
                .when(!enabled, |s| s.opacity(0.38))
                .child(text)
        };
        let dates = if period == Period::Hour {
            format!(
                "{}  –  {}",
                period.label(start, true),
                period.label(end, true)
            )
        } else {
            format!(
                "{}  –  {}",
                period
                    .label(start, true)
                    .split(" – ")
                    .next()
                    .unwrap_or_default(),
                period
                    .label(end, true)
                    .split(" – ")
                    .last()
                    .unwrap_or_default()
            )
        };
        let head = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex_1()
                    .text_color(p.text_strong)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(14.))
                    .child(dates),
            )
            .child(nav(
                "usage-previous",
                tr("Earlier", "上一段"),
                page + 1,
                start > earliest,
                cx,
            ))
            .child(nav(
                "usage-next",
                tr("Later", "下一段"),
                page - 1,
                page > 0,
                cx,
            ))
            .child(nav("usage-now", tr("Latest", "最新"), 0, page > 0, cx));
        let y = |x| if google { format!("{x:.0}%") } else { short(x) };
        let axis = div()
            .h(px(194.))
            .w(px(64.))
            .flex_none()
            .flex()
            .flex_col()
            .justify_between()
            .children(
                (0..=4)
                    .rev()
                    .map(|n| label(&y(max * n as f64 / 4.), 11., p)),
            );
        let mut field = div()
            .id("trend-plot")
            .flex_1()
            .relative()
            .h(px(180.))
            .flex()
            .items_end()
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over {
                    this.trends.hovered = None;
                    cx.notify()
                }
            }));
        for n in 0..=4 {
            field = field.child(
                div()
                    .absolute()
                    .bottom(relative(n as f32 / 4.))
                    .left_0()
                    .right_0()
                    .h(px(1.))
                    .bg(p.stroke_soft),
            );
        }
        let field = field.children((start..=end).enumerate().map(|(i, key)| {
            let selected = Some(key) == active;
            let slot = div()
                .id(("trend-bar", i))
                .flex_1()
                .h_full()
                .px(px(if period.width() > 20 { 3. } else { 7. }))
                .flex()
                .flex_col()
                .justify_end()
                .rounded(px(4.))
                .cursor_pointer()
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    if *over && this.trends.hovered != Some(key) {
                        this.trends.hovered = Some(key);
                        cx.notify();
                    }
                }))
                .when(selected, |s| s.bg(color.opacity(0.08)));
            let Some(b) = bins.get(&key) else { return slot };
            if total {
                let codex = b.parts[0].unwrap_or(0);
                let local = b.parts[1].unwrap_or(0);
                let opacity = if selected { 1. } else { 0.82 };
                let height = (b.tokens as f64 / max * 180.).max(1.5);
                // Tiny positive values still get a visible segment, never invent
                // usage for absent sources. Hover always reports the exact count.
                let blue = if local == 0 {
                    0.
                } else if codex == 0 {
                    height
                } else {
                    (local as f64 / max * 180.)
                        .max(1.)
                        .min((height - 1.).max(1.))
                };
                let green = if codex == 0 {
                    0.
                } else {
                    (height - blue).max(1.)
                };
                return slot
                    .when(b.tokens == 0, |s| s.child(div().h(px(1.)).bg(p.text_soft)))
                    .when(local > 0, |s| {
                        s.child(
                            div()
                                .flex_none()
                                .rounded_t(px(blue.min(3.) as f32))
                                .bg(p.info.opacity(opacity))
                                .h(px(blue as f32)),
                        )
                    })
                    .when(codex > 0, |s| {
                        s.child(
                            div()
                                .flex_none()
                                .when(local == 0, |s| s.rounded_t(px(3.)))
                                .bg(p.primary.opacity(opacity))
                                .h(px(green as f32)),
                        )
                    });
            }
            let value = if google { b.last } else { b.tokens as f64 };
            slot.child(
                div()
                    .rounded_t(px(4.))
                    .bg(color.opacity(if selected { 1. } else { 0.72 }))
                    .h(px(((value / max) * 180.).clamp(1.5, 180.) as f32)),
            )
            .when(google && b.high - b.low >= 0.01, |s| {
                s.child(
                    div()
                        .absolute()
                        .bottom(px((b.low * 1.8).min(178.) as f32))
                        .left(px(2.))
                        .right(px(2.))
                        .h(px(2.))
                        .rounded_full()
                        .bg(p.away),
                )
            })
        }));
        let axis_x = div().ml(px(64.)).flex().justify_between().children(
            (0..=4).map(|i| label(&period.label(start + i * (end - start) / 4, false), 11., p)),
        );
        let detail = match active {
            None => tr("No observations in this period", "此时间段没有记录").to_string(),
            Some(k) => {
                let date = period.label(k, true);
                match bins.get(&k) {
                    None => format!("{date}    ·    {}", tr("No record", "无记录")),
                    Some(b) if total => {
                        let amount =
                            |i: usize| b.parts[i].map(commas).unwrap_or_else(|| "—".to_owned());
                        format!(
                            "{date}   ·   {} {}   ·   Codex {}   ·   Antigravity {}",
                            tr("Total", "合计"),
                            commas(b.tokens),
                            amount(0),
                            amount(1)
                        )
                    }
                    Some(b) if google => {
                        let at = local_time(b.at, "%m-%d %H:%M");
                        let mut v = tr_format!(
                            "Last {at}   ·   {} left   ·   Range {} – {}   ·   {} samples",
                            "最近采集 {at}   ·   剩余 {}   ·   范围 {} – {}   ·   {} 次采集",
                            pct(b.last),
                            pct(b.low),
                            pct(b.high),
                            b.count
                        );
                        if let Some(reset) = b.reset {
                            v.push_str(&tr_format!(
                                "   ·   Reset {}",
                                "   ·   重置 {}",
                                local_time(reset, "%m-%d %H:%M")
                            ));
                        }
                        v
                    }
                    Some(b) => format!(
                        "{date}    ·    {} Tokens    ·    {}",
                        commas(b.tokens),
                        tr_format!("{} reported day(s)", "{} 天有记录", b.count)
                    ),
                }
            }
        };
        div().flex().flex_col().gap(px(16.)).child(stats).child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .p(px(18.))
                .border_1()
                .border_color(p.stroke_soft)
                .rounded(px(16.))
                .child(head)
                .child(div().flex().items_center().child(axis).child(field))
                .child(axis_x)
                .child(
                    div()
                        .mt(px(2.))
                        .pt(px(12.))
                        .border_t_1()
                        .border_color(p.stroke_soft)
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().size(px(8.)).rounded_full().bg(color))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(p.text_strong)
                                .child(detail),
                        ),
                ),
        )
    }
}

fn label(text: &str, size: f32, p: &Palette) -> Div {
    div()
        .text_size(px(size))
        .text_color(p.text_sub)
        .child(text.to_owned())
}

fn ceiling(value: f64) -> f64 {
    if value <= 0. {
        return 4.;
    }
    let factor = 10f64.powf((value / 4.).log10().floor());
    (value / (4. * factor)).ceil() * 4. * factor
}

fn commas(n: u64) -> String {
    let text = n.to_string();
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (text.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn short(value: f64) -> String {
    let units: &[(f64, &str)] = if zh() {
        &[(1e8, "亿"), (1e4, "万")]
    } else {
        &[(1e9, "B"), (1e6, "M"), (1e3, "K")]
    };
    for &(factor, unit) in units {
        if value >= factor {
            let v = format!("{:.2}", value / factor);
            return format!("{}{}", v.trim_end_matches('0').trim_end_matches('.'), unit);
        }
    }
    format!("{value:.0}")
}

fn pct(n: f64) -> String {
    format!("{n:.1}%")
}

fn codex_error(error: Error) -> &'static str {
    match error {
        Error::Missing => tr(
            "Install the official Codex app for Windows to view usage.",
            "请先安装 Windows 版官方 Codex 应用。",
        ),
        Error::SignedOut => tr(
            "Sign in to the Codex app with ChatGPT, then refresh.",
            "请先在 Codex 中使用 ChatGPT 账号登录，再点击刷新。",
        ),
        Error::Unsupported => tr(
            "Update Codex and use a ChatGPT account. API key sign-in cannot read this history.",
            "请更新 Codex 并使用 ChatGPT 账号登录。API 密钥不支持此历史查询。",
        ),
        Error::Empty => tr(
            "Codex returned no daily usage for this account.",
            "Codex 暂未返回此账号的每日用量。",
        ),
        Error::Timeout => tr(
            "The Codex request timed out. Please refresh.",
            "Codex 查询超时，请点击刷新。",
        ),
        Error::Invalid | Error::Unavailable => tr(
            "Could not read account usage. Check your Codex sign-in and network, then refresh.",
            "未能读取账号用量，请检查 Codex 登录状态和网络后刷新。",
        ),
    }
}
