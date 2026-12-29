//! Menu Bar page, from the Sheet frame "Page - Quotio Settings Menu Bar". Trays on
//! Windows and Linux show only an icon, so there the page is called Tray and the rows
//! about text next to the icon, stacking, item count and the preview are left out.
use crate::i18n::{tr, tr_format};
use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, Window, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _, px, relative, rgb, rgba,
};
use serde_json::json;

use super::widgets::{page, row, row_with, rows, section, segmented, this_computer, toggle};
use super::{Page, SettingsWindow};
use crate::host::Method;
use crate::prefs::{
    self, MenuBar, ModelAggregation, QuotaDisplay, QuotaStyle, TotalUsage, TrayIcon,
};
use crate::theme::{Palette, palette};
use crate::ui::{ButtonKind, button, dialog_footer, icon, note, tone_color};

const MAC: bool = cfg!(target_os = "macos");

impl SettingsWindow {
    pub(super) fn menu_bar_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx).clone();
        let prefs = prefs::get(cx).clone();
        let menu_bar = &prefs.menu_bar;

        let color = row(
            tr("Color", "颜色"),
            (!MAC).then(|| {
                tr(
                    "The ring shows the lowest quota left across your accounts.",
                    "圆环显示所有账号中的最低剩余额度。",
                )
                .into()
            }),
            segmented(
                "tray-color",
                &[
                    (TrayIcon::Colored, tr("Colored", "彩色")),
                    (TrayIcon::Monochrome, tr("Monochrome", "单色")),
                ],
                &prefs.tray_icon,
                &p,
                cx.listener(|this, choice: &TrayIcon, _, cx| {
                    let choice = *choice;
                    prefs::update(cx, |prefs| prefs.tray_icon = choice);
                    this.redraw_quota(cx);
                }),
            ),
            &p,
        );

        let tray = if MAC {
            let mut items = vec![row(
                tr("Show menu bar icon", "显示菜单栏图标"),
                None,
                toggle(
                    "show-icon",
                    menu_bar.show_icon,
                    true,
                    &p,
                    cx.listener(|this, on: &bool, _, cx| {
                        let on = *on;
                        prefs::update(cx, |prefs| {
                            prefs.menu_bar.show_icon = on;
                            // Without either icon there would be no way back into Quotio.
                            if !on {
                                prefs.menu_bar.show_in_dock = true;
                            }
                        });
                        this.redraw_quota(cx);
                    }),
                ),
                &p,
            )];
            if menu_bar.show_icon {
                items.push(row(
                    tr("Show quota next to the icon", "在图标旁显示额度"),
                    Some(
                        tr(
                            "Pinned accounts show their percentage in the menu bar.",
                            "置顶账号的额度百分比会显示在菜单栏中。",
                        )
                        .into(),
                    ),
                    toggle(
                        "show-quota",
                        menu_bar.show_quota,
                        true,
                        &p,
                        cx.listener(|this, on: &bool, _, cx| {
                            let on = *on;
                            prefs::update(cx, |prefs| prefs.menu_bar.show_quota = on);
                            this.redraw_quota(cx);
                        }),
                    ),
                    &p,
                ));
            }
            if menu_bar.show_icon && menu_bar.show_quota {
                let stack = row(
                    tr("Stack paired metrics", "叠放成对的指标"),
                    Some(
                        tr(
                            "Session and weekly share one compact item.",
                            "会话额度和每周额度显示在同一项中。",
                        )
                        .into(),
                    ),
                    toggle(
                        "stack-paired",
                        menu_bar.stack_paired,
                        true,
                        &p,
                        cx.listener(|this, on: &bool, _, cx| {
                            let on = *on;
                            prefs::update(cx, |prefs| prefs.menu_bar.stack_paired = on);
                            this.redraw_quota(cx);
                        }),
                    ),
                    &p,
                );
                let count = row(
                    tr("Accounts in menu bar", "菜单栏账号数"),
                    Some(tr("Up to 10.", "最多 10 个。").into()),
                    self.stepper(menu_bar.max_items.clamp(1, 10), &p, cx),
                    &p,
                );
                items.extend(
                    [stack, count, color]
                        .map(|item| div().pl(px(16.)).child(item).into_any_element()),
                );
            }
            section(
                tr("Menu bar", "菜单栏"),
                tr(
                    "If the icon is hidden, Quotio stays in the Dock.",
                    "隐藏图标后，Quotio 仍会显示在程序坞中。",
                ),
                rows(items, &p),
                &p,
            )
        } else {
            section(
                tr("Tray icon", "托盘图标"),
                tr(
                    "Click the icon to open quota; right-click for more.",
                    "点击图标查看额度，右键点击查看更多选项。",
                ),
                rows([color], &p),
                &p,
            )
        };

        let recording = self
            .host_settings
            .as_ref()
            .and_then(|s| s["quota_history_enabled"].as_bool());
        let record = row_with(
            tr("Record quota history", "记录额度历史"),
            Some(recording_status(recording, &p)),
            toggle(
                "record-history",
                recording.unwrap_or(false),
                recording.is_some(),
                &p,
                cx.listener(|this, on: &bool, window, cx| {
                    this.patch_settings(json!({ "quota_history_enabled": on }), window, cx)
                }),
            ),
            &p,
        );

        let clear = row(
            tr("Clear all history", "清除全部历史记录"),
            Some(
                tr(
                    "Accounts, sign-ins and current quota are kept.",
                    "账号、登录信息和当前额度将保留。",
                )
                .into(),
            ),
            div()
                .id("clear-history")
                .h(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(12.))
                .rounded(px(10.))
                .bg(p.bg_white)
                .border_1()
                .border_color(p.stroke_soft)
                .shadow_sm()
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.error)
                .child(icon(IconName::Trash, 15., p.error))
                .child(tr("Clear…", "清除…"))
                .on_click(
                    cx.listener(|this, _, window, cx| this.confirm_clear_history(window, cx)),
                ),
            &p,
        );

        let display = div()
            .flex()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex_1()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_strong)
                    .child(tr("Show percentages as", "百分比显示")),
            )
            .child(segmented(
                "quota-display",
                &[
                    (QuotaDisplay::Remaining, tr("Remaining", "剩余")),
                    (QuotaDisplay::Used, tr("Used", "已用")),
                ],
                &prefs.quota_display,
                &p,
                cx.listener(|this, choice: &QuotaDisplay, _, cx| {
                    let choice = *choice;
                    prefs::update(cx, |prefs| prefs.quota_display = choice);
                    this.redraw_quota(cx);
                }),
            ));

        let total = row(
            tr("Total usage", "总用量"),
            None,
            segmented(
                "total-usage",
                &[
                    (TotalUsage::SessionOnly, tr("Session only", "仅会话额度")),
                    (
                        TotalUsage::Combined,
                        tr("Session + extra", "会话和额外额度"),
                    ),
                ],
                &prefs.total_usage,
                &p,
                cx.listener(|this, choice: &TotalUsage, _, cx| {
                    let choice = *choice;
                    prefs::update(cx, |prefs| prefs.total_usage = choice);
                    this.redraw_quota(cx);
                }),
            ),
            &p,
        );
        let per_model = row(
            tr("Per-model limits", "各模型限额"),
            None,
            segmented(
                "model-aggregation",
                &[
                    (ModelAggregation::Lowest, tr("Lowest", "最低值")),
                    (ModelAggregation::Average, tr("Average", "平均值")),
                ],
                &prefs.model_aggregation,
                &p,
                cx.listener(|this, choice: &ModelAggregation, _, cx| {
                    let choice = *choice;
                    prefs::update(cx, |prefs| prefs.model_aggregation = choice);
                    this.redraw_quota(cx);
                }),
            ),
            &p,
        );

        let preview = (MAC && menu_bar.show_icon && menu_bar.show_quota)
            .then(|| self.preview(&prefs, &p, cx));

        page(
            Page::MenuBar.title(),
            if MAC {
                tr("What sits in the menu bar, and how quota is shown everywhere in Quotio.", "设置菜单栏内容和 Quotio 的额度显示方式。")
            } else {
                tr("How the tray icon looks, and how quota is shown everywhere in Quotio.", "设置托盘图标样式和 Quotio 的额度显示方式。")
            },
            &p,
        )
        .child(tray)
        .child(section(
            tr("Quota history", "额度历史"),
            tr_format!("Recorded on {} while Quotio runs. Recording doesn’t change how often quota refreshes.", "Quotio 运行期间，记录保存在{}上。记录历史不会改变额度刷新频率。",
                this_computer()
            ),
            rows([record, clear], &p),
            &p,
        ))
        .children(preview)
        .child(section(
            tr("Quota display", "额度显示"),
            if MAC {
                tr("Applies to the menu, the Accounts page and notifications.", "应用于菜单、账号页和通知。")
            } else {
                tr("Applies to the tray, its popup and the Accounts page.", "应用于托盘、托盘弹窗和账号页。")
            },
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(display)
                .child(self.style_options(prefs.quota_style, &p, cx)),
            &p,
        ))
        .child(
            section(
                tr("Usage calculation", "用量计算"),
                tr("How an account’s overall number is worked out when it has several limits.", "当账号包含多个额度上限时，设置总用量的计算方式。"),
                rows([total, per_model], &p),
                &p,
            )
            .border_b_0(),
        )
        .into_any_element()
    }

    /// Percentages and the tray icon follow these preferences; rebuild them.
    pub(super) fn redraw_quota(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.rebuild(cx));
        cx.notify();
    }

    /// −, the number of accounts, + in one 36 px box.
    fn stepper(&self, value: u8, p: &Palette, cx: &mut Context<Self>) -> Div {
        let step = |id: &'static str, glyph: IconName, to: u8, enabled: bool| {
            div()
                .id(id)
                .w(px(36.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .map(|s| {
                    if enabled {
                        s.cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.set_max_items(to, window, cx)
                            }))
                    } else {
                        s.opacity(0.4).cursor_not_allowed()
                    }
                })
                .child(icon(glyph, 16., p.text_sub))
        };
        div()
            .h(px(36.))
            .flex()
            .items_center()
            .rounded(px(10.))
            .bg(p.bg_white)
            .border_1()
            .border_color(p.stroke_soft)
            .shadow_sm()
            .child(
                step("max-items-down", IconName::Minus, value - 1, value > 1)
                    .border_r_1()
                    .border_color(p.stroke_soft),
            )
            .child(
                div()
                    .w(px(40.))
                    .text_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_strong)
                    .child(value.to_string()),
            )
            .child(
                step("max-items-up", IconName::Plus, value + 1, value < 10)
                    .border_l_1()
                    .border_color(p.stroke_soft),
            )
    }

    /// Lowering the limit below the pinned accounts drops the last ones, after asking.
    fn set_max_items(&mut self, max: u8, window: &mut Window, cx: &mut Context<Self>) {
        let menu_bar = prefs::get(cx).menu_bar.clone();
        let pinned: Vec<String> = if menu_bar.user_modified {
            let every = MenuBar {
                max_items: 10,
                ..menu_bar
            };
            self.store
                .read(cx)
                .overview
                .as_ref()
                .map(|overview| {
                    overview
                        .menu_bar_accounts(&every)
                        .into_iter()
                        .map(|(_, account)| account.id.clone())
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if pinned.len() <= max as usize {
            prefs::update(cx, |prefs| prefs.menu_bar.max_items = max);
            self.redraw_quota(cx);
            return;
        }
        let this = cx.entity().downgrade();
        let count = pinned.len();
        window.open_dialog(cx, move |dialog, _, cx| {
            let p = palette(cx).clone();
            let (this, pinned) = (this.clone(), pinned.clone());
            dialog
                .w(px(420.))
                .title(tr("Show fewer accounts?", "减少显示的账号数量？"))
                .child(
                    note(
                        tr_format!("{count} accounts are pinned to the menu bar. Lowering the limit to {max} removes the rest from it.", "菜单栏已置顶 {count} 个账号。上限调至 {max} 后，超出的账号将取消置顶。"
                        ),
                        p.text_sub,
                    )
                    .text_size(px(14.)),
                )
                .footer(
                    dialog_footer()
                        .child(
                            button("cancel", tr("Cancel", "取消"), ButtonKind::Secondary, &p)
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            button("lower", tr("Show fewer", "减少数量"), ButtonKind::Danger, &p).on_click(
                                move |_, window, cx| {
                                    window.close_dialog(cx);
                                    prefs::update(cx, |prefs| {
                                        prefs.menu_bar.max_items = max;
                                        prefs.menu_bar.accounts =
                                            pinned[..max as usize].to_vec();
                                    });
                                    let _ = this.update(cx, |this, cx| this.redraw_quota(cx));
                                },
                            ),
                        ),
                )
        });
    }

    /// A mock menu bar with the pinned accounts as they show next to the icon.
    fn preview(&self, prefs: &prefs::Prefs, p: &Palette, cx: &Context<Self>) -> Div {
        // Fixed colors: the mock sits on a light wallpaper in either theme.
        let ink: Hsla = rgb(0x171717).into();
        let colored = prefs.tray_icon == TrayIcon::Colored;
        let used = prefs.quota_display == prefs::QuotaDisplay::Used;
        let items: Vec<AnyElement> = self
            .store
            .read(cx)
            .overview
            .as_ref()
            .map(|overview| {
                overview
                    .menu_bar_accounts(&prefs.menu_bar)
                    .into_iter()
                    .map(|(_, account)| {
                        let item = crate::tray::item(account, prefs.menu_bar.stack_paired, used);
                        let color = |tone| if colored { tone_color(tone, p) } else { ink };
                        let stacked = item.lines.len() == 2;
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ink)
                            .when(stacked, |s| {
                                s.px(px(6.)).py(px(2.)).rounded(px(5.)).bg(rgba(0x17171714))
                            })
                            .child(
                                if crate::providers::logo_path(&account.provider_id).is_some() {
                                    crate::ui::provider_logo(
                                        &account.provider_id,
                                        14.,
                                        Some(ink),
                                        p,
                                    )
                                } else {
                                    div()
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(color(item.dot))
                                        .into_any_element()
                                },
                            )
                            .children(item.lines.into_iter().enumerate().flat_map(
                                |(i, (text, tone))| {
                                    let slash =
                                        (i > 0).then(|| div().text_color(p.text_soft).child("/"));
                                    slash
                                        .into_iter()
                                        .chain([div().text_color(color(tone)).child(text)])
                                },
                            ))
                            .into_any_element()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let count = items.len();
        let caption = if crate::i18n::zh() {
            let color = if colored { "彩色" } else { "单色" };
            format!("预览 · 已置顶 {count} 个账号，{color}。可在账号页置顶账号。")
        } else {
            format!(
                "Preview · {count} pinned account{}, {}. Pin accounts from the Accounts page.",
                if count == 1 { "" } else { "s" },
                if colored { "colored" } else { "monochrome" },
            )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .h(px(52.))
                    .px(px(16.))
                    .pt(px(8.))
                    .rounded(px(16.))
                    .bg(linear_gradient(
                        120.,
                        linear_color_stop(rgb(0xc9d6ff), 0.),
                        linear_color_stop(rgb(0xf5d9e8), 1.),
                    ))
                    .child(
                        div()
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .bg(rgba(0xffffff99))
                            .text_size(px(13.))
                            .text_color(ink)
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Quotio"))
                            .child(div().flex_1())
                            .children(items)
                            .child(icon(IconName::Wifi, 15., ink))
                            .child(icon(IconName::BatteryFull, 17., ink))
                            .child(tr("Sat 21:26", "周六 21:26")),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.text_soft)
                    .child(caption),
            )
    }

    /// Compact, Rings, Gauge and Bars cards with a sketch of each.
    fn style_options(&self, chosen: QuotaStyle, p: &Palette, cx: &mut Context<Self>) -> Div {
        let option = |style: QuotaStyle, name: &'static str, help: &'static str, sketch: Div| {
            div()
                .id(name)
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(6.))
                .border_2()
                .border_color(if style == chosen {
                    p.primary
                } else {
                    p.stroke_soft
                })
                .rounded(px(14.))
                .cursor_pointer()
                .child(
                    sketch
                        .h(px(84.))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .bg(p.bg_weak),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .px(px(4.))
                        .pb(px(2.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_strong)
                                .child(name),
                        )
                        .child(div().text_size(px(11.)).text_color(p.text_soft).child(help)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    prefs::update(cx, |prefs| prefs.quota_style = style);
                    this.redraw_quota(cx);
                }))
        };
        let line = |fill: f32, color: Hsla| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().flex_1().h(px(6.)).rounded_full().bg(p.stroke_soft))
                .child(
                    div()
                        .w(px(32.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(p.stroke_soft)
                        .child(div().h_full().w(relative(fill)).rounded_full().bg(color)),
                )
        };
        let compact = div()
            .gap(px(8.))
            .child(line(0.9, p.primary))
            .child(line(0.2, p.away))
            .child(line(0.7, p.primary));
        let rings = div().child(
            div()
                .flex()
                .justify_center()
                .gap(px(12.))
                .child(crate::ui::menu::ring(
                    0.74,
                    p.primary,
                    p.stroke_soft,
                    36.,
                    4.,
                ))
                .child(crate::ui::menu::ring(0.18, p.away, p.stroke_soft, 36., 4.)),
        );
        let gauge = div().child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(crate::ui::menu::tick_gauge(
                    0.74,
                    p.primary,
                    p.stroke_soft,
                    44.,
                ))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().w(px(32.)).h(px(4.)).rounded_full().bg(p.stroke_soft))
                        .child(div().w(px(48.)).h(px(8.)).rounded_full().bg(p.text_soft)),
                ),
        );
        let bars = div()
            .gap(px(12.))
            .child(mini_track(0.74, 0.34, p.primary, p))
            .child(mini_track(0.18, 0.68, p.away, p));
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(option(QuotaStyle::Compact, tr("Compact", "紧凑"), tr("One line per account", "每行一个账号"), compact))
                    .child(option(QuotaStyle::Rings, tr("Rings", "圆环"), tr("Session and week at a glance", "会话与每周额度一目了然"), rings))
                    .child(option(QuotaStyle::Gauge, tr("Gauge", "仪表盘"), tr("Big countdown to reset", "突出显示重置倒计时"), gauge))
                    .child(option(QuotaStyle::Bars, tr("Bars", "条形"), tr("Every limit, with pace", "查看每项限额和消耗速度"), bars)),
            )
            .child(note(
                tr("Every style warns when an account is on track to run out before it resets. In Bars, the black tick shows where you’d be if you spread usage evenly until the reset.", "当额度预计在重置前耗尽时，所有样式都会显示提醒。条形图中的黑色刻度代表均匀消耗至重置时，当前应有的额度。"),
                p.text_sub,
            ).line_height(relative(1.5)))
    }

    fn confirm_clear_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let host = self.store.read(cx).host();
        let runtime = cx.global::<crate::antigravity::Runtime>();
        let runtime = runtime.live.then(|| runtime.handle.clone());
        window.open_dialog(cx, move |dialog, _, cx| {
            let p = palette(cx).clone();
            let host = host.clone();
            let runtime = runtime.clone();
            let view = view.clone();
            dialog
                .w(px(420.))
                .title(tr("Clear all quota history?", "清除全部额度历史记录？"))
                .child(
                    note(
                        tr("Clear quota history and local token caches. This keeps sign-ins, the original Antigravity logs and Codex cloud data.", "清除本地额度记录和 Token 缓存。保留账号、反重力原始记录和 Codex 云端用量。"),
                        p.text_sub,
                    )
                    .text_size(px(14.)),
                )
                .footer(
                    dialog_footer()
                        .child(
                            button("cancel", tr("Cancel", "取消"), ButtonKind::Secondary, &p)
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            button("clear", tr("Clear history", "清除历史记录"), ButtonKind::Danger, &p).on_click(
                                move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let work = host.call(
                                        Method::DELETE,
                                        "/v2/quota-history".into(),
                                        None,
                                    );
                                    let runtime = runtime.clone();
                                    let view = view.clone();
                                    window
                                        .spawn(cx, async move |cx| {
                                            let cleared = async {
                                                work.await?;
                                                if let Some(runtime) = runtime {
                                                    runtime.spawn_blocking(|| {
                                                        crate::quota_log::clear_all()?;
                                                        crate::usage_cache::clear_all()?;
                                                        crate::agy_tokens::clear()
                                                    }).await??;
                                                }
                                                Ok::<_,anyhow::Error>(())
                                            }.await;
                                            let notification = match cleared {
                                                Ok(_) => Notification::success(
                                                    tr("Quota history cleared.", "额度历史记录已清除。"),
                                                ),
                                                Err(error) => Notification::error(tr_format!("Couldn’t clear quota history: {error:#}.", "无法清除额度历史记录（{error:#}）。"
                                                )),
                                            };
                                            let _ = cx.update(|window, cx| {
                                                let _ = view.update(cx,|this,cx| {
                                                    this.trends = Default::default();
                                                    cx.notify();
                                                });
                                                window.push_notification(notification, cx)
                                            });
                                        })
                                        .detach();
                                },
                            ),
                        ),
                )
        });
    }
}

/// A 6 px bar filled to `fill`, with the even-pace tick at `tick`.
fn mini_track(fill: f32, tick: f32, color: Hsla, p: &Palette) -> Div {
    div()
        .relative()
        .w_full()
        .h(px(6.))
        .rounded_full()
        .bg(p.stroke_soft)
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .h_full()
                .w(relative(fill))
                .rounded_full()
                .bg(color),
        )
        .child(
            div()
                .absolute()
                .left(relative(tick))
                .top(px(-2.))
                .w(px(2.))
                .h(px(10.))
                .bg(p.text_strong),
        )
}

fn recording_status(recording: Option<bool>, p: &Palette) -> impl IntoElement {
    let (dot, text) = match recording {
        Some(true) => (
            p.primary,
            tr("Recording · kept for 30 days", "正在记录 · 保留 30 天"),
        ),
        Some(false) => (p.text_soft, tr("Not recording", "未记录")),
        None => (
            p.text_soft,
            tr(
                "Unavailable while Quotio can’t reach its host",
                "暂时无法连接 Quotio 后台服务",
            ),
        ),
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(div().size(px(6.)).rounded_full().bg(dot))
        .child(div().text_size(px(12.)).text_color(p.text_sub).child(text))
}
