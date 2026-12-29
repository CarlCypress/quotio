//! About page, from the Wonder artboard "Page - Quotio About And Updates". The
//! Windows and Linux builds update themselves; elsewhere Updates points to the
//! releases page.
use crate::i18n::{tr, tr_format};
use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::{
    AnyElement, BoxShadow, ClipboardItem, Context, Div, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement as _, Styled, div,
    linear_color_stop, linear_gradient, point, prelude::FluentBuilder as _, px, rgb, rgba,
};

use super::SettingsWindow;
use super::widgets::{row, rows, section, toggle, tray_name};
use crate::prefs;
use crate::theme::{Palette, palette};
use crate::ui::{ButtonKind, button, button_with_icon, icon};
use crate::updater::{self, State};

const REPOSITORY: &str = "https://github.com/nguyenphutrong/quotio";
const RELEASES: &str = "https://github.com/nguyenphutrong/quotio/releases";
const PROXY: &str = "https://github.com/router-for-me/CLIProxyAPI";
const SPONSORS: &str = "https://www.quotio.dev/sponsors";

impl SettingsWindow {
    pub(super) fn about_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx).clone();
        let version = updater::version();
        let hero = div()
            .flex()
            .items_center()
            .gap(px(20.))
            .pb(px(24.))
            .border_b_1()
            .border_color(p.stroke_soft)
            .child(
                div()
                    .size(px(72.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(18.))
                    .bg(linear_gradient(
                        145.,
                        linear_color_stop(rgb(0x2a2a2a), 0.),
                        linear_color_stop(rgb(0x0b0b0b), 1.),
                    ))
                    .shadow(vec![BoxShadow {
                        color: rgba(0x0e121b73).into(),
                        offset: point(px(0.), px(8.)),
                        blur_radius: px(20.),
                        spread_radius: px(-6.),
                        inset: false,
                    }])
                    .child(
                        div()
                            .size(px(33.))
                            .rounded_full()
                            .border(px(5.))
                            .border_color(p.primary),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_strong)
                            .child("Quotio"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(14.))
                            .text_color(p.text_sub)
                            .child(tr_format!(
                                "Version {version} · desktop preview",
                                "版本 {version} · 桌面预览版"
                            ))
                            .child(
                                div()
                                    .id("copy-version")
                                    .cursor_pointer()
                                    .child(icon(IconName::Copy, 13., p.text_soft))
                                    .on_click(move |_, window, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            version.to_owned(),
                                        ));
                                        window.push_notification(
                                            Notification::info(tr(
                                                "Version copied.",
                                                "已复制版本号。",
                                            )),
                                            cx,
                                        );
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.text_soft)
                            .child(tr_format!(
                                "Quota for every AI coding tool, in your {}.",
                                "在{}中查看各款 AI 编程工具的额度。",
                                tray_name()
                            )),
                    ),
            );

        let (updates_help, updates) = if cfg!(feature = "preview") {
            (
                tr("This Preview uses manual updates only.", "此预览版仅支持手动更新。").into(),
                rows([row(
                    tr("Install a newer Preview", "安装新版预览版"),
                    Some(tr("Quit Quotio, keep your data, then replace the app with a verified Preview package. Keep the previous package for recovery.", "请先退出 Quotio，保留用户数据，再使用已验证的新版本替换应用。建议保留旧安装包以便恢复。").into()),
                    div().text_size(px(13.)).text_color(p.text_sub).child(tr("Manual", "手动")),
                    &p,
                )], &p),
            )
        } else if updater::supported(cx) {
            self.updates(&p, cx)
        } else {
            let releases = row(
                tr("Latest release", "最新版本"),
                Some(
                    tr(
                        "See what’s new and download the newest build.",
                        "浏览更新内容并下载最新版本。",
                    )
                    .into(),
                ),
                button_with_icon(
                    "releases",
                    IconName::ExternalLink,
                    tr("Open releases", "查看发布页"),
                    ButtonKind::Secondary,
                    &p,
                )
                .on_click(|_, _, cx| cx.open_url(RELEASES)),
                &p,
            );
            (
                match updater::state(cx) {
                    State::Failed(error) => error.clone().into(),
                    _ => tr(
                        "This build has no configured automatic updater.",
                        "此版本未配置自动更新。",
                    )
                    .into(),
                },
                rows([releases], &p),
            )
        };

        let links = div()
            .flex()
            .gap(px(12.))
            .child(link_card(
                "Quotio",
                tr("Source and issues", "源码与问题反馈"),
                IconName::Github,
                REPOSITORY,
                &p,
            ))
            .when(!cfg!(feature = "preview"), |s| {
                s.child(link_card(
                    "CLIProxyAPI",
                    tr("The local proxy", "本地代理"),
                    IconName::Github,
                    PROXY,
                    &p,
                ))
            })
            .child(link_card(
                tr("Support Quotio", "支持 Quotio"),
                tr("Sponsor development", "赞助开发"),
                IconName::Heart,
                SPONSORS,
                &p,
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(hero)
            .child(section(tr("Updates", "更新"), updates_help, updates, &p))
            .child(
                section(
                    tr("Project", "项目"),
                    tr("Quotio is open source.", "Quotio 是开源软件。"),
                    links,
                    &p,
                )
                .border_b_0(),
            )
            .into_any_element()
    }
}

