//! Account state and settings detail view.

use super::settings::{card, row, section, section_with_heading};
use super::*;
use crate::cloud_account::{
    BrowserFlow, Cloud, Error, LocalHost, Login, PrimaryIdentity, Provider, Session,
};
use gpui_kit::{assets::IconName, base::StyledExt};
use std::sync::Arc;
use url::Url;

#[derive(Clone)]
enum Status {
    Unknown,
    SignedOut,
    Browser(Login),
    SignedIn(Session),
    Binding(Session, Login),
}

#[derive(Clone, Copy)]
enum Action {
    Refresh,
    SignIn,
    Bind(Provider),
    SetPrimary(Provider),
    CheckBrowser,
    ReopenBrowser,
    CancelBrowser,
    Claim,
    SignOut,
}

enum Outcome {
    Status(Box<Status>),
    Pending,
    Claimed(String),
    PrimaryUpdated(PrimaryIdentity),
    BrowserOpened,
}

pub(super) enum AccountEvent {
    OpenSettings,
}

#[derive(Debug, PartialEq, Eq)]
enum Activation {
    OpenSettings,
    StartSignIn,
    RefreshThenActivate,
    DeferUntilRefreshFinishes,
    Noop,
}

pub(super) struct Account {
    origin: Option<Url>,
    local_host: Option<LocalHost>,
    status: Status,
    busy: bool,
    problem: Option<Error>,
    pending: bool,
    pending_activate: bool,
    open_settings_on_error: bool,
    poll: Option<Task<()>>,
    avatar_url: Option<String>,
    avatar_image: Option<Arc<RenderImage>>,
    avatar_task: Option<Task<()>>,
}

impl EventEmitter<AccountEvent> for Account {}

impl Account {
    pub(super) fn new(local_host: Option<LocalHost>) -> Self {
        let origin = crate::cloud_account::configured_origin();
        if let Some(origin) = &origin {
            log::debug!(
                "cloud account service origin: {}",
                origin.origin().ascii_serialization()
            );
        }
        Self {
            origin,
            local_host,
            status: Status::Unknown,
            busy: false,
            problem: None,
            pending: false,
            pending_activate: false,
            open_settings_on_error: false,
            poll: None,
            avatar_url: None,
            avatar_image: None,
            avatar_task: None,
        }
    }

    pub(super) fn activate_entry(&mut self, cx: &mut Context<Self>) {
        match activation_for_status(&self.status, self.busy) {
            Activation::OpenSettings => cx.emit(AccountEvent::OpenSettings),
            Activation::StartSignIn => {
                self.open_settings_on_error = true;
                self.dispatch(Action::SignIn, cx);
            }
            Activation::RefreshThenActivate => {
                self.pending_activate = true;
                self.dispatch(Action::Refresh, cx);
            }
            Activation::DeferUntilRefreshFinishes => {
                self.pending_activate = true;
            }
            Activation::Noop => {}
        }
    }

