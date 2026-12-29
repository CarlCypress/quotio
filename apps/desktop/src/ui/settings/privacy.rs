//! Privacy page, from the Sheet frame "qt-sun". On macOS, logins kept in the
//! Keychain get a section of their own. The YubiKey credential migration is left
//! out: the host can only migrate credentials the old macOS app hands it.
use crate::i18n::{tr, tr_format};
use gpui_kit::assets::IconName;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px,
};
use quotio::contract::{ConnectionState, Source};

use super::SettingsWindow;
use super::widgets::{page, row, section, this_computer, toggle};
use crate::model::mask;
use crate::prefs;
use crate::providers;
use crate::theme::{Palette, palette};
use crate::ui::{ButtonKind, button, icon, provider_logo};

impl SettingsWindow {
    pub(super) fn privacy_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx).clone();
        let hide = prefs::get(cx).hide_names;

        let store = self.store.clone();
        let hide_row = row(
            tr("Hide account names", "隐藏账号名称"),
            Some(tr("Names are masked everywhere. Click one on the Accounts page to reveal it for a moment.", "在所有界面隐藏账号名称。在账号页点击名称可暂时显示。").into()),
            toggle("hide-names", hide, true, &p, move |on, _, cx| {
                let on = *on;
                prefs::update(cx, |prefs| prefs.hide_names = on);
                // The tray tooltip follows the store, not the windows.
                store.update(cx, |_, cx| cx.notify());
                cx.refresh_windows();
            }),
            &p,
        );
        let sample = "you@example.com";
        let preview = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(12.))
            .bg(p.bg_weak)
            .child(provider_logo("claude", 14., providers::tint("claude"), &p))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_strong)
                    .child(if hide {
                        mask(sample)
                    } else {
                        sample.to_owned()
                    }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_strong)
                    .child("74%"),
            );

        let macos = cfg!(target_os = "macos");
        let (keychain, others): (Vec<_>, Vec<_>) = self
            .store
            .read(cx)
            .borrowed_sources()
            .into_iter()
            .partition(|(_, source)| {
                macos
                    && (source.keychain_account.is_some()
                        || source
                            .location
                            .as_deref()
                            .is_some_and(|l| l.ends_with("_keychain")))
            });

        let mut sections = vec![section(
            tr("On screen", "屏幕显示"),
            tr(
                "Useful when screen sharing or recording.",
                "适用于屏幕共享或录屏。",
            ),
            div().flex().flex_col().child(hide_row).child(preview),
            &p,
        )];
        if let Some(migration) = migration_section(&p, cx) {
            sections.insert(0, migration);
        }
        if macos {
            let open = div()
                .id("open-keychain-access")
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_sub)
                .child(tr("Open Keychain Access", "打开“钥匙串访问”"))
                .child(icon(IconName::ExternalLink, 14., p.text_sub))
                .on_click(|_, _, _| {
                    let _ = std::process::Command::new("open")
                        .args(["-a", tr("Keychain Access", "钥匙串访问")])
                        .spawn();
                });
            sections.push(section(
                tr("Keychain access", "钥匙串访问"),
                tr("Logins you allowed Quotio to read. To revoke, change the item’s Access Control in Keychain Access.", "这里列出已授权 Quotio 读取的登录信息。请在“钥匙串访问”中更改对应项目的访问控制来撤销授权。"),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(logins(&keychain, tr("Quotio doesn’t read any Keychain items yet.", "Quotio 暂未读取任何钥匙串项目。"), &p))
                    .child(open),
                &p,
            ));
        }
        if !macos || !others.is_empty() {
            sections.push(section(
                tr("Logins Quotio can read", "Quotio 可读取的登录信息"),
                tr("Sign-ins that belong to other apps, such as a CLI. To stop reading one, remove its account on the Accounts page.", "来自命令行工具等其他应用的登录信息。在账号页移除对应账号即可停止读取。"),
                logins(&others, tr("Quotio doesn’t read any logins from other apps yet.", "Quotio 暂未读取其他应用的登录信息。"), &p),
                &p,
            ));
        }
        if let Some(last) = sections.pop() {
            sections.push(last.border_b_0());
        }

        page(
            tr("Privacy", "隐私"),
            &tr_format!("Credentials never leave {}. Here’s what Quotio can read, and how to hide it on screen.", "凭据保存在{}上。你可以查看 Quotio 能读取的内容，并设置屏幕上的显示方式。",
                this_computer()
            ),
            &p,
        )
        .children(sections)
        .into_any_element()
    }
}

