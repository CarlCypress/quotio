//! Quota history for one account, from the Wonder artboard "Quota history": pick a
//! limit and a range, then read how much was left over time and when it reset.
use crate::i18n::{tr, tr_format};
use std::sync::Arc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use serde_json::Value;
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

use super::widgets::{segmented, select};
use crate::host::{HostClient, Method};
use crate::model::{AccountView, Pace, ago_phrase, compact_reset, tone, weekday_time};
use crate::prefs::{self, QuotaDisplay};
use crate::theme::{Palette, palette};
use crate::ui::{ButtonKind, button, dialog_footer, note, provider_logo, shown_name, tone_color};

#[derive(Clone, Copy, PartialEq)]
enum Range {
    Day,
    Week,
    Month,
}

impl Range {
    fn path(self) -> &'static str {
        match self {
            Range::Day => "24h",
            Range::Week => "7d",
            Range::Month => "30d",
        }
    }
}

enum Load<T> {
    Loading,
    Failed(String),
    Ready(T),
}

pub struct QuotaHistory {
    host: Arc<dyn HostClient>,
    offset: UtcOffset,
    account_id: String,
    provider_id: String,
    title: String,
    /// `GET /v2/accounts/{id}/quota-history`.
    catalog: Load<Value>,
    /// Limits with a percentage, as (id, label).
    metrics: Vec<(String, String)>,
    metric: Option<String>,
    range: Range,
    chart: Load<Value>,
    /// Bin under the pointer, by index in the chart's `bins`.
    hovered: Option<usize>,
    /// Pace of each limit when the dialog opened, by metric id.
    paces: Vec<(String, Pace)>,
}

impl QuotaHistory {
    pub fn new(
        host: Arc<dyn HostClient>,
        offset: UtcOffset,
        account: &AccountView,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = format!(
            "{} · {}",
            crate::providers::display_name(&account.provider_id),
            shown_name(&account.name, cx)
        );
        let this = Self {
            host,
            offset,
            account_id: account.id.clone(),
            provider_id: account.provider_id.clone(),
            title,
            catalog: Load::Loading,
            metrics: Vec::new(),
            metric: None,
            range: Range::Day,
            chart: Load::Loading,
            hovered: None,
            paces: account
                .metrics
                .iter()
                .filter_map(|m| Some((m.id.clone(), m.pace?)))
                .collect(),
        };
        this.load_catalog(cx);
        this
    }

    fn base(&self) -> String {
        format!("/v2/accounts/{}/quota-history", self.account_id)
    }