    pub(super) fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Unknown) {
            self.dispatch(Action::Refresh, cx);
        }
    }

    pub(super) fn check_browser_if_pending(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Browser(_)) {
            self.dispatch(Action::CheckBrowser, cx);
        }
    }

    pub(super) fn menu_label(&self, locale: Locale) -> SharedString {
        menu_label_for_status(&self.status, locale)
    }

    pub(super) fn titlebar_tooltip(&self, locale: Locale) -> SharedString {
        titlebar_tooltip_for_status(&self.status, locale)
    }

    pub(super) fn is_signed_in(&self) -> bool {
        matches!(self.status, Status::SignedIn(_) | Status::Binding(_, _))
    }

    pub(super) fn display_name(&self) -> Option<&str> {
        match &self.status {
            Status::SignedIn(session) | Status::Binding(session, _) => session.display_name(),
            _ => None,
        }
    }

    pub(super) fn avatar_image(&self) -> Option<Arc<RenderImage>> {
        self.avatar_image.clone()
    }

    pub(super) fn sidebar_summary(&self, locale: Locale) -> (SharedString, SharedString) {
        sidebar_summary_for_status(&self.status, self.busy, locale)
    }

    fn sync_avatar(&mut self, cx: &mut Context<Self>) {
        let desired_url = match &self.status {
            Status::SignedIn(session) | Status::Binding(session, _) => session.avatar_url.clone(),
            _ => None,
        };
        if desired_url == self.avatar_url {
            return;
        }
        self.avatar_url = desired_url.clone();
        self.avatar_image = None;
        self.avatar_task = None;
        let Some(url) = desired_url else {
            return;
        };
        let fetch_url = url.clone();
        let task = cx.background_spawn(async move {
            let bytes = crate::cloud_account::fetch_avatar_bytes(&fetch_url)?;
            decode_avatar_image(&bytes)
        });
        self.avatar_task = Some(cx.spawn(async move |this, cx| {
            let image = task.await;
            let _ = this.update(cx, |account, cx| {
                if account.avatar_url.as_deref() == Some(url.as_str()) {
                    account.avatar_image = image;
                    account.avatar_task = None;
                    cx.notify();
                }
            });
        }));
    }

    fn dispatch(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(origin) = self.origin.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        self.poll = None;
        self.problem = None;
        self.pending = false;
        if matches!(action, Action::CancelBrowser) {
            self.status = match &self.status {
                Status::Browser(_) => Status::SignedOut,
                Status::Binding(session, _) => Status::SignedIn(session.clone()),
                _ => return,
            };
            cx.notify();
            return;
        }
        self.busy = true;
        let status = self.status.clone();
        let host = self.local_host.clone();
        let task = cx.background_spawn(async move { perform(&origin, status, host, action) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |account, cx| {
                account.busy = false;
                let succeeded = result.is_ok();
                match result {
                    Ok(Outcome::Status(status)) => account.status = *status,
                    Ok(Outcome::Pending) => account.pending = true,
                    Ok(Outcome::BrowserOpened) => {}
                    Ok(Outcome::Claimed(endpoint)) => {
                        if let Status::SignedIn(session) = &mut account.status
                            && !session.hosts.contains(&endpoint)
                        {
                            session.hosts.push(endpoint);
                            session.hosts.sort();
                        }
                    }
                    Ok(Outcome::PrimaryUpdated(updated)) => {
                        if let Status::SignedIn(session) = &mut account.status {
                            session.apply_primary(updated);
                        }
                    }
                    Err(error) => {
                        if matches!(error, Error::SessionRefreshNeeded)
                            || (error == Error::Unauthorized
                                && !matches!(account.status, Status::Browser(_)))
                        {
                            account.status = Status::Unknown;
                        } else if matches!(action, Action::CheckBrowser)
                            && !matches!(error, Error::Connection | Error::RateLimited)
                        {
                            account.status = match &account.status {
                                Status::Browser(_) => Status::SignedOut,
                                Status::Binding(session, _) => Status::SignedIn(session.clone()),
                                _ => unreachable!("browser check requires a pending transaction"),
                            };
                        }
                        account.problem = Some(error);
                    }
                }
                if let Status::Browser(login) = &account.status {
                    let id = login.id();
                    let timer = cx
                        .background_executor()
                        .timer(std::time::Duration::from_secs(4));
                    account.poll = Some(cx.spawn(async move |this, cx| {
                        timer.await;
                        let _ = this.update(cx, |account, cx| {
                            if matches!(&account.status, Status::Browser(login) if login.id() == id)
                            {
                                account.dispatch(Action::CheckBrowser, cx);
                            }
                        });
                    }));
                }
                if matches!(action, Action::Refresh)
                    && std::mem::take(&mut account.pending_activate)
                {
                    if succeeded && matches!(account.status, Status::SignedOut) {
                        account.open_settings_on_error = true;
                        account.dispatch(Action::SignIn, cx);
                    } else {
                        cx.emit(AccountEvent::OpenSettings);
                    }
                } else if matches!(action, Action::SignIn)
                    && std::mem::take(&mut account.open_settings_on_error)
                    && !succeeded
                {
                    cx.emit(AccountEvent::OpenSettings);
                }
                account.sync_avatar(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn browser(login: &Login) -> Result<(), Error> {
    meerkat::jump::open_url(login.browser_url().as_str()).map_err(|_| Error::Browser)
}

fn perform(
    origin: &Url,
    status: Status,
    host: Option<LocalHost>,
    action: Action,
) -> Result<Outcome, Error> {
    let cloud = Cloud::new(origin)?;
    match (action, status) {
        (Action::Refresh, _) => Ok(Outcome::Status(Box::new(
            cloud.restore()?.map_or(Status::SignedOut, Status::SignedIn),
        ))),
        (Action::SignIn, Status::SignedOut) => {
            let login = cloud.start()?;
            browser(&login)?;
            Ok(Outcome::Status(Box::new(Status::Browser(login))))
        }
        (Action::CheckBrowser, Status::Browser(login)) => {
            Ok(cloud.finish(&login)?.map_or(Outcome::Pending, |session| {
                Outcome::Status(Box::new(Status::SignedIn(session)))
            }))
        }
        (Action::ReopenBrowser, Status::Browser(login)) => {
            browser(&login)?;
            Ok(Outcome::BrowserOpened)
        }
        (Action::Bind(provider), Status::SignedIn(session)) => {
            let login = cloud.start_binding(&session, provider)?;
            browser(&login)?;
            Ok(Outcome::Status(Box::new(Status::Binding(session, login))))
        }
        (Action::CheckBrowser, Status::Binding(mut session, login)) => {
            let Some(provider) = cloud.finish_binding(&session, &login)? else {
                return Ok(Outcome::Pending);
            };
            if let Ok(Some(refreshed)) = cloud.restore() {
                return Ok(Outcome::Status(Box::new(Status::SignedIn(refreshed))));
            }
            let providers = session.providers.get_or_insert_with(Vec::new);
            if !providers.contains(&provider) {
                providers.push(provider);
            }
            Ok(Outcome::Status(Box::new(Status::SignedIn(session))))
        }
        (Action::SetPrimary(provider), Status::SignedIn(session)) => {
            let updated = cloud.set_primary_identity(&session, provider)?;
            Ok(Outcome::PrimaryUpdated(updated))
        }
        (Action::Claim, Status::SignedIn(session)) => {
            let host = host.ok_or(Error::HostUnavailable)?;
            cloud.claim(&session, &host).map(Outcome::Claimed)
        }
        (Action::SignOut, Status::SignedIn(session)) => {
            cloud.logout(&session)?;
            Ok(Outcome::Status(Box::new(Status::SignedOut)))
        }
        _ => Err(Error::InvalidReply),
    }
}

fn problem(error: Error, locale: Locale) -> String {
    match error {
        Error::Connection => locale.text("Could not reach the account service.", "无法连接账号服务。"),
        Error::InvalidReply => locale.text("The account service returned an invalid response.", "账号服务返回了无效响应。"),
        Error::Unauthorized => locale.text("Your session expired. Refresh the account to sign in again.", "会话已失效。请刷新账号后重新登录。"),
        Error::ChallengeExpired => locale.text("The request expired. Try again.", "请求已过期，请重试。"),
        Error::Conflict => locale.text("This Host already belongs to another account.", "此 Host 已归属其他账号。"),
        Error::IdentityConflict => locale.text("This sign-in method is already linked to an account, or this account already has a different identity for it.", "此登录身份已绑定其他账号，或当前账号已绑定同平台的另一身份。"),
        Error::AuthorizationDenied => locale.text("Authorization was declined. Try again to continue.", "授权已拒绝，请重试。"),
        Error::UnionIdUnavailable => locale.text("WeChat could not identify your account. Try again.", "微信未返回账号标识，请重试。"),
        Error::ProviderUnavailable => locale.text("This sign-in method is currently unavailable. Try again later.", "此登录方式暂不可用，请稍后重试。"),
        Error::RateLimited => locale.text("Too many requests. Wait a moment and try again.", "请求过于频繁，请稍后重试。"),
        Error::SessionRefreshNeeded => locale.text("Login was saved. Refresh the account to load it.", "登录会话已保存。请刷新以加载账号。"),
        Error::Credentials => locale.text("Could not access the saved account session.", "无法访问已保存的账号会话。"),
        Error::HostUnavailable => locale.text("This Host’s endpoint is unavailable. Set up its remote control and update the Host if needed.", "无法读取这台 Host 的 endpoint。请设置远程控制，必要时更新 Host。"),
        Error::HostSigning => locale.text("This Host refused to sign the claim.", "这台 Host 拒绝签署认领请求。"),
        Error::Browser => locale.text("Could not open the system browser.", "无法打开系统浏览器。"),
        Error::Status(code) => return if locale == Locale::Chinese {
            format!("账号服务请求失败（HTTP {code}）。")
        } else {
            format!("Account service request failed (HTTP {code}).")
        },
    }
    .into()
}

fn activation_for_status(status: &Status, busy: bool) -> Activation {
    match status {
        Status::SignedIn(_) | Status::Binding(_, _) | Status::Browser(_) => {
            Activation::OpenSettings
        }
        Status::SignedOut => {
            if busy {
                Activation::Noop
            } else {
                Activation::StartSignIn
            }
        }
        Status::Unknown => {
            if busy {
                Activation::DeferUntilRefreshFinishes
            } else {
                Activation::RefreshThenActivate
            }
        }
    }
}

fn provider_label(provider: Provider, locale: Locale) -> &'static str {
    match provider {
        Provider::Github => "GitHub",
        Provider::Wechat => locale.text("WeChat", "微信"),
        Provider::Apple => "Apple",
    }
}

fn initial_char(name: Option<&str>) -> Option<String> {
    let first = name?.trim().chars().next()?;
    Some(first.to_uppercase().collect())
}

fn decode_avatar_image(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let decoded = image::load_from_memory(bytes).ok()?;
    let resized = if decoded.width() > 128 || decoded.height() > 128 {
        decoded.resize_to_fill(128, 128, image::imageops::FilterType::Triangle)
    } else {
        decoded
    };
    let mut pixels = resized.to_rgba8();
    // RenderImage expects BGRA pixels.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

fn menu_label_for_status(status: &Status, locale: Locale) -> SharedString {
    match status {
        Status::Unknown => locale.text("Account…", "账号…").into(),
        Status::SignedOut => locale.text("Sign in…", "登录账号…").into(),
        Status::Browser(_) => locale.text("Signing in…", "正在登录账号…").into(),
        Status::SignedIn(session) | Status::Binding(session, _) => {
            if let Some(name) = session.display_name() {
                format!("{name}…").into()
            } else {
                locale
                    .text("Account (Signed in)…", "账号（已登录）…")
                    .into()
            }
        }
    }
}

fn titlebar_tooltip_for_status(status: &Status, locale: Locale) -> SharedString {
    match status {
        Status::Unknown => locale.text("Account", "账号").into(),
        Status::SignedOut => locale.text("Sign in to account", "登录账号").into(),
        Status::Browser(_) => locale.text("Signing in…", "正在登录账号…").into(),
        Status::SignedIn(session) | Status::Binding(session, _) => {
            if let Some(name) = session.display_name() {
                if locale == Locale::Chinese {
                    format!("{name}（已登录）").into()
                } else {
                    format!("{name} (Signed in)").into()
                }
            } else {
                locale.text("Account (Signed in)", "账号（已登录）").into()
            }
        }
    }
}

fn sidebar_summary_for_status(
    status: &Status,
    busy: bool,
    locale: Locale,
) -> (SharedString, SharedString) {
    match status {
        Status::Unknown => (
            locale.text("Account", "账号").into(),
            if busy {
                locale.text("Checking status…", "正在检查状态…").into()
            } else {
                locale.text("Manage account", "管理账号").into()
            },
        ),
        Status::SignedOut => (
            locale.text("Sign in", "登录账号").into(),
            locale
                .text(
                    "Claim Hosts and sync sign-in methods",
                    "认领 Host 与管理登录方式",
                )
                .into(),
        ),
        Status::Browser(_) => (
            locale.text("Signing in…", "正在登录…").into(),
            locale
                .text("Waiting for browser authorization", "等待浏览器授权")
                .into(),
        ),
        Status::SignedIn(session) | Status::Binding(session, _) => {
            let title: SharedString = session
                .display_name()
                .map(SharedString::from)
                .unwrap_or_else(|| locale.text("Account", "账号").into());
            let prefix = session
                .primary_provider
                .map(|provider| provider_label(provider, locale))
                .unwrap_or_else(|| locale.text("Signed in", "已登录"));
            let subtitle = match session.hosts.len() {
                0 => {
                    if session.primary_provider.is_some() {
                        format!("{prefix} · {}", locale.text("Signed in", "已登录")).into()
                    } else {
                        locale.text("Signed in", "已登录").into()
                    }
                }
                1 => {
                    if locale == Locale::Chinese {
                        format!("{prefix} · 1 台 Host").into()
                    } else {
                        format!("{prefix} · 1 Host").into()
                    }
                }
                count => {
                    if locale == Locale::Chinese {
                        format!("{prefix} · {count} 台 Host").into()
                    } else {
                        format!("{prefix} · {count} Hosts").into()
                    }
                }
            };
            (title, subtitle)
        }
    }
}

pub(super) fn avatar_badge_view(
    image: Option<Arc<RenderImage>>,
    name: Option<&str>,
    signed_in: bool,
    size_px: f32,
    cx: &App,
) -> Div {
    if let Some(image) = image {
        return div()
            .size(px(size_px))
            .flex_none()
            .rounded_full()
            .overflow_hidden()
            .bg(cx.theme().secondary)
            .child(
                img(image)
                    .size_full()
                    .rounded_full()
                    .object_fit(ObjectFit::Cover),
            );
    }
    let icon_size = size_px * 0.48;
    let (bg, fg) = if signed_in {
        (cx.theme().success.opacity(0.14), cx.theme().success)
    } else {
        (cx.theme().secondary, cx.theme().muted_foreground)
    };
    let badge = div()
        .size(px(size_px))
        .flex_none()
        .rounded_full()
        .bg(bg)
        .flex()
        .items_center()
        .justify_center();
    if signed_in && let Some(initial) = initial_char(name) {
        badge
            .text_size(px((size_px * 0.42).max(11.)))
            .font_semibold()
            .text_color(fg)
            .child(initial)
    } else {
        badge.child(Icon::new(IconName::User).size(px(icon_size)).text_color(fg))
    }
}

fn avatar_badge(signed_in: bool, size_px: f32, cx: &App) -> Div {
    avatar_badge_view(None, None, signed_in, size_px, cx)
}

pub(super) fn render_content(
    account_entity: &Entity<Account>,
    locale: Locale,
    cx: &App,
) -> impl IntoElement {
    let account = account_entity.read(cx);
    let muted = cx.theme().muted_foreground;
    let button = |id, label, action, primary| {
        let account = account_entity.clone();
        let button = Button::new(id)
            .small()
            .label(label)
            .disabled(account.read(cx).busy);
        let button = if primary {
            button.primary()
        } else {
            button.outline()
        };
        button.on_click(move |_, _, cx| {
            account.update(cx, |account, cx| account.dispatch(action, cx))
        })
    };
    if account.origin.is_none() {
        return card(cx)
            .p_4()
            .text_sm()
            .text_color(muted)
            .child(locale.text(
                "This build has no account service address configured.",
                "此构建尚未配置账号服务地址。",
            ));
    }

    let mut page = div().flex().flex_col().gap_6().min_w_0();

    let overview = match &account.status {
        Status::Unknown => card(cx).p_4().gap_4().child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(avatar_badge(false, 44., cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().text_sm().font_semibold().child(if account.busy {
                            locale.text("Checking account status…", "正在检查账号状态…")
                        } else {
                            locale.text("Account status unavailable", "尚未加载账号状态")
                        }))
                        .child(div().text_xs().text_color(muted).child(locale.text(
                            "Refresh to load your current sign-in status.",
                            "刷新以获取当前登录状态。",
                        ))),
                )
                .when(!account.busy, |header| {
                    header.child(button(
                        "cloud-refresh",
                        locale.text("Refresh", "刷新"),
                        Action::Refresh,
                        true,
                    ))
                }),
        ),
        Status::SignedOut => card(cx)
            .p_4()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(avatar_badge(false, 44., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .child(locale.text("Sign in to Meerkat", "登录 Meerkat 账号")),
                            )
                            .child(div().text_xs().text_color(muted).child(locale.text(
                                "Claim this computer’s Host and manage your linked sign-in methods.",
                                "登录后可认领本机 Host，并管理已绑定的登录方式。",
                            ))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(button(
                        "cloud-login",
                        locale.text("Sign in", "登录账号"),
                        Action::SignIn,
                        true,
                    ))
                    .child(button(
                        "cloud-refresh",
                        locale.text("Refresh", "刷新"),
                        Action::Refresh,
                        false,
                    )),
            ),
        Status::Browser(login) | Status::Binding(_, login) => {
            let flow = login.flow();
            let (title, instructions, finish) = match flow {
                BrowserFlow::SignIn => (
                    locale.text("Continue in browser", "请在浏览器中继续登录"),
                    locale.text(
                        "Choose a sign-in method in your browser. Meerkat will sign in automatically.",
                        "请在浏览器选择登录方式，授权后 Meerkat 将自动完成登录。",
                    ),
                    locale.text("Check now", "立即检查"),
                ),
                BrowserFlow::Bind(Provider::Github) => (
                    locale.text("Link GitHub", "绑定 GitHub"),
                    locale.text(
                        "Authorize GitHub in your browser, then return here to finish linking.",
                        "请在浏览器中授权 GitHub，然后返回这里完成绑定。",
                    ),
                    locale.text("Finish linking", "完成绑定"),
                ),
                BrowserFlow::Bind(Provider::Wechat) => (
                    locale.text("Link WeChat", "绑定微信"),
                    locale.text(
                        "Scan the code in your browser with WeChat, then return here to finish linking.",
                        "请用微信扫描浏览器中的二维码，然后返回这里完成绑定。",
                    ),
                    locale.text("Finish linking", "完成绑定"),
                ),
                BrowserFlow::Bind(Provider::Apple) => (
                    locale.text("Link Apple", "绑定 Apple"),
                    locale.text(
                        "Authorize Apple in your browser, then return here to finish linking.",
                        "请在浏览器中授权 Apple，然后返回这里完成绑定。",
                    ),
                    locale.text("Finish linking", "完成绑定"),
                ),
            };
            card(cx)
                .p_4()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(avatar_badge(matches!(flow, BrowserFlow::Bind(_)), 44., cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .child(div().text_sm().font_semibold().child(title))
                                .child(div().text_xs().text_color(muted).child(instructions)),
                        ),
                )
                .when(account.pending, |card| {
                    card.child(
                        div()
                            .rounded(px(6.))
                            .bg(cx.theme().secondary)
                            .px_3()
                            .py_2()
                            .text_xs()
                            .text_color(muted)
                            .child(locale.text(
                                "Browser authorization is still pending.",
                                "浏览器授权尚未完成。",
                            )),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(button("cloud-check", finish, Action::CheckBrowser, true))
                        .when(matches!(flow, BrowserFlow::SignIn), |actions| {
                            actions.child(
                                button(
                                    "cloud-reopen",
                                    locale.text("Open browser", "打开浏览器"),
                                    Action::ReopenBrowser,
                                    false,
                                )
                                .icon(IconName::SquareArrowOutUpRight),
                            )
                        })
                        .child(button(
                            "cloud-cancel",
                            locale.text("Cancel", "取消"),
                            Action::CancelBrowser,
                            false,
                        )),
                )
        }
        Status::SignedIn(session) => {
            let account_id = session.account.to_string();
            let copy_id = account_id.clone();
            let title: SharedString = session
                .display_name()
                .map(SharedString::from)
                .unwrap_or_else(|| locale.text("Signed in", "已登录").into());
            let status_badge: SharedString = match session.primary_provider {
                Some(provider) => {
                    let provider_name = provider_label(provider, locale);
                    if locale == Locale::Chinese {
                        format!("主显示：{provider_name}").into()
                    } else {
                        format!("Primary: {provider_name}").into()
                    }
                }
                None => locale.text("Active", "有效").into(),
            };
            card(cx).p_4().gap_3().child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(avatar_badge_view(
                                account.avatar_image(),
                                session.display_name(),
                                true,
                                44.,
                                cx,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .child(title),
                                            )
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .rounded_full()
                                                    .bg(cx.theme().success.opacity(0.12))
                                                    .px_2()
                                                    .py(px(1.))
                                                    .text_xs()
                                                    .text_color(cx.theme().success)
                                                    .child(
                                                        div()
                                                            .size(px(6.))
                                                            .rounded_full()
                                                            .bg(cx.theme().success),
                                                    )
                                                    .child(status_badge),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_xs()
                                                    .font_family(monospace_font())
                                                    .text_color(muted)
                                                    .child(account_id),
                                            )
                                            .child(
                                                Button::new("copy-account-id")
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Copy)
                                                    .tooltip(locale.text(
                                                        "Copy account ID",
                                                        "复制账号 ID",
                                                    ))
                                                    .accessibility_label(locale.text(
                                                        "Copy account ID",
                                                        "复制账号 ID",
                                                    ))
                                                    .on_click(move |_, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                copy_id.clone(),
                                                            ),
                                                        )
                                                    }),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(button(
                                "cloud-refresh",
                                locale.text("Refresh", "刷新"),
                                Action::Refresh,
                                false,
                            ))
                            .child(button(
                                "cloud-logout",
                                locale.text("Sign out", "退出登录"),
                                Action::SignOut,
                                false,
                            )),
                    ),
            )
        }
    };

    page = page.child(overview);

    if let Some(error) = account.problem {
        page = page.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(8.))
                .border_1()
                .border_color(cx.theme().danger.opacity(0.35))
                .bg(cx.theme().danger.opacity(0.08))
                .px_3()
                .py_2p5()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(Icon::new(IconName::Info).size(px(14.)).flex_none())
                .child(div().flex_1().min_w_0().child(problem(error, locale))),
        );
    }

    if let Status::SignedIn(session) = &account.status {
        let provider_rows = match &session.providers {
            Some(providers) => {
                let provider_row = |provider: Provider,
                                    bind_id: &'static str,
                                    primary_id: &'static str,
                                    name: &'static str,
                                    bind_label: &'static str| {
                    let linked = providers.contains(&provider);
                    let identity = session.identity(provider);
                    let is_primary = linked
                        && (identity.is_some_and(|item| item.is_primary)
                            || session.primary_provider == Some(provider));
                    let subtitle: SharedString = if linked {
                        let identity_name = identity.and_then(|item| item.display_name.as_deref());
                        match (identity_name, is_primary) {
                            (Some(display), true) => format!(
                                "{display} · {}",
                                locale.text("Primary display identity", "当前主显示身份")
                            )
                            .into(),
                            (Some(display), false) => display.to_owned().into(),
                            (None, true) => locale
                                .text("Primary display identity", "当前主显示身份")
                                .into(),
                            (None, false) => locale
                                .text("Can be used to sign in to this account", "可用于登录此账号")
                                .into(),
                        }
                    } else {
                        locale.text("Not linked", "尚未绑定").into()
                    };
                    row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .child(div().text_sm().child(name))
                                .child(
                                    div().truncate().text_xs().text_color(muted).child(subtitle),
                                ),
                        )
                        .child(if is_primary {
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap_1()
                                .rounded_full()
                                .bg(cx.theme().success.opacity(0.12))
                                .px_2p5()
                                .py(px(3.))
                                .text_xs()
                                .text_color(cx.theme().success)
                                .child(Icon::new(IconName::Check).size(px(12.)))
                                .child(locale.text("Primary", "当前主账号"))
                                .into_any_element()
                        } else if linked {
                            button(
                                primary_id,
                                locale.text("Set as primary", "设为主账号"),
                                Action::SetPrimary(provider),
                                false,
                            )
                            .into_any_element()
                        } else {
                            button(bind_id, bind_label, Action::Bind(provider), false)
                                .into_any_element()
                        })
                };
                vec![
                    provider_row(
                        Provider::Github,
                        "cloud-bind-github",
                        "cloud-primary-github",
                        "GitHub",
                        locale.text("Link GitHub", "绑定 GitHub"),
                    ),
                    provider_row(
                        Provider::Wechat,
                        "cloud-bind-wechat",
                        "cloud-primary-wechat",
                        locale.text("WeChat", "微信"),
                        locale.text("Link WeChat", "绑定微信"),
                    ),
                    provider_row(
                        Provider::Apple,
                        "cloud-bind-apple",
                        "cloud-primary-apple",
                        "Apple",
                        locale.text("Link Apple", "绑定 Apple"),
                    ),
                ]
            }
            None => {
                vec![
                    row()
                        .child(div().flex_1().min_w_0().text_sm().text_color(muted).child(
                            locale.text(
                                "Could not load linked sign-in methods.",
                                "无法加载已绑定的登录方式。",
                            ),
                        ))
                        .child(button(
                            "cloud-retry-providers",
                            locale.text("Retry", "重试"),
                            Action::Refresh,
                            false,
                        )),
                ]
            }
        };

        page = page.child(section(
            locale.text("Sign-in methods", "登录方式"),
            provider_rows,
            cx,
        ));

        let host_count = session.hosts.len();
        let hosts_heading_text = if host_count == 0 {
            locale.text("Owned Hosts", "已认领的 Host").to_owned()
        } else if locale == Locale::Chinese {
            format!("已认领的 Host · {host_count}")
        } else {
            format!("Owned Hosts · {host_count}")
        };
        let hosts_heading = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_1()
            .child(div().text_sm().font_semibold().child(hosts_heading_text))
            .when(account.local_host.is_some(), |heading| {
                heading.child(button(
                    "cloud-claim",
                    locale.text("Claim this Host", "认领本机 Host"),
                    Action::Claim,
                    false,
                ))
            });

        let hosts_rows = if session.hosts.is_empty() {
            vec![
                row().child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_sm()
                                .child(locale.text("No Hosts claimed yet", "还没有认领 Host")),
                        )
                        .child(div().text_xs().text_color(muted).child(locale.text(
                            "Claim this computer’s Host to associate it with your account.",
                            "认领本机 Host 后即可将当前电脑关联到你的账号。",
                        ))),
                ),
            ]
        } else {
            let owner = account_entity.downgrade();
            let list = uniform_list("cloud-hosts", host_count, move |range, _, cx| {
                let Some(owner) = owner.upgrade() else {
                    return Vec::new();
                };
                let Status::SignedIn(session) = &owner.read(cx).status else {
                    return Vec::new();
                };
                let border = cx.theme().border;
                let muted = cx.theme().muted_foreground;
                range
                    .filter_map(|index| session.hosts.get(index).map(|host| (index, host)))
                    .map(|(index, host)| {
                        let label = format!("{}…{}", &host[..16], &host[48..]);
                        let host = host.clone();
                        div()
                            .h(px(44.))
                            .px_4()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .when(index > 0, |row| row.border_t_1().border_color(border))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .child(
                                        Icon::new(IconName::Server)
                                            .size(px(14.))
                                            .text_color(muted)
                                            .flex_none(),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .font_family(monospace_font())
                                            .child(label),
                                    ),
                            )
                            .child(
                                Button::new(SharedString::from(format!("copy-{host}")))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Copy)
                                    .label(locale.text("Copy", "复制"))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            host.clone(),
                                        ))
                                    }),
                            )
                    })
                    .collect()
            })
            .h(px((host_count.min(6) * 44) as f32));
            vec![div().child(list)]
        };

        page = page.child(section_with_heading(hosts_heading, hosts_rows, cx));
    }

    if account.busy {
        page = page.child(
            div()
                .px_1()
                .flex()
                .items_center()
                .justify_end()
                .gap_3()
                .text_xs()
                .text_color(muted)
                .child(locale.text("Working…", "正在处理…")),
        );
    }
    page
}