fn migration_section(p: &Palette, cx: &gpui_kit::App) -> Option<Div> {
    let migration = cx.global::<crate::migration::Migration>();
    let (bundle, source) = migration.source.as_ref()?;
    let prefs = prefs::get(cx);
    let choice = prefs
        .migration
        .choice
        .as_ref()
        .filter(|choice| choice.bundle == *bundle);
    let text = |text: String| div().text_size(px(13.)).text_color(p.text_sub).child(text);
    let mut content = div().flex().flex_col().gap(px(12.))
        .child(text(tr_format!("Swift profile: {bundle}. Source: {}. Destination: the standalone CLI’s shared vault.", "Swift 配置为 {bundle}，来源为 {}，目标为独立 CLI 的共享凭据库。", home_relative(&source.data_dir.display().to_string()))))
        .child(text(tr("Quit Swift Quotio first. Existing destination labels and enabled states win; newer source credentials may replace older ones. Source credentials and history are retained; only a completion receipt is added. If both stores have paired devices, the destination identity and grants win: source devices may need pairing again.", "请先退出 Swift 版 Quotio。已有的目标标签和启用状态将保留，较新的源凭据可能会替换旧凭据。源凭据和历史记录会保留，只会新增完成回执。若两端均有配对设备，将保留目标身份和授权，源设备可能需要重新配对。").into()))
        .child(text(tr("Legacy Monitor/PIV accounts are not read by GPUI. Migrate them through the retained signed Swift app first, or sign in again. No proxy, sharing listener or login item is enabled by this choice.", "GPUI 无法读取旧版 Monitor/PIV 账号。请先使用已签名的 Swift 版应用迁移，或重新登录。此选择不会开启代理、共享监听或登录启动项。").into()));
    match choice {
        None => {
            content = content.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        button(
                            "migration-shared",
                            tr("Use shared vault only", "仅使用共享凭据库"),
                            ButtonKind::Secondary,
                            p,
                        )
                        .on_click(|_, _, cx| crate::migration::choose(false, cx)),
                    )
                    .child(
                        button(
                            "migration-swift",
                            tr("Merge Swift vault & restart", "合并 Swift 凭据库并重启"),
                            ButtonKind::Primary,
                            p,
                        )
                        .on_click(|_, _, cx| crate::migration::choose(true, cx)),
                    ),
            );
        }
        Some(choice) if !choice.include_isolated => {
            content = content.child(text(
                tr(
                    "Selected: shared vault only. The isolated Swift vault has not been imported.",
                    "已选择仅使用共享凭据库，尚未导入 Swift 独立凭据库。",
                )
                .into(),
            ));
            content = content.child(
                button(
                    "migration-swift",
                    tr("Merge Swift vault & restart", "合并 Swift 凭据库并重启"),
                    ButtonKind::Secondary,
                    p,
                )
                .on_click(|_, _, cx| crate::migration::choose(true, cx)),
            );
        }
        Some(_) => match source.receipt() {
            Ok(Some(receipt)) => {
                content = content.child(text(tr_format!("Import completed {}. Last attempt: {} accounts added, {} refreshed, {} history rows. Source host: {}. Destination host: {}.", "导入完成于 {}。上次新增 {} 个账号、刷新 {} 个账号并导入 {} 条历史记录。源主机为 {}，目标主机为 {}。", receipt.adopted_at, receipt.accounts_added, receipt.accounts_refreshed, receipt.history_rows, receipt.source_host.as_deref().unwrap_or(tr("not recorded", "未记录")), receipt.target_host.as_deref().unwrap_or(tr("not recorded", "未记录")))));
                if receipt.kept_target_pairing || receipt.schema_version == 1 {
                    content = content.child(text(tr("Check paired devices. The destination pairing was retained, or this old receipt cannot report pairing. Pair source devices again if access fails.", "请检查配对设备。目标设备配对信息已保留，或者旧回执无法报告配对状态。无法访问时请重新配对源设备。").into()));
                }
            }
            status => {
                let message = if status.is_err() {
                    tr(
                        "The completion receipt could not be read.",
                        "无法读取完成回执。",
                    )
                } else {
                    tr(
                        "The import has not completed. Allow Keychain access (Always Allow for background reads).",
                        "导入尚未完成。请允许访问钥匙串，后台读取需要选择“始终允许”。",
                    )
                };
                content = content.child(text(tr_format!("{message} Some accounts may already be copied; retries do not duplicate them.", "{message} 部分账号可能已复制，重试不会重复添加。")))
                    .child(button("migration-retry", tr("Retry on restart", "重启后重试"), ButtonKind::Secondary, p)
                        .on_click(|_, _, cx| crate::migration::choose(true, cx)));
            }
        },
    }
    if !cfg!(feature = "preview") && prefs.migration.pending_pins.is_some() {
        content = content.child(text(tr("Menu-bar pins are waiting for your source choice and its accounts. Selecting pins on Accounts overrides this import.", "菜单栏置顶项将在选择来源并载入账号后导入。在账号页手动置顶将覆盖此导入。").into()));
    }
    if !cfg!(feature = "preview") && prefs.migration.pin_warning {
        content = content.child(text(tr("Some pins could not be matched safely (remote hosts, old receipts or missing accounts). Review pins on Accounts; they were not guessed from colliding IDs.", "部分置顶项无法准确匹配，可能涉及远程主机、旧回执或缺失的账号。请在账号页检查置顶项。").into()));
    }
    if cfg!(feature = "preview") {
        content = content.child(text(tr("This Preview does not import Swift preferences, pins or proxy settings. Configure preferences and pins again; the source data is kept.", "此预览版不导入 Swift 偏好设置、置顶项和代理设置。请重新配置偏好与置顶项，源数据将保留。").into()));
    } else {
        content = content.child(text(tr("Proxy import copies only the port, auth-directory reference and client API keys into a new local-only v8 config. Management credentials, binaries, routing and provider overrides are not copied. Auth files stay in their source directory; review custom settings before starting the proxy.", "代理导入仅将端口、授权目录引用和客户端 API 密钥复制到新的本机 v8 配置中。管理凭据、程序、路由和服务商覆盖选项不会复制。授权文件保留在原目录，请在启动代理前检查自定义设置。").into()));
        if std::fs::symlink_metadata(crate::proxy::config_path()).is_ok() {
            content = content.child(text(
                tr(
                    "A GPUI proxy configuration already exists and will not be overwritten.",
                    "现有的 GPUI 代理配置将保留。",
                )
                .into(),
            ));
        } else {
            content = content.child(
                button(
                    "migration-proxy",
                    tr("Import Swift proxy settings", "导入 Swift 代理设置"),
                    ButtonKind::Secondary,
                    p,
                )
                .on_click(|_, _, cx| crate::migration::import_proxy(cx)),
            );
        }
    }
    if let Some(error) = &migration.error {
        content = content.child(
            div()
                .text_size(px(13.))
                .text_color(p.error)
                .child(error.clone()),
        );
    }
    Some(section(
        tr("Move from Swift", "从 Swift 版迁移"),
        tr(
            "Choose which vault to use before reading the isolated Swift store. The choice is scoped to this exact bundle/profile.",
            "读取独立 Swift 凭据库前请选择要使用的凭据库。此选择仅适用于当前应用和配置。",
        ),
        content,
        p,
    ))
}