    fn load_catalog(&self, cx: &mut Context<Self>) {
        let request = self.host.call(Method::GET, self.base(), None);
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(catalog) => {
                        this.metrics = catalog["metrics"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|m| m["has_percentage"] == true)
                            .filter_map(|m| Some((m["id"].as_str()?.to_owned(), metric_label(m))))
                            .collect();
                        // Start with the first limit the provider still reports.
                        this.metric = catalog["metrics"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|m| m["has_percentage"] == true)
                            .find(|m| m["current"] == true)
                            .and_then(|m| m["id"].as_str())
                            .map(str::to_owned)
                            .or_else(|| this.metrics.first().map(|(id, _)| id.clone()));
                        this.catalog = Load::Ready(catalog);
                        this.load_chart(cx);
                    }
                    Err(error) => this.catalog = Load::Failed(format!("{error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_chart(&mut self, cx: &mut Context<Self>) {
        let Some(metric) = &self.metric else {
            return;
        };
        self.chart = Load::Loading;
        self.hovered = None;
        let (metric, range) = (metric.clone(), self.range);
        let path = format!("{}/{metric}/{}", self.base(), range.path());
        let host = self.host.clone();
        cx.spawn(async move |this, cx| {
            // Events come oldest first, 128 to a page; the sheet shows the newest.
            let result = async {
                let mut chart = host.call(Method::GET, path.clone(), None).await?;
                while let Some(cursor) = chart["next_cursor"].as_str().map(str::to_owned) {
                    let page = host
                        .call(Method::GET, format!("{path}/events/{cursor}"), None)
                        .await?;
                    if let (Some(events), Some(more)) =
                        (chart["events"].as_array_mut(), page["events"].as_array())
                    {
                        events.extend(more.iter().cloned());
                    }
                    chart["next_cursor"] = page["next_cursor"].clone();
                }
                anyhow::Ok(chart)
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                // Ignore answers for a limit or range the user has moved away from.
                if this.metric.as_deref() != Some(metric.as_str()) || this.range != range {
                    return;
                }
                this.chart = match result {
                    Ok(chart) => Load::Ready(chart),
                    Err(error) => Load::Failed(format!("{error:#}")),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn local(&self, at: OffsetDateTime) -> OffsetDateTime {
        at.to_offset(self.offset)
    }

    fn body(&self, used: bool, p: &Palette, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let catalog = match &self.catalog {
            Load::Loading => return centered(tr("Loading history…", "正在加载历史记录…"), p),
            Load::Failed(error) => {
                return centered(
                    tr_format!(
                        "Couldn’t load history: {error}.",
                        "无法加载历史记录（{error}）。"
                    ),
                    p,
                );
            }
            Load::Ready(catalog) => catalog,
        };
        if let Some(error) = catalog["recording_error"].as_str() {
            return centered(
                tr_format!(
                    "Quota history can’t be recorded: {error}.",
                    "无法记录额度历史（{error}）。"
                ),
                p,
            );
        }
        if self.metrics.is_empty() {
            return centered(
                if catalog["recording_enabled"] == true {
                    tr(
                        "No history yet. Quotio records quota each time it refreshes.",
                        "暂无历史记录。Quotio 会在每次刷新时记录额度。",
                    )
                } else {
                    if cfg!(target_os = "macos") {
                        tr(
                            "Quota history is off. Turn it on in Menu Bar settings.",
                            "额度历史已关闭，请在“菜单栏”设置中开启。",
                        )
                    } else {
                        tr(
                            "Quota history is off. Turn it on in Tray settings.",
                            "额度历史已关闭，请在“托盘”设置中开启。",
                        )
                    }
                },
                p,
            );
        }

        let controls = div()
            .flex()
            .items_center()
            .justify_between()
            .child(select(
                "history-metric",
                self.metrics.clone(),
                self.metric.as_ref().unwrap_or(&String::new()),
                true,
                cx.listener(|this, metric: &String, _, cx| {
                    this.metric = Some(metric.clone());
                    this.load_chart(cx);
                }),
            ))
            .child(segmented(
                "history-range",
                &[
                    (Range::Day, tr("24 hours", "24 小时")),
                    (Range::Week, tr("7 days", "7 天")),
                    (Range::Month, tr("30 days", "30 天")),
                ],
                &self.range,
                p,
                cx.listener(|this, range: &Range, _, cx| {
                    this.range = *range;
                    this.load_chart(cx);
                }),
            ));

        let content = match &self.chart {
            Load::Loading => centered(tr("Loading history…", "正在加载历史记录…"), p),
            Load::Failed(error) => centered(
                tr_format!(
                    "Couldn’t load history: {error}.",
                    "无法加载历史记录（{error}）。"
                ),
                p,
            ),
            Load::Ready(chart) => div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(self.summary(chart, used, p))
                .child(self.plot(chart, used, p, cx))
                .child(self.events(chart, p))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(controls)
            .child(content)
            .into_any_element()
    }

    /// Headline, last update, expected reset and the lowest value in the range.
    fn summary(&self, chart: &Value, used: bool, p: &Palette) -> impl IntoElement {
        let latest = &chart["latest"];
        let remaining = latest["quota"]["remaining_percent"].as_f64();
        let headline = remaining.map_or_else(
            || "—".to_owned(),
            |r| format!("{:.0}%", if used { 100. - r } else { r }),
        );
        let now = OffsetDateTime::now_utc();
        let updated = date(&latest["fetched_at"]).map_or_else(
            || tr("Not observed yet", "暂无记录").to_owned(),
            |at| tr_format!("Updated {}", "{}更新", ago_phrase(now - at)),
        );
        let reset = date(&latest["resets_at"])
            .map(|at| compact_reset(at, now, self.offset))
            .or_else(|| latest["reset_description"].as_str().map(str::to_owned))
            .unwrap_or_else(|| tr("Unknown", "未知").to_owned());
        let lowest = chart["lowest_remaining_percent"].as_f64();
        let (extreme_label, extreme) = if used {
            (tr("Highest used", "最高用量"), lowest.map(|l| 100. - l))
        } else {
            (tr("Lowest observed", "最低余量"), lowest)
        };
        let pace = self
            .paces
            .iter()
            .find(|(id, _)| Some(id) == self.metric.as_ref())
            .map(|(_, pace)| *pace)
            .filter(|pace| pace.remaining > 0.);
        let rate = pace.map(|pace| {
            if pace.used_per_day > 0. {
                format!(
                    "{} {}",
                    if used { "↗" } else { "↘" },
                    pace.rate(pace.used_per_day)
                )
            } else {
                tr(
                    "Not enough use yet to estimate a rate.",
                    "当前用量不足以估算消耗速度。",
                )
                .to_owned()
            }
        });
        let stat = |label: &str, value: String, color: gpui_kit::Hsla, caption: Option<String>| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w(px(120.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.text_sub)
                        .child(label.to_owned()),
                )
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(value),
                )
                .children(caption.map(|caption| {
                    div()
                        .text_size(px(11.))
                        .text_color(p.text_soft)
                        .child(caption)
                }))
        };
        // With a known window, the forecast says more than the lowest value seen.
        let last = match pace {
            Some(pace) => match pace.projected_empty {
                Some(empty) => stat(
                    tr("Forecast", "预测"),
                    tr_format!(
                        "Runs out {}",
                        "预计{}用完",
                        weekday_time(empty, self.offset)
                    ),
                    if pace.behind { p.away } else { p.primary },
                    Some(tr_format!(
                        "Resets {}",
                        "{}重置",
                        weekday_time(pace.resets_at, self.offset)
                    )),
                ),
                None => stat(
                    tr("Forecast", "预测"),
                    tr("Lasts until reset", "可用至重置").to_owned(),
                    p.primary,
                    Some(tr_format!(
                        "About {:.0}% left at reset.",
                        "重置时预计还剩 {:.0}%。",
                        pace.remaining_at_reset(now).max(1.)
                    )),
                ),
            },
            None => stat(
                extreme_label,
                extreme.map_or_else(|| "—".to_owned(), |v| format!("{v:.0}%")),
                p.text_strong,
                None,
            ),
        };
        div()
            .flex()
            .items_end()
            .gap(px(32.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.text_sub)
                            .child(if used {
                                tr("Quota used", "已用额度")
                            } else {
                                tr("Quota remaining", "剩余额度")
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(40.))
                            .line_height(px(44.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(remaining.map_or(p.text_strong, |r| tone_color(tone(r), p)))
                            .child(headline),
                    )
                    .children(rate.map(|rate| {
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_strong)
                            .child(rate)
                    }))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.text_soft)
                            .child(updated),
                    ),
            )
            .child(stat(
                tr("Expected reset", "预计重置"),
                reset,
                p.text_strong,
                None,
            ))
            .child(last)
    }

    /// One bar per observed bin, placed by time; stretches nobody observed stay empty.
    fn plot(
        &self,
        chart: &Value,
        used: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (Some(start), Some(end)) = (date(&chart["start_at"]), date(&chart["end_at"])) else {
            return div().into_any_element();
        };
        let span = (end - start).as_seconds_f64().max(1.);
        let bin = chart["bin_seconds"].as_f64().unwrap_or(span / 360.).max(1.);
        let slots = ((span / bin).round() as usize).clamp(1, 1000);
        let bins: Vec<&Value> = chart["bins"].as_array().into_iter().flatten().collect();
        let mut by_slot: Vec<Option<usize>> = vec![None; slots];
        for (i, b) in bins.iter().enumerate() {
            if let Some(at) = date(&b["start_at"]) {
                let slot = ((at - start).as_seconds_f64() / bin).round() as usize;
                if let Some(cell) = by_slot.get_mut(slot.min(slots - 1)) {
                    *cell = Some(i);
                }
            }
        }
        let reset_slots: Vec<usize> = chart["events"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["kind"] == "reset_inferred")
            .filter_map(|e| date(&e["to_at"]))
            .map(|at| (((at - start).as_seconds_f64() / bin) as usize).min(slots - 1))
            .collect();

        let bars = div()
            .id("history-bars")
            .flex_1()
            .h(px(180.))
            .flex()
            .items_end()
            .border_b_1()
            .border_color(p.stroke_soft)
            .on_hover(cx.listener(|this, hovering: &bool, _, cx| {
                if !hovering {
                    this.hovered = None;
                    cx.notify();
                }
            }))
            .children(by_slot.iter().enumerate().map(|(slot, index)| {
                let column = div()
                    .id(("history-slot", slot))
                    .flex_1()
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .when(reset_slots.contains(&slot), |s| {
                        s.bg(p.text_soft.opacity(0.3))
                    });
                let Some(index) = *index else {
                    return column;
                };
                let remaining = bins[index]["latest"]["quota"]["remaining_percent"].as_f64();
                let Some(remaining) = remaining else {
                    return column;
                };
                let shown = if used { 100. - remaining } else { remaining };
                let hovered = self.hovered == Some(index);
                column
                    .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                        if *hovering && this.hovered != Some(index) {
                            this.hovered = Some(index);
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .h(relative((shown / 100.).clamp(0.01, 1.) as f32))
                            .bg(tone_color(tone(remaining), p))
                            .when(!hovered && self.hovered.is_some(), |s| s.opacity(0.5)),
                    )
            }));
        let y_axis = div()
            .h(px(180.))
            .w(px(36.))
            .flex()
            .flex_col()
            .justify_between()
            .text_size(px(11.))
            .text_color(p.text_soft)
            .child("100%")
            .child("50%")
            .child("0%");
        let tick = |at: OffsetDateTime| {
            let local = self.local(at);
            if self.range == Range::Day {
                format!("{:02}:{:02}", local.hour(), local.minute())
            } else {
                crate::i18n::month_day(local)
            }
        };
        let x_axis = div()
            .ml(px(36.))
            .flex()
            .justify_between()
            .text_size(px(11.))
            .text_color(p.text_soft)
            .child(tick(start))
            .child(tick(start + (end - start) / 2))
            .child(tr("Now", "现在"));
        let detail = match self.hovered.and_then(|i| bins.get(i)) {
            Some(b) => {
                let when = date(&b["last_observed_at"])
                    .map(|at| self.when(at))
                    .unwrap_or_default();
                let remaining = b["latest"]["quota"]["remaining_percent"].as_f64();
                let value = remaining.map_or_else(String::new, |r| {
                    if used {
                        tr_format!("{:.0}% used", "已用 {:.0}%", 100. - r)
                    } else {
                        tr_format!("{r:.0}% left", "剩余 {r:.0}%")
                    }
                });
                let samples = b["sample_count"].as_u64().unwrap_or(0);
                let checks = if samples == 1 {
                    tr("check", "次检查")
                } else {
                    tr("checks", "次检查")
                };
                format!("{when} · {value} · {samples} {checks}")
            }
            None => tr(
                "Point at a bar to see when it was observed.",
                "将鼠标悬停在柱形条上以查看记录时间。",
            )
            .to_owned(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(p.stroke_soft)
            .child(div().flex().gap(px(4.)).child(y_axis).child(bars))
            .child(x_axis)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.text_sub)
                            .child(detail),
                    )
                    .child(legend(p)),
            )
            .into_any_element()
    }

    fn events(&self, chart: &Value, p: &Palette) -> impl IntoElement {
        let events: Vec<&Value> = chart["events"].as_array().into_iter().flatten().collect();
        let row = |event: &Value| {
            let kind = match event["kind"].as_str().unwrap_or_default() {
                "reset_inferred" => tr("Quota reset", "额度已重置"),
                "quota_increased" => tr("Quota went up", "额度已增加"),
                "basis_changed" => tr("Plan or limit changed", "套餐或上限已变更"),
                "clock_changed" => tr("Clock changed", "系统时间已变更"),
                other => other,
            }
            .to_owned();
            let percent = |key: &str| {
                event[key]
                    .as_f64()
                    .map_or_else(|| "—".to_owned(), |v| format!("{v:.0}%"))
            };
            let when = date(&event["to_at"])
                .map(|at| self.when(at))
                .unwrap_or_default();
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(6.))
                .text_size(px(12.))
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_strong)
                        .child(kind),
                )
                .child(div().text_color(p.text_sub).child(tr_format!(
                    "{} → {} left",
                    "剩余 {} → {}",
                    percent("before_remaining_percent"),
                    percent("after_remaining_percent")
                )))
                .child(div().w(px(110.)).text_color(p.text_soft).child(when))
        };
        // Newest first; the sheet shows the latest few.
        const SHOWN: usize = 4;
        let more = events.len().saturating_sub(SHOWN);
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_strong)
                    .child(tr("Events in this range", "此时段内的事件")),
            )
            .when(events.is_empty(), |s| {
                s.child(
                    note(
                        tr(
                            "No resets or other changes in this range.",
                            "此时段内没有重置或其他变化。",
                        ),
                        p.text_sub,
                    )
                    .pt(px(6.)),
                )
            })
            .children(events.iter().rev().take(SHOWN).map(|e| row(e)))
            .when(more > 0, |s| {
                s.child(note(
                    tr_format!("And {more} earlier.", "更早还有 {more} 项。"),
                    p.text_soft,
                ))
            })
    }

    /// `Oct 17 04:52` in local time.
    fn when(&self, at: OffsetDateTime) -> String {
        let local = self.local(at);
        format!(
            "{} {:02}:{:02}",
            crate::i18n::month_day(local),
            local.hour(),
            local.minute()
        )
    }
}