impl SettingsWindow {
    /// The self-updating builds' card for a ready update and the auto-check row.
    fn updates(&self, p: &Palette, cx: &mut Context<Self>) -> (SharedString, Div) {
        let state = updater::state(cx).clone();
        let help: SharedString = match &state {
            State::Checking => tr("Checking GitHub releases…", "正在检查 GitHub 发布版本…").into(),
            State::Installing => tr("Downloading and verifying the update…", "正在下载并验证更新…").into(),
            State::Failed(error) => error.clone().into(),
            _ => match updater::checked(cx) {
                Some(at) if at.date_naive() == chrono::Local::now().date_naive() => {
                    tr_format!("Last checked today at {}.", "上次检查时间为今天 {}。", at.format("%H:%M")).into()
                }
                Some(at) => tr_format!("Last checked {}.", "上次检查时间为 {}。", at.format(tr("%b %-d at %H:%M", "%-m 月 %-d 日 %H:%M"))).into(),
                None if updater::uses_sparkle(cx) => tr("Sparkle shows update progress and errors in its own window and installs verified app bundles.", "Sparkle 会在独立窗口中显示更新进度和错误，并安装验证过的应用。").into(),
                None => tr("Quotio installs signed builds from GitHub releases.", "Quotio 从 GitHub 发布页安装已签名的版本。").into(),
            },
        };
        let busy = matches!(state, State::Checking | State::Installing);
        let auto = !prefs::get(cx).manual_updates;
        let check_now = div()
            .id("check-updates")
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_sub)
            .child(icon(IconName::RefreshCw, 14., p.text_sub))
            .child(tr("Check now", "立即检查"))
            .map(|s| {
                if busy {
                    s.opacity(0.5)
                } else {
                    s.cursor_pointer()
                        .hover(|s| s.text_color(p.text_strong))
                        .on_click(|_, _, cx| updater::check(cx))
                }
            });
        let auto_row = div()
            .flex()
            .items_center()
            .gap(px(16.))
            .py(px(12.))
            .child(
                div()
                    .flex_1()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_strong)
                    .child(tr("Check for updates automatically", "自动检查更新")),
            )
            .child(check_now)
            .child(toggle("auto-updates", auto, true, p, |on, _, cx| {
                updater::automatic(*on, cx);
            }));
        let content = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .when_some(
                match state {
                    State::Available(release) => Some(release),
                    _ => None,
                },
                |s, release| s.child(ready_card(release, p)),
            )
            .child(auto_row);
        (help, content)
    }
}

/// "Quotio 2.5.0 is ready" with its size, release notes and install button.
fn ready_card(release: updater::Release, p: &Palette) -> impl IntoElement {
    let size = format!("{:.0} MB", release.size as f64 / 1_000_000.);
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(16.))
        .rounded(px(16.))
        .border_1()
        .border_color(p.stroke_soft)
        .bg(if p.dark {
            linear_gradient(
                180.,
                linear_color_stop(p.bg_weak, 0.),
                linear_color_stop(p.bg_white, 0.7),
            )
        } else {
            linear_gradient(
                180.,
                linear_color_stop(rgb(0xf3f6ff), 0.),
                linear_color_stop(rgb(0xffffff), 0.7),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .size(px(32.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.))
                        .bg(p.info)
                        .child(icon(IconName::Sparkles, 16., rgb(0xffffff).into())),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_strong)
                                .child(tr_format!(
                                    "Quotio {} is ready",
                                    "Quotio {} 已就绪",
                                    release.version
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.text_sub)
                                .child(tr_format!(
                                    "{size} · Quotio relaunches to finish",
                                    "{size} · 安装完成后将重新启动 Quotio"
                                )),
                        ),
                )
                .child({
                    let release = release.clone();
                    button(
                        "install-update",
                        tr("Install & relaunch", "安装并重启"),
                        ButtonKind::Primary,
                        p,
                    )
                    .on_click(move |_, _, cx| updater::install(release.clone(), cx))
                }),
        )
        .when(!release.notes.is_empty(), |s| {
            s.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .pl(px(44.))
                    .text_size(px(13.))
                    .text_color(p.text_sub)
                    .children(release.notes.iter().map(|note| format!("• {note}"))),
            )
        })
}

fn link_card(
    title: &'static str,
    help: &'static str,
    glyph: IconName,
    url: &'static str,
    p: &Palette,
) -> impl IntoElement {
    // The design's pink sponsor card; dark mode keeps the neutral card.
    let sponsor = glyph == IconName::Heart && !p.dark;
    let (bg, border, tint) = if sponsor {
        (
            rgb(0xfff0f3).into(),
            rgb(0xffd6de).into(),
            rgb(0xe5484d).into(),
        )
    } else {
        (p.bg_white, p.stroke_soft, p.text_strong)
    };
    let hover = if sponsor { bg } else { p.bg_weak };
    div()
        .id(SharedString::from(title))
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(14.))
        .rounded(px(16.))
        .bg(bg)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(
            div()
                .flex()
                .justify_between()
                .child(icon(glyph, 20., tint))
                .child(icon(IconName::ArrowUpRight, 16., p.text_soft)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_strong)
                        .child(title),
                )
                .child(div().text_size(px(12.)).text_color(p.text_sub).child(help)),
        )
        .on_click(move |_, _, cx| cx.open_url(url))
}