/// A card of login rows separated by hairlines, or `empty` when there are none.
fn logins(sources: &[(String, Source)], empty: &'static str, p: &Palette) -> Div {
    if sources.is_empty() {
        return div()
            .py(px(12.))
            .text_size(px(14.))
            .text_color(p.text_soft)
            .child(empty);
    }
    div()
        .flex()
        .flex_col()
        .rounded(px(16.))
        .border_1()
        .border_color(p.stroke_soft)
        .children(sources.iter().enumerate().map(|(i, (provider, source))| {
            login_row(provider, source, p)
                .when(i > 0, |s| s.border_t_1().border_color(p.stroke_soft))
        }))
}

fn login_row(provider: &str, source: &Source, p: &Palette) -> Div {
    let allowed = source.state != ConnectionState::NeedsAuthorization;
    let detail = source
        .directory
        .as_deref()
        .map(home_relative)
        .or_else(|| source.keychain_account.clone())
        .or_else(|| source.location.clone())
        .unwrap_or_else(|| humanize(&source.kind));
    let (glyph, badge, fg) = if allowed {
        (IconName::CircleCheck, tr("Allowed", "已允许"), p.primary)
    } else {
        (
            IconName::CircleAlert,
            tr("Needs access", "需要授权"),
            p.error,
        )
    };
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(16.))
        .py(px(12.))
        .child(
            div()
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .bg(p.bg_weak)
                .child(provider_logo(provider, 15., providers::tint(provider), p)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_strong)
                        .child(providers::display_name(provider)),
                )
                .child(
                    div()
                        .truncate()
                        .font_family(crate::theme::MONO_FONT)
                        .text_size(px(12.))
                        .text_color(p.text_sub)
                        .child(detail),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .child(icon(glyph, 14., fg))
                .child(badge),
        )
}

/// `/home/me/.codex-work` → `~/.codex-work`.
fn home_relative(path: &str) -> String {
    let home = directories::BaseDirs::new().map(|d| d.home_dir().display().to_string());
    match home.as_deref().and_then(|home| path.strip_prefix(home)) {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => path.to_owned(),
    }
}

/// `codex_native` → `Codex native`.
fn humanize(kind: &str) -> String {
    let words = kind.replace('_', " ");
    let mut chars = words.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