#[cfg(test)]
mod tests {
    use super::{
        Activation, Status, activation_for_status, menu_label_for_status,
        sidebar_summary_for_status, titlebar_tooltip_for_status,
    };
    use meerkat_presentation::language::Locale;

    #[test]
    fn menu_label_reflects_known_account_status() {
        assert_eq!(
            menu_label_for_status(&Status::Unknown, Locale::English),
            "Account…"
        );
        assert_eq!(
            menu_label_for_status(&Status::Unknown, Locale::Chinese),
            "账号…"
        );
        assert_eq!(
            menu_label_for_status(&Status::SignedOut, Locale::English),
            "Sign in…"
        );
        assert_eq!(
            menu_label_for_status(&Status::SignedOut, Locale::Chinese),
            "登录账号…"
        );
        let mut session = crate::cloud_account::Session::test_signed_in();
        assert_eq!(
            menu_label_for_status(&Status::SignedIn(session.clone()), Locale::English),
            "Account (Signed in)…"
        );
        assert_eq!(
            menu_label_for_status(&Status::SignedIn(session.clone()), Locale::Chinese),
            "账号（已登录）…"
        );
        session.name = Some("Octocat".into());
        assert_eq!(
            menu_label_for_status(&Status::SignedIn(session.clone()), Locale::English),
            "Octocat…"
        );
        assert_eq!(
            menu_label_for_status(&Status::SignedIn(session), Locale::Chinese),
            "Octocat…"
        );
    }