impl Render for QuotaHistory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let used = prefs::get(cx).quota_display == QuotaDisplay::Used;
        let header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(provider_logo(&self.provider_id, 32., None, &p))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_strong)
                            .child(tr("Quota history", "额度历史")),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(p.text_sub)
                            .child(self.title.clone()),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(header)
            .child(self.body(used, &p, cx))
            .child(
                dialog_footer().child(
                    button("done", tr("Done", "完成"), ButtonKind::Primary, &p)
                        .on_click(|_, window, cx: &mut App| window.close_dialog(cx)),
                ),
            )
    }
}

/// `Standard · 5 hours` when the provider groups its limits.
fn metric_label(metric: &Value) -> String {
    let name = metric["display_name"].as_str().unwrap_or_default();
    match metric["group"]
        .as_str()
        .filter(|g| !g.is_empty() && *g != name)
    {
        Some(group) => format!("{group} · {}", crate::i18n::metric_label(name)),
        None => crate::i18n::metric_label(name).to_owned(),
    }
}

fn date(value: &Value) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()
}

fn centered(text: impl Into<SharedString>, p: &Palette) -> gpui_kit::AnyElement {
    div()
        .h(px(200.))
        .flex()
        .items_center()
        .justify_center()
        .child(note(text, p.text_sub))
        .into_any_element()
}

fn legend(p: &Palette) -> impl IntoElement {
    let item = |swatch: gpui_kit::Div, label: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(swatch.size(px(8.)).rounded(px(2.)))
            .child(label)
    };
    div()
        .flex_none()
        .flex()
        .gap(px(12.))
        .text_size(px(11.))
        .text_color(p.text_sub)
        .child(item(div().bg(p.primary), tr("Observed", "已记录")))
        .child(item(
            div().border_1().border_color(p.stroke_soft),
            tr("Not observed", "无记录"),
        ))
        .child(item(
            div().bg(p.text_soft.opacity(0.3)),
            tr("Reset", "重置"),
        ))
}
