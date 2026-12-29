//! Add-account flow, shown in a dialog: pick a provider, then sign in with a
//! browser, enter an API key, point at a CLI's login folder, or scan for logins.
//! Mirrors the macOS connect menu and sheets, using the same `/v2` calls.
use std::{sync::Arc, time::Duration};

use anyhow::{Context as _, Result};
use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Focusable as _,
    FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::catalog::{Provider, ProviderList, SettingField};
use crate::host::{HostClient, HostError, Method};
use crate::i18n::{tr, zh};
use crate::store::QuotaStore;
use crate::theme::{Palette, palette};
use crate::ui::{ButtonKind, button, field, icon, note, provider_logo, text_field};

/// Read the provider catalog. Only providers this platform can connect are kept.
pub fn load_catalog(host: Arc<dyn HostClient>) -> impl Future<Output = Result<Vec<Provider>>> {
    let request = host.call(Method::GET, "/v2/providers".into(), None);
    async move {
        let list: ProviderList = serde_json::from_value(request.await?)?;
        let mut providers: Vec<Provider> = list
            .providers
            .into_iter()
            .filter(Provider::connectable)
            .collect();
        // The official Windows CLI works independently of the host's providers.
        if cfg!(windows)
            && !providers
                .iter()
                .any(|p| p.id == crate::antigravity::PROVIDER_ID)
        {
            providers.push(Provider {
                id: crate::antigravity::PROVIDER_ID.into(),
                display_name: "Antigravity".into(),
                actions: Vec::new(),
                capabilities: Default::default(),
            });
        }
        providers.sort_by_key(|p| p.display_name.to_lowercase());
        Ok(providers)
    }
}

#[derive(Clone, Debug, Deserialize)]
struct Session {
    id: String,
    workflow: String,
    url: String,
    user_code: Option<String>,
    status: String,
    error_code: Option<String>,
}

enum Choice {
    Text(Entity<InputState>),
    Pick(Vec<String>, Option<String>),
}

enum Step {
    Pick,
    Google,
    Methods(Provider),
    ApiKey {
        provider: Provider,
        name: Entity<InputState>,
        key: Entity<InputState>,
        fields: Vec<(SettingField, Choice)>,
    },
    Folder {
        provider: Provider,
        kind: String,
        name: Entity<InputState>,
        folder: Entity<InputState>,
        /// Logins found in the folder when it holds more than one.
        candidates: Vec<(String, Value)>,
    },
    Browser {
        provider: Provider,
        session: Option<Session>,
        code: Entity<InputState>,
    },
    Scan {
        provider: Provider,
        summary: Option<String>,
    },
}