    #[test]
    fn sidebar_summary_and_titlebar_tooltip_reflect_status() {
        assert_eq!(
            titlebar_tooltip_for_status(&Status::SignedOut, Locale::Chinese),
            "登录账号"
        );
        let mut session = crate::cloud_account::Session::test_signed_in();
        assert_eq!(
            titlebar_tooltip_for_status(&Status::SignedIn(session.clone()), Locale::Chinese),
            "账号（已登录）"
        );
        assert_eq!(
            sidebar_summary_for_status(&Status::SignedIn(session.clone()), false, Locale::Chinese),
            ("账号".into(), "已登录".into())
        );
        session.name = Some("The Octocat".into());
        session.primary_provider = Some(crate::cloud_account::Provider::Github);
        assert_eq!(
            titlebar_tooltip_for_status(&Status::SignedIn(session.clone()), Locale::Chinese),
            "The Octocat（已登录）"
        );
        assert_eq!(
            sidebar_summary_for_status(&Status::SignedIn(session.clone()), false, Locale::Chinese),
            ("The Octocat".into(), "GitHub · 已登录".into())
        );
        session.hosts.push("a".repeat(64));
        session.hosts.push("b".repeat(64));
        assert_eq!(
            sidebar_summary_for_status(&Status::SignedIn(session), false, Locale::Chinese),
            ("The Octocat".into(), "GitHub · 2 台 Host".into())
        );
    }

    #[test]
    fn activation_routes_signed_out_to_sign_in_and_signed_in_to_settings() {
        assert_eq!(
            activation_for_status(&Status::SignedOut, false),
            Activation::StartSignIn
        );
        assert_eq!(
            activation_for_status(&Status::SignedOut, true),
            Activation::Noop
        );
        assert_eq!(
            activation_for_status(&Status::Unknown, false),
            Activation::RefreshThenActivate
        );
        assert_eq!(
            activation_for_status(&Status::Unknown, true),
            Activation::DeferUntilRefreshFinishes
        );
        let session = crate::cloud_account::Session::test_signed_in();
        assert_eq!(
            activation_for_status(&Status::SignedIn(session), false),
            Activation::OpenSettings
        );
    }
}