pub struct ConnectFlow {
    store: Entity<QuotaStore>,
    catalog: Option<Vec<Provider>>,
    step: Step,
    search: Entity<InputState>,
    error: Option<SharedString>,
    working: bool,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// Emitted when an account was added; the dialog closes.
pub struct Connected;

impl EventEmitter<Connected> for ConnectFlow {}

/// What a step's primary button runs.
type StepAction = fn(&mut ConnectFlow, &mut Window, &mut Context<ConnectFlow>);

impl ConnectFlow {
    /// `provider` skips the picker, e.g. for "Sign in again".
    pub fn new(
        store: Entity<QuotaStore>,
        catalog: Option<Vec<Provider>>,
        provider: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("Search providers", "搜索服务商"))
        });
        let subscriptions = vec![cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })];
        let mut this = Self {
            store,
            catalog,
            step: Step::Pick,
            search,
            error: None,
            working: false,
            poll: None,
            _subscriptions: subscriptions,
        };
        match &this.catalog {
            Some(catalog) => {
                if let Some(provider) = provider.and_then(|id| catalog.iter().find(|p| p.id == id))
                {
                    this.choose(provider.clone(), window, cx);
                }
            }
            None => this.fetch_catalog(provider.map(str::to_owned), window, cx),
        }
        this
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        if matches!(self.step, Step::Pick) {
            self.search.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    fn host(&self, cx: &App) -> Arc<dyn HostClient> {
        self.store.read(cx).host()
    }

    fn fetch_catalog(&mut self, then: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let request = load_catalog(self.host(cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(catalog) => {
                        let provider =
                            then.and_then(|id| catalog.iter().find(|p| p.id == id).cloned());
                        this.catalog = Some(catalog);
                        if let Some(provider) = provider {
                            this.choose(provider, window, cx);
                        }
                    }
                    Err(error) => {
                        this.error = Some(
                            (if zh() {
                                format!("无法加载服务商（{error:#}）。")
                            } else {
                                format!("Couldn’t load providers: {error:#}.")
                            })
                            .into(),
                        )
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Go to the provider's methods, or straight to the only one it has.
    fn choose(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        if cfg!(windows) && provider.id == crate::antigravity::PROVIDER_ID {
            self.go(Step::Google, cx);
            return;
        }
        let methods = [
            provider.browser_sign_in(),
            provider.api_key(),
            provider.local_login().is_some(),
            provider.scan(),
        ];
        if methods.iter().filter(|m| **m).count() > 1 {
            self.go(Step::Methods(provider), cx);
        } else if provider.browser_sign_in() {
            self.browser(provider, window, cx);
        } else if provider.api_key() {
            self.api_key(provider, window, cx);
        } else if provider.local_login().is_some() {
            self.folder(provider, window, cx);
        } else {
            self.scan(provider, window, cx);
        }
    }

    fn go(&mut self, step: Step, cx: &mut Context<Self>) {
        self.cancel_session(cx);
        self.step = step;
        self.error = None;
        self.working = false;
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = match &self.step {
            Step::Pick => return,
            Step::Methods(_) | Step::Google => None,
            Step::ApiKey { provider, .. }
            | Step::Folder { provider, .. }
            | Step::Browser { provider, .. }
            | Step::Scan { provider, .. } => Some(provider.clone()),
        };
        match provider {
            Some(provider) if self.has_choices(&provider) => self.go(Step::Methods(provider), cx),
            _ => self.go(Step::Pick, cx),
        }
        self.search
            .update(cx, |s, cx| s.focus_handle(cx).focus(window, cx));
    }

    fn has_choices(&self, p: &Provider) -> bool {
        [
            p.browser_sign_in(),
            p.api_key(),
            p.local_login().is_some(),
            p.scan(),
        ]
        .iter()
        .filter(|m| **m)
        .count()
            > 1
    }

    /// Stop a browser sign-in that is still waiting, e.g. when the dialog closes.
    pub fn cancel_session(&mut self, cx: &mut Context<Self>) {
        self.poll = None;
        if let Step::Browser {
            session: Some(session),
            ..
        } = &self.step
            && matches!(session.status.as_str(), "waiting" | "processing")
        {
            let request = self.host(cx).call(
                Method::DELETE,
                format!("/v2/auth/sessions/{}", session.id),
                None,
            );
            cx.background_spawn(async move {
                let _ = request.await;
            })
            .detach();
        }
    }

    /// Run a step's work; show its error in the dialog, or finish on success.
    fn submit(
        &mut self,
        work: impl Future<Output = Result<String>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.working = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.working = false;
                match result {
                    Ok(message) => this.finish(message, window, cx),
                    Err(error) => this.error = Some(sentence(&error).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.reload(cx));
        window.push_notification(Notification::success(message), cx);
        cx.emit(Connected);
    }

    // MARK: steps

    fn connect_google(&mut self, via_browser: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        if !crate::agy::installed() {
            cx.open_url(crate::antigravity::INSTALL_URL);
            self.error = Some(crate::antigravity::error_text(crate::agy::Error::Missing).into());
            cx.notify();
            return;
        }
        self.working = true;
        self.error = None;
        cx.notify();
        let request = crate::antigravity::Request::start(via_browser, cx);
        self.poll = Some(cx.spawn_in(window, async move |this, cx| {
            let result = request.wait().await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !matches!(this.step, Step::Google) {
                    return;
                }
                this.working = false;
                match result {
                    Ok(report) => {
                        this.store
                            .update(cx, |store, cx| store.connect_google(report, cx));
                        this.finish(
                            tr(
                                "Antigravity quota connected.",
                                "已绑定 Antigravity，额度已更新。",
                            )
                            .into(),
                            window,
                            cx,
                        );
                    }
                    Err(e) => this.error = Some(crate::antigravity::error_text(e).into()),
                }
                cx.notify();
            });
        }));
    }

    fn google(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut view = div().flex().flex_col().gap(px(14.)).child(self.header(
            "Google Antigravity".into(),
            tr("Quotio follows the active account in Google's official Antigravity CLI. Google handles sign-in and keeps your credentials.",
               "Quotio 跟踪 Google 官方 Antigravity CLI 当前登录的账号。登录授权和凭据均由 Google 管理。").into(), p));
        if !cx.global::<crate::antigravity::Runtime>().live {
            return view
                .child(note(
                    tr(
                        "Open the normal app to sign in.",
                        "演示模式不支持登录，请正常启动应用。",
                    ),
                    p.text_sub,
                ))
                .into_any_element();
        }
        if self.working {
            return view.child(note(tr("Waiting for Antigravity. If a browser opens, finish Google sign-in there. Go back to cancel.",
                "正在等待 Antigravity 返回额度。若浏览器已打开，请完成 Google 授权。点击返回可取消。"),p.text_sub)).into_any_element();
        }
        if !crate::agy::installed() {
            view = view.child(note(
                tr(
                    "Install Antigravity CLI 1.5.22 or later, then retry.",
                    "需要先安装 Antigravity CLI 1.5.22 或更新版本，安装后可重试。",
                ),
                p.text_sub,
            ));
        }
        view.child(
            div()
                .flex()
                .flex_col()
                .rounded(px(14.))
                .border_1()
                .border_color(p.stroke_soft)
                .child(
                    option_row(
                        "agy-login",
                        provider_logo("antigravity", 19., None, p),
                        tr("Sign in with Google", "使用 Google 账号登录").into(),
                        tr(
                            "Open the official sign-in flow in your browser",
                            "在默认浏览器中打开 Google 授权页面",
                        )
                        .into(),
                        false,
                        p,
                    )
                    .on_click(
                        cx.listener(|this, _, window, cx| this.connect_google(true, window, cx)),
                    ),
                )
                .child(
                    option_row(
                        "agy-current",
                        icon(IconName::RefreshCw, 17., p.text_sub),
                        tr("Use current Antigravity account", "使用当前已登录的账号").into(),
                        tr(
                            "Fetch quota without signing in again",
                            "直接读取当前 Antigravity 额度，无需再次登录",
                        )
                        .into(),
                        true,
                        p,
                    )
                    .on_click(
                        cx.listener(|this, _, window, cx| this.connect_google(false, window, cx)),
                    ),
                ),
        )
        .into_any_element()
    }

    fn api_key(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if zh() {
                format!("{} 账号", provider.display_name)
            } else {
                format!("{} account", provider.display_name)
            })
        });
        let key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(tr("Paste the key", "粘贴密钥"))
        });
        let fields = provider
            .capabilities
            .settings
            .iter()
            .map(|f| {
                let choice = match &f.values {
                    Some(values) => Choice::Pick(values.clone(), None),
                    None => Choice::Text(cx.new(|cx| InputState::new(window, cx))),
                };
                (f.clone(), choice)
            })
            .collect();
        name.update(cx, |s, cx| s.focus_handle(cx).focus(window, cx));
        self.go(
            Step::ApiKey {
                provider,
                name,
                key,
                fields,
            },
            cx,
        );
    }

    fn save_api_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Step::ApiKey {
            provider,
            name,
            key,
            fields,
        } = &self.step
        else {
            return;
        };
        let label = name.read(cx).value().trim().to_owned();
        let api_key = key.read(cx).value().trim().to_owned();
        if label.is_empty() || api_key.is_empty() {
            self.error = Some(tr("Enter a name and the key.", "请输入账号名称和密钥。").into());
            cx.notify();
            return;
        }
        let mut body = json!({ "provider": provider.id, "label": label, "api_key": api_key });
        let mut settings = Map::new();
        for (field, choice) in fields {
            let value = match choice {
                Choice::Text(input) => Some(input.read(cx).value().trim().to_owned()),
                Choice::Pick(_, picked) => picked.clone(),
            }
            .filter(|v| !v.is_empty());
            match (value, field.field_path.strip_prefix("settings.")) {
                (None, _) if field.required => {
                    self.error = Some(
                        (if zh() {
                            format!("请输入{}。", field_label(&field.name))
                        } else {
                            format!("Enter {}.", field_label(&field.name))
                        })
                        .into(),
                    );
                    cx.notify();
                    return;
                }
                (None, _) => {}
                (Some(value), Some(name)) => {
                    settings.insert(name.to_owned(), value.into());
                }
                (Some(value), None) => body[&field.field_path] = value.into(),
            }
        }
        if !settings.is_empty() {
            body["settings"] = settings.into();
        }
        let host = self.host(cx);
        let (id, display) = (provider.id.clone(), provider.display_name.clone());
        self.submit(
            async move {
                ensure_tracked(&host, &id).await?;
                host.mutate(Method::POST, "/v2/accounts".into(), Some(body))
                    .await?;
                Ok(if zh() {
                    format!("已添加 {display} 账号。")
                } else {
                    format!("Added a {display} account.")
                })
            },
            window,
            cx,
        );
    }

    fn folder(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reference) = provider.local_login() else {
            return;
        };
        let kind = reference.kind.clone();
        let hint = format!("~/.{}-work", provider.id);
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Optional", "选填")));
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        folder.update(cx, |s, cx| s.focus_handle(cx).focus(window, cx));
        self.go(
            Step::Folder {
                provider,
                kind,
                name,
                folder,
                candidates: Vec::new(),
            },
            cx,
        );
    }

    /// Register the folder's login. A folder with several logins comes back with
    /// `entry_required`; list them so the user can pick one.
    fn save_folder(&mut self, pick: Option<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let Step::Folder {
            provider,
            kind,
            name,
            folder,
            ..
        } = &self.step
        else {
            return;
        };
        let dir = expand_home(folder.read(cx).value().trim());
        if dir.is_empty() {
            self.error = Some(
                tr(
                    "Enter the folder the CLI uses.",
                    "请输入命令行工具使用的文件夹。",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let label = Some(name.read(cx).value().trim().to_owned()).filter(|l| !l.is_empty());
        let body = match pick {
            Some(source) => source,
            None => {
                let mut body = json!({ "kind": kind, "config_dir": dir });
                if let Some(label) = &label {
                    body["label"] = label.clone().into();
                }
                body
            }
        };
        let host = self.host(cx);
        let (id, kind) = (provider.id.clone(), kind.clone());
        let display = provider.display_name.clone();
        self.working = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result: Result<String> = async {
                ensure_tracked(&host, &id).await?;
                let added = host
                    .mutate(Method::POST, "/v2/sources".into(), Some(body.clone()))
                    .await;
                match added {
                    Err(error) if HostError::code(&error) == Some("permission_required") => {
                        host.mutate(Method::POST, "/v2/sources/authorize".into(), Some(body))
                            .await?;
                    }
                    other => {
                        other?;
                    }
                }
                Ok(if zh() { format!("已添加 {} 账号。", crate::providers::display_name(&id)) } else { format!("Added a {} login.", crate::providers::display_name(&id)) })
            }
            .await;
            let candidates = match &result {
                Err(error) if HostError::code(error) == Some("entry_required") => {
                    let found = host
                        .call(
                            Method::POST,
                            "/v2/sources/discover".into(),
                            Some(json!({
                                "provider": id,
                                "kind": kind,
                                "config_dir": dir,
                                "inspect": true,
                            })),
                        )
                        .await;
                    found.ok().map(|found| {
                        found["candidates"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|c| {
                                let mut source = c["source"].clone();
                                if let Some(label) = &label {
                                    source["label"] = label.clone().into();
                                }
                                Some((c["label"].as_str()?.to_owned(), source))
                            })
                            .collect::<Vec<_>>()
                    })
                }
                _ => None,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.working = false;
                match (result, candidates) {
                    (Ok(message), _) => this.finish(message, window, cx),
                    (Err(_), Some(found)) if !found.is_empty() => {
                        if let Step::Folder { candidates, .. } = &mut this.step {
                            *candidates = found;
                        }
                        this.error = Some(tr("This folder has several logins. Choose one.", "这个文件夹包含多个账号，请选择一个。").into());
                    }
                    (Err(error), _) if HostError::code(&error) == Some("account_not_found") => {
                        this.error = Some(
                            (if zh() { format!("此文件夹中没有 {display} 的登录信息。请先使用命令行工具在这里登录。") } else { format!(
                                "No {display} login in this folder. Sign in with the CLI there first."
                            ) })
                            .into(),
                        );
                    }
                    (Err(error), _) => this.error = Some(sentence(&error).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn scan(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host(cx);
        let id = provider.id.clone();
        self.go(
            Step::Scan {
                provider,
                summary: None,
            },
            cx,
        );
        self.working = true;
        cx.spawn_in(window, async move |this, cx| {
            let result: Result<Value> = async {
                ensure_tracked(&host, &id).await?;
                host.mutate(
                    Method::POST,
                    "/v2/discovery".into(),
                    Some(json!({ "providers": [id], "restore_removed": true })),
                )
                .await
            }
            .await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.working = false;
                this.store.update(cx, |store, cx| store.reload(cx));
                match result {
                    Ok(report) => {
                        let summary = scan_summary(&report);
                        if let Step::Scan { summary: s, .. } = &mut this.step {
                            *s = Some(summary);
                        }
                    }
                    Err(error) => this.error = Some(sentence(&error).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn browser(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        let code = cx
            .new(|cx| InputState::new(window, cx).placeholder(tr("Paste the code", "粘贴授权码")));
        let host = self.host(cx);
        let id = provider.id.clone();
        self.go(
            Step::Browser {
                provider,
                session: None,
                code,
            },
            cx,
        );
        self.working = true;
        // The host keeps a session it started even if the dialog has moved on (it holds
        // Codex's callback port), so starting runs on its own and cancels an orphan.
        let (sent, started) = futures::channel::oneshot::channel::<Result<Session>>();
        cx.background_spawn({
            let (host, id) = (host.clone(), id.clone());
            async move {
                let started: Result<Session> = async {
                    ensure_tracked(&host, &id).await?;
                    let session = host
                        .call(
                            Method::POST,
                            "/v2/auth/sessions".into(),
                            Some(json!({ "provider": id })),
                        )
                        .await?;
                    Ok(serde_json::from_value(session)?)
                }
                .await;
                if let Err(Ok(orphan)) = sent.send(started) {
                    let path = format!("/v2/auth/sessions/{}", orphan.id);
                    let _ = host.call(Method::DELETE, path, None).await;
                }
            }
        })
        .detach();
        self.poll = Some(cx.spawn_in(window, async move |this, cx| {
            let started = started.await.unwrap_or_else(|_| {
                Err(anyhow::anyhow!(
                    "{}",
                    tr("the sign-in did not start", "未能启动登录")
                ))
            });
            let Ok(Some(mut session)) = this.update(cx, |this, cx| {
                this.working = false;
                cx.notify();
                match started {
                    Ok(session) => {
                        this.set_session(session.clone());
                        Some(session)
                    }
                    Err(error) => {
                        this.error = Some(sentence(&error).into());
                        None
                    }
                }
            }) else {
                return;
            };
            // Wait for the provider to send the user back, or for the code.
            while matches!(session.status.as_str(), "waiting" | "processing") {
                cx.background_executor()
                    .timer(Duration::from_millis(700))
                    .await;
                let next = host
                    .call(
                        Method::GET,
                        format!("/v2/auth/sessions/{}", session.id),
                        None,
                    )
                    .await
                    .and_then(|v| Ok(serde_json::from_value::<Session>(v)?));
                match next {
                    Ok(next) => session = next,
                    Err(_) => continue,
                }
                let _ = this.update(cx, |this, cx| {
                    this.set_session(session.clone());
                    cx.notify();
                });
            }
            let _ = this.update_in(cx, |this, window, cx| {
                match session.status.as_str() {
                    "completed" => this.finish(
                        if zh() {
                            format!("已登录 {}。", crate::providers::display_name(&id))
                        } else {
                            format!("Signed in to {}.", crate::providers::display_name(&id))
                        },
                        window,
                        cx,
                    ),
                    "cancelled" => {}
                    "expired" => {
                        this.error = Some(
                            tr(
                                "The sign-in expired. Start again.",
                                "登录已超时，请重新登录。",
                            )
                            .into(),
                        );
                    }
                    _ => {
                        let error = HostError {
                            code: session
                                .error_code
                                .clone()
                                .unwrap_or_else(|| "oauth_failed".into()),
                        };
                        this.error = Some(
                            format!("{}{}", capitalize(&error.to_string()), tr(".", "。")).into(),
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn set_session(&mut self, new: Session) {
        if let Step::Browser { session, .. } = &mut self.step {
            *session = Some(new);
        }
    }

    fn send_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Step::Browser {
            session: Some(session),
            code,
            ..
        } = &self.step
        else {
            return;
        };
        let value = code.read(cx).value().trim().to_owned();
        if value.is_empty() {
            return;
        }
        let request = self.host(cx).call(
            Method::POST,
            format!("/v2/auth/sessions/{}/callback", session.id),
            Some(json!({ "code": value })),
        );
        self.working = true;
        self.error = None;
        cx.notify();
        // The poll loop picks up the result.
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                this.working = false;
                if let Err(error) = result {
                    this.error = Some(sentence(&error).into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    // MARK: rendering

    fn header(&self, title: String, subtitle: String, p: &Palette) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_strong)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(p.text_sub)
                    .child(subtitle),
            )
    }

    fn header_only(&self, title: String, p: &Palette) -> AnyElement {
        self.header(
            title,
            tr(
                "Your password goes only to the provider.",
                "密码只会提交给服务商。",
            )
            .into(),
            p,
        )
        .into_any_element()
    }

    fn pick(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let rows: Vec<AnyElement> = self
            .catalog
            .iter()
            .flatten()
            .filter(|provider| {
                query.is_empty()
                    || provider.display_name.to_lowercase().contains(&query)
                    || provider.id.contains(&query)
                    || (provider.id == crate::antigravity::PROVIDER_ID
                        && ["google", "谷歌", "反重力"]
                            .iter()
                            .any(|alias| alias.contains(&query)))
            })
            .enumerate()
            .map(|(i, provider)| {
                let target = provider.clone();
                option_row(
                    SharedString::from(format!("provider-{}", provider.id)),
                    provider_logo(&provider.id, 18., None, p),
                    provider.display_name.clone(),
                    methods_summary(provider),
                    i > 0,
                    p,
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.choose(target.clone(), window, cx)),
                )
                .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                self.header(
                    tr("Add an account", "添加账号").into(),
                    tr(
                        "Sign-ins and keys stay on this computer.",
                        "登录信息和密钥仅保存在本机。",
                    )
                    .into(),
                    p,
                ),
            )
            .child(
                div()
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .pl(px(10.))
                    .rounded(px(10.))
                    .bg(p.bg_weak)
                    .child(icon(IconName::Search, 16., p.text_soft))
                    .child(
                        Input::new(&self.search)
                            .appearance(false)
                            .cleanable(true)
                            .text_size(px(14.)),
                    ),
            )
            .child(
                div()
                    .id("providers")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .rounded(px(16.))
                    .border_1()
                    .border_color(p.stroke_soft)
                    .children(rows)
                    .when(empty, |s| {
                        s.child(
                            div()
                                .p(px(16.))
                                .text_size(px(14.))
                                .text_color(p.text_soft)
                                .child(if self.catalog.is_none() {
                                    tr("Loading providers…", "正在加载服务商…")
                                } else {
                                    tr("No provider matches.", "未找到匹配的服务商。")
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn methods(&self, provider: &Provider, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let name = provider.display_name.clone();
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut add =
            |id: &'static str,
             glyph: IconName,
             title: String,
             help: String,
             go: fn(&mut Self, Provider, &mut Window, &mut Context<Self>),
             cx: &mut Context<Self>| {
                let target = provider.clone();
                let divider = !rows.is_empty();
                rows.push(
                    option_row(id, icon(glyph, 18., p.text_sub), title, help, divider, p)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            go(this, target.clone(), window, cx)
                        }))
                        .into_any_element(),
                );
            };
        if provider.browser_sign_in() {
            add(
                "browser",
                IconName::Globe,
                tr("Sign in with your browser", "使用浏览器登录").into(),
                if zh() {
                    format!("打开 {name} 登录页。")
                } else {
                    format!("Opens {name}’s sign-in page.")
                },
                Self::browser,
                cx,
            );
        }
        if provider.api_key() {
            add(
                "api-key",
                IconName::KeyRound,
                tr("Add an API key", "添加 API 密钥").into(),
                if zh() {
                    format!("使用 {name} 控制台中的密钥。")
                } else {
                    format!("Uses a key from your {name} dashboard.")
                },
                Self::api_key,
                cx,
            );
        }
        if let Some(reference) = provider.local_login() {
            add(
                "folder",
                IconName::Folder,
                tr("Use another login folder", "使用其他登录目录").into(),
                if zh() {
                    format!(
                        "用 {} 指定的文件夹，用于登录另一个 {name} 账号。",
                        reference.config_dir_env.as_deref().unwrap_or("命令行工具")
                    )
                } else {
                    format!(
                        "A folder set with {} for a second {name} login.",
                        reference.config_dir_env.as_deref().unwrap_or("the CLI")
                    )
                },
                Self::folder,
                cx,
            );
        }
        if provider.scan() {
            add(
                "scan",
                IconName::RefreshCw,
                tr("Scan this computer", "扫描本机").into(),
                if zh() {
                    format!("查找已在命令行工具中登录的 {name} 账号。")
                } else {
                    format!("Finds {name} logins your CLI already uses.")
                },
                Self::scan,
                cx,
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                self.header(
                    if zh() {
                        format!("连接 {name}")
                    } else {
                        format!("Connect {name}")
                    },
                    tr(
                        "Choose how Quotio reads this account.",
                        "选择 Quotio 连接该账号的方式。",
                    )
                    .into(),
                    p,
                ),
            )
            .child(
                div()
                    .rounded(px(16.))
                    .border_1()
                    .border_color(p.stroke_soft)
                    .children(rows),
            )
            .into_any_element()
    }

    fn api_key_form(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Step::ApiKey {
            provider,
            name,
            key,
            fields,
        } = &self.step
        else {
            return div().into_any_element();
        };
        let extra: Vec<AnyElement> = fields
            .iter()
            .enumerate()
            .map(|(index, (setting, choice))| {
                let label = if setting.required {
                    field_label(&setting.name)
                } else {
                    if zh() {
                        format!("{}（选填）", field_label(&setting.name))
                    } else {
                        format!("{} (optional)", field_label(&setting.name))
                    }
                };
                let control = match choice {
                    Choice::Text(input) => text_field(input, p).into_any_element(),
                    Choice::Pick(values, picked) => div()
                        .flex()
                        .gap(px(6.))
                        .children(values.iter().map(|value| {
                            let selected = picked.as_ref() == Some(value);
                            let chosen = value.clone();
                            div()
                                .id(SharedString::from(format!("{}-{value}", setting.name)))
                                .h(px(32.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .rounded_full()
                                .border_1()
                                .cursor_pointer()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .map(|s| {
                                    if selected {
                                        s.bg(p.text_strong)
                                            .border_color(p.text_strong)
                                            .text_color(p.on_strong)
                                    } else {
                                        s.border_color(p.stroke_soft).text_color(p.text_strong)
                                    }
                                })
                                .child(value.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Step::ApiKey { fields, .. } = &mut this.step
                                        && let Some((_, Choice::Pick(_, picked))) =
                                            fields.get_mut(index)
                                    {
                                        *picked = (picked.as_ref() != Some(&chosen))
                                            .then(|| chosen.clone());
                                        cx.notify();
                                    }
                                }))
                        }))
                        .into_any_element(),
                };
                field(label, control, p).into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                self.header(
                    if zh() {
                        format!("添加 {} API 密钥", provider.display_name)
                    } else {
                        format!("Add a {} API key", provider.display_name)
                    },
                    tr(
                        "Quotio checks the key with the provider before saving it.",
                        "保存前，Quotio 会向服务商验证密钥。",
                    )
                    .into(),
                    p,
                ),
            )
            .child(field(
                tr("Account name", "账号名称"),
                text_field(name, p),
                p,
            ))
            .child(field(tr("API key", "API 密钥"), text_field(key, p), p))
            .children(extra)
            .into_any_element()
    }

    fn folder_form(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Step::Folder {
            provider,
            name,
            folder,
            candidates,
            ..
        } = &self.step
        else {
            return div().into_any_element();
        };
        let env = provider
            .local_login()
            .and_then(|r| r.config_dir_env.clone())
            .unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.header(
                if zh() { format!("使用其他 {} 账号", provider.display_name) } else { format!("Use another {} login", provider.display_name) },
                if zh() { format!("选择通过 {env} 设置的文件夹。Quotio 仅读取登录信息，不做修改。") } else { format!(
                    "Point at the folder you set with {env}. Quotio reads the login there and never changes it."
                ) },
                p,
            ))
            .child(field(tr("Login folder", "登录目录"), text_field(folder, p), p))
            .child(field(tr("Display name", "显示名称"), text_field(name, p), p))
            .when(!candidates.is_empty(), |s| {
                s.child(
                    div()
                        .rounded(px(16.))
                        .border_1()
                        .border_color(p.stroke_soft)
                        .children(candidates.iter().enumerate().map(|(i, (label, source))| {
                            let source = source.clone();
                            option_row(
                                SharedString::from(format!("candidate-{i}")),
                                icon(IconName::User, 18., p.text_sub),
                                label.clone(),
                                tr("Add this login", "添加此账号").into(),
                                i > 0,
                                p,
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save_folder(Some(source.clone()), window, cx)
                            }))
                        })),
                )
            })
            .into_any_element()
    }

    fn browser_view(&self, p: &Palette) -> AnyElement {
        let Step::Browser {
            provider,
            session,
            code,
        } = &self.step
        else {
            return div().into_any_element();
        };
        let name = provider.display_name.clone();
        let body = match session {
            None if self.error.is_some() => {
                return self.header_only(
                    if zh() {
                        format!("登录 {name}")
                    } else {
                        format!("Sign in to {name}")
                    },
                    p,
                );
            }
            None => div()
                .text_size(px(14.))
                .text_color(p.text_sub)
                .child(tr("Starting sign-in…", "正在启动登录…"))
                .into_any_element(),
            Some(session) if !matches!(session.status.as_str(), "waiting" | "processing") => {
                return self.header_only(
                    if zh() {
                        format!("登录 {name}")
                    } else {
                        format!("Sign in to {name}")
                    },
                    p,
                );
            }
            Some(session) => {
                let url = session.url.clone();
                let copy = url.clone();
                let link = div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button(
                            "open-link",
                            tr("Open sign-in page", "打开登录页"),
                            ButtonKind::Primary,
                            p,
                        )
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                    .child(
                        button(
                            "copy-link",
                            tr("Copy link", "复制链接"),
                            ButtonKind::Secondary,
                            p,
                        )
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            window.push_notification(
                                Notification::info(tr("Link copied.", "已复制链接。")),
                                cx,
                            );
                        }),
                    );
                let waiting = |text: String| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(p.text_soft)
                        .child(icon(IconName::LoaderCircle, 14., p.text_soft))
                        .child(text)
                };
                match session.workflow.as_str() {
                    "device_code" => {
                        let user_code = session.user_code.clone().unwrap_or_default();
                        let copy_code = user_code.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(p.text_sub)
                                    .child(tr("Enter this code on the page that opens:", "请在打开的页面中输入下方代码。")),
                            )
                            .child(
                                div()
                                    .id("user-code")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(10.))
                                    .py(px(14.))
                                    .rounded(px(12.))
                                    .bg(p.bg_weak)
                                    .cursor_pointer()
                                    .child(
                                        div()
                                            .text_size(px(26.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .font_family("monospace")
                                            .text_color(p.text_strong)
                                            .child(user_code),
                                    )
                                    .child(icon(IconName::Copy, 16., p.text_soft))
                                    .on_click(move |_, window, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_code.clone(),
                                        ));
                                        window.push_notification(
                                            Notification::info(tr("Code copied.", "已复制代码。")),
                                            cx,
                                        );
                                    }),
                            )
                            .child(link)
                            .child(waiting(if zh() { format!("等待 {name} 确认…") } else { format!("Waiting for {name} to confirm…") }))
                            .into_any_element()
                    }
                    "manual_code" => div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .text_color(p.text_sub)
                                .child(if zh() { format!("在打开的页面中登录，然后粘贴 {name} 提供的授权码。") } else { format!(
                                    "Sign in on the page that opens, then paste the code {name} shows you."
                                ) }),
                        )
                        .child(link)
                        .child(field(tr("Authorization code", "授权码"), text_field(code, p), p))
                        .into_any_element(),
                    _ => div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .text_color(p.text_sub)
                                .child(if zh() { format!("请在打开的页面中登录。{name} 跳转回来后，Quotio 会自动完成绑定。") } else { format!(
                                    "Sign in on the page that opens. Quotio finishes when {name} sends you back."
                                ) }),
                        )
                        .child(link)
                        .child(waiting(tr("Waiting for the browser…", "正在等待浏览器完成登录…").into()))
                        .into_any_element(),
                }
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                self.header(
                    if zh() {
                        format!("登录 {name}")
                    } else {
                        format!("Sign in to {name}")
                    },
                    tr(
                        "Your password goes only to the provider.",
                        "密码只会提交给服务商。",
                    )
                    .into(),
                    p,
                ),
            )
            .child(body)
            .into_any_element()
    }

    fn scan_view(&self, provider: &Provider, summary: Option<&String>, p: &Palette) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                self.header(
                    if zh() {
                        format!("查找 {} 登录信息", provider.display_name)
                    } else {
                        format!("Scan for {} logins", provider.display_name)
                    },
                    tr(
                        "Quotio looks where the CLI keeps its login. Nothing is uploaded.",
                        "Quotio 会在本机查找命令行工具的登录信息，扫描时不会上传数据。",
                    )
                    .into(),
                    p,
                ),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(p.text_sub)
                    .child(match summary {
                        Some(summary) => summary.clone(),
                        None if self.working => tr("Scanning…", "正在扫描…").into(),
                        None => String::new(),
                    }),
            )
            .into_any_element()
    }

    fn footer(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let primary: Option<(&'static str, StepAction)> = match &self.step {
            Step::ApiKey { .. } => Some((tr("Add account", "添加账号"), Self::save_api_key)),
            Step::Folder { .. } => {
                Some((tr("Add login", "添加登录信息"), |this, window, cx| {
                    this.save_folder(None, window, cx)
                }))
            }
            Step::Browser {
                session: Some(session),
                ..
            } if session.workflow == "manual_code" && session.status == "waiting" => {
                Some((tr("Complete", "完成"), Self::send_code))
            }
            _ => None,
        };
        let done = matches!(
            &self.step,
            Step::Scan {
                summary: Some(_),
                ..
            }
        );
        let retry = matches!(&self.step, Step::Browser { .. }) && self.error.is_some();
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .pt(px(4.))
            .when(!matches!(self.step, Step::Pick), |s| {
                s.child(
                    div()
                        .id("back")
                        .cursor_pointer()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_sub)
                        .child(tr("Back", "返回"))
                        .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
                )
            })
            .child(div().flex_1())
            .when(retry, |s| {
                s.child(
                    button("retry", tr("Try again", "重试"), ButtonKind::Primary, p).on_click(
                        cx.listener(|this, _, window, cx| {
                            if let Step::Browser { provider, .. } = &this.step {
                                let provider = provider.clone();
                                this.browser(provider, window, cx);
                            }
                        }),
                    ),
                )
            })
            .when(done, |s| {
                s.child(
                    button("done", tr("Done", "完成"), ButtonKind::Primary, p)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
            })
            .when_some(primary, |s, (label, action)| {
                s.child(
                    button("primary", label, ButtonKind::Primary, p)
                        .when(self.working, |s| s.opacity(0.5))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !this.working {
                                action(this, window, cx)
                            }
                        })),
                )
            })
    }
}

impl Render for ConnectFlow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let body = match &self.step {
            Step::Pick => self.pick(&p, cx),
            Step::Google => self.google(&p, cx),
            Step::Methods(provider) => {
                let provider = provider.clone();
                self.methods(&provider, &p, cx)
            }
            Step::ApiKey { .. } => self.api_key_form(&p, cx),
            Step::Folder { .. } => self.folder_form(&p, cx),
            Step::Browser { .. } => self.browser_view(&p),
            Step::Scan { provider, summary } => self.scan_view(provider, summary.as_ref(), &p),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(body)
            .when_some(self.error.clone(), |s, error| s.child(note(error, p.error)))
            .child(self.footer(&p, cx))
    }
}

/// A row in the provider and method lists.
fn option_row(
    id: impl Into<gpui_kit::ElementId>,
    leading: impl IntoElement,
    title: String,
    help: String,
    divider: bool,
    p: &Palette,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(16.))
        .py(px(12.))
        .cursor_pointer()
        .hover(|s| s.bg(p.bg_weak))
        .when(divider, |s| s.border_t_1().border_color(p.stroke_soft))
        .child(
            div()
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .bg(p.bg_weak)
                .child(leading),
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
                        .child(title),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(p.text_sub)
                        .child(help),
                ),
        )
        .child(icon(IconName::ChevronRight, 16., p.text_soft))
}

fn methods_summary(provider: &Provider) -> String {
    if cfg!(windows) && provider.id == crate::antigravity::PROVIDER_ID {
        return tr(
            "Google browser sign-in · Antigravity CLI",
            "Google 浏览器登录 · 自动查询反重力额度",
        )
        .into();
    }
    let mut ways = Vec::new();
    if provider.browser_sign_in() {
        ways.push(tr("Browser sign-in", "浏览器登录"));
    }
    if provider.api_key() {
        ways.push(tr("API key", "API 密钥"));
    }
    if provider.local_login().is_some() || provider.scan() {
        ways.push(tr("CLI login", "命令行登录"));
    }
    ways.join(" · ")
}

/// `organization_id` → `Organization ID`.
fn field_label(name: &str) -> String {
    if zh() {
        match name {
            "region" => return "地区".to_owned(),
            "organization" | "organization_id" => return "组织 ID".to_owned(),
            "base_url" => return "基础网址".to_owned(),
            "project" | "project_id" => return "项目 ID".to_owned(),
            "resource_id" => return "资源 ID".to_owned(),
            "domain" => return "域名".to_owned(),
            "endpoint" => return "服务地址".to_owned(),
            _ => {}
        }
    }
    name.split('_')
        .map(|word| match word {
            "id" => "ID".to_owned(),
            "url" => "URL".to_owned(),
            "arn" => "ARN".to_owned(),
            word => capitalize(word),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn sentence(error: &anyhow::Error) -> String {
    format!("{}{}", capitalize(&format!("{error:#}")), tr(".", "。"))
}

fn expand_home(path: &str) -> String {
    match (path.strip_prefix("~"), directories::BaseDirs::new()) {
        (Some(rest), Some(dirs)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            format!("{}{rest}", dirs.home_dir().display())
        }
        _ => path.to_owned(),
    }
}

/// `{registered, failures}` from a discovery report, in words.
pub(super) fn scan_summary(report: &Value) -> String {
    let count = |v: &Value| {
        v.as_array()
            .map_or_else(|| v.as_u64().unwrap_or(0) as usize, Vec::len)
    };
    let registered = count(&report["registered"]);
    let failures = count(&report["failures"]);
    let found = match registered {
        0 => tr("No new logins found.", "未发现新账号。").to_owned(),
        1 => tr("Added 1 login.", "已添加 1 个账号。").to_owned(),
        n => {
            if zh() {
                format!("已添加 {n} 个账号。")
            } else {
                format!("Added {n} logins.")
            }
        }
    };
    match failures {
        0 => found,
        n => {
            if zh() {
                format!("{found}有 {n} 个账号无法读取。")
            } else {
                format!("{found} {n} could not be read.")
            }
        }
    }
}

/// Connecting a provider the user paused, or one the host does not track, turns
/// tracking on, as on macOS.
async fn ensure_tracked(host: &Arc<dyn HostClient>, provider: &str) -> Result<()> {
    let settings = host.call(Method::GET, "/v2/settings".into(), None).await?;
    let list = |key: &str| -> Vec<String> {
        settings[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    };
    let mut disabled = list("disabled_providers");
    let mut enabled = list("enabled_providers");
    let is_disabled = disabled.iter().any(|p| p == provider);
    let is_enabled = enabled.iter().any(|p| p == provider);
    if is_enabled && !is_disabled {
        return Ok(());
    }
    disabled.retain(|p| p != provider);
    if !is_enabled {
        enabled.push(provider.to_owned());
    }
    let revision = settings["revision"]
        .as_str()
        .context(tr("settings without revision", "设置中缺少版本号"))?;
    host.call(
        Method::PATCH,
        "/v2/settings".into(),
        Some(json!({
            "revision": revision,
            "enabled_providers": enabled,
            "disabled_providers": disabled,
        })),
    )
    .await?;
    Ok(())
}
