//! Account dialog. The view dispatches actions to the account model.

use super::*;
use crate::cloud_account::{BrowserFlow, Cloud, Error, LocalHost, Login, Provider, Session};
use gpui_kit::component::WindowExt;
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
    BrowserOpened,
}

pub(super) struct Account {
    origin: Option<Url>,
    local_host: Option<LocalHost>,
    status: Status,
    busy: bool,
    problem: Option<Error>,
    pending: bool,
    poll: Option<Task<()>>,
}

impl Account {
    pub(super) fn new(local_host: Option<LocalHost>) -> Self {
        Self {
            origin: crate::cloud_account::configured_origin(),
            local_host,
            status: Status::Unknown,
            busy: false,
            problem: None,
            pending: false,
            poll: None,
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

    pub(super) fn menu_label(&self, locale: Locale) -> &'static str {
        menu_label_for_status(&self.status, locale)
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
            let providers = session.providers.get_or_insert_with(Vec::new);
            if !providers.contains(&provider) {
                providers.push(provider);
            }
            Ok(Outcome::Status(Box::new(Status::SignedIn(session))))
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
        Error::Connection => locale.text("Could not reach Meerkat Cloud.", "无法连接 Meerkat Cloud。"),
        Error::InvalidReply => locale.text("Meerkat Cloud returned an invalid response.", "Meerkat Cloud 返回了无效响应。"),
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
            format!("Meerkat Cloud 请求失败（HTTP {code}）。")
        } else {
            format!("Meerkat Cloud request failed (HTTP {code}).")
        },
    }
    .into()
}

fn menu_label_for_status(status: &Status, locale: Locale) -> &'static str {
    match status {
        Status::Unknown => "Meerkat Cloud…",
        Status::SignedOut => locale.text("Sign in to Meerkat Cloud…", "登录 Meerkat Cloud…"),
        Status::Browser(_) => {
            locale.text("Signing in to Meerkat Cloud…", "正在登录 Meerkat Cloud…")
        }
        Status::SignedIn(_) | Status::Binding(_, _) => {
            locale.text("Meerkat Cloud (Signed in)…", "Meerkat Cloud（已登录）…")
        }
    }
}

pub(super) fn open(account: Entity<Account>, locale: Locale, window: &mut Window, cx: &mut App) {
    account.update(cx, |account, cx| account.ensure_loaded(cx));
    let content = cx.new(|cx: &mut Context<AccountView>| {
        cx.observe(&account, |_, _, cx| cx.notify()).detach();
        cx.observe_window_activation(window, |view: &mut AccountView, window, cx| {
            if window.is_window_active() {
                view.account
                    .update(cx, |account, cx| account.check_browser_if_pending(cx));
            }
        })
        .detach();
        AccountView { account, locale }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title("Meerkat Cloud").child(content.clone())
    });
}

struct AccountView {
    account: Entity<Account>,
    locale: Locale,
}

impl Render for AccountView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        render_content(&self.account, self.locale, cx)
    }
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
        let button = Button::new(id).label(label).disabled(account.read(cx).busy);
        let button = if primary {
            button.primary()
        } else {
            button.outline()
        };
        button.on_click(move |_, _, cx| {
            account.update(cx, |account, cx| account.dispatch(action, cx))
        })
    };
    let Some(origin) = &account.origin else {
        return div().text_sm().child(locale.text(
            "This build has no Meerkat Cloud address configured.",
            "此构建尚未配置 Meerkat Cloud 地址。",
        ));
    };
    let mut body = div().flex().flex_col().gap_3().text_sm().child(
        div()
            .text_color(muted)
            .child(origin.origin().ascii_serialization()),
    );
    let actions = div().flex().flex_wrap().gap_2();
    body = match &account.status {
        Status::Unknown => body.child(actions.child(button(
            "cloud-refresh",
            locale.text("Refresh account", "刷新账号"),
            Action::Refresh,
            true,
        ))),
        Status::SignedOut => body.child(
            actions
                .child(button(
                    "cloud-login",
                    locale.text("Sign in to Meerkat", "登录 Meerkat"),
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
            let (instructions, finish) = match flow {
                    BrowserFlow::SignIn => (
                        locale.text("Choose a sign-in method in your browser. Meerkat will sign in automatically.", "请在浏览器选择登录方式，授权后 Meerkat 将自动登录。"),
                        locale.text("Check now", "立即检查"),
                    ),
                    BrowserFlow::Bind(Provider::Github) => (
                        locale.text("Authorize GitHub in your browser, then return here to finish linking.", "请在浏览器中授权 GitHub，然后返回这里完成绑定。"),
                        locale.text("Finish linking", "完成绑定"),
                    ),
                    BrowserFlow::Bind(Provider::Wechat) => (
                        locale.text("Scan the code in your browser with WeChat, then return here to finish linking.", "请用微信扫描浏览器中的二维码，然后返回这里完成绑定。"),
                        locale.text("Finish linking", "完成绑定"),
                    ),
                };
            body.child(div().child(instructions)).child(
                actions
                    .child(button("cloud-check", finish, Action::CheckBrowser, true))
                    .when(matches!(flow, BrowserFlow::SignIn), |actions| {
                        actions.child(button(
                            "cloud-reopen",
                            locale.text("Open browser", "打开浏览器"),
                            Action::ReopenBrowser,
                            false,
                        ))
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
            let owner = account_entity.downgrade();
            let count = session.hosts.len();
            let hosts = uniform_list("cloud-hosts", count, move |range, _, cx| {
                let Some(owner) = owner.upgrade() else {
                    return Vec::new();
                };
                let Status::SignedIn(session) = &owner.read(cx).status else {
                    return Vec::new();
                };
                range
                    .filter_map(|index| session.hosts.get(index))
                    .map(|host| {
                        let label = format!("{}…{}", &host[..16], &host[48..]);
                        let host = host.clone();
                        div()
                            .h_7()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(label)
                            .child(
                                Button::new(SharedString::from(format!("copy-{host}")))
                                    .ghost()
                                    .xsmall()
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
            .h(px((count.min(6) * 28) as f32));
            body.child(
                div().child(locale.text("Account ID", "账号 ID")).child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(session.account.to_string()),
                ),
            )
            .child(match &session.providers {
                Some(providers) => {
                    let linked = match (
                        providers.contains(&Provider::Github),
                        providers.contains(&Provider::Wechat),
                    ) {
                        (true, true) => locale.text("GitHub and WeChat", "GitHub 和微信"),
                        (true, false) => "GitHub",
                        (false, true) => locale.text("WeChat", "微信"),
                        (false, false) => locale.text("None", "无"),
                    };
                    div()
                        .child(locale.text("Linked sign-in methods", "已绑定的登录方式"))
                        .child(div().text_color(muted).child(linked))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .mt_2()
                                .when(!providers.contains(&Provider::Github), |actions| {
                                    actions.child(button(
                                        "cloud-bind-github",
                                        locale.text("Link GitHub", "绑定 GitHub"),
                                        Action::Bind(Provider::Github),
                                        false,
                                    ))
                                })
                                .when(!providers.contains(&Provider::Wechat), |actions| {
                                    actions.child(button(
                                        "cloud-bind-wechat",
                                        locale.text("Link WeChat", "绑定微信"),
                                        Action::Bind(Provider::Wechat),
                                        false,
                                    ))
                                }),
                        )
                }
                None => div().text_color(muted).child(locale.text(
                    "Could not load linked sign-in methods. Refresh to retry.",
                    "无法加载已绑定的登录方式，请刷新后重试。",
                )),
            })
            .child(div().child(locale.text("Owned Hosts", "已认领的 Host")))
            .when(session.hosts.is_empty(), |body| {
                body.child(
                    div()
                        .text_color(muted)
                        .child(locale.text("No Hosts claimed yet.", "还没有认领 Host。")),
                )
            })
            .child(hosts)
            .child(
                actions
                    .when(account.local_host.is_some(), |actions| {
                        actions.child(button(
                            "cloud-claim",
                            locale.text("Claim this Host", "认领本机 Host"),
                            Action::Claim,
                            true,
                        ))
                    })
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
            )
        }
    };
    body.when(account.busy, |body| {
        body.child(
            div()
                .text_color(muted)
                .child(locale.text("Working", "正在处理")),
        )
    })
    .when(account.pending, |body| {
        body.child(div().text_color(muted).child(locale.text(
            "Browser authorization is still pending.",
            "浏览器授权尚未完成。",
        )))
    })
    .when_some(account.problem, |body, error| {
        body.child(
            div()
                .text_color(cx.theme().danger)
                .child(problem(error, locale)),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{Status, menu_label_for_status};
    use meerkat_presentation::language::Locale;

    #[test]
    fn menu_label_reflects_known_account_status() {
        assert_eq!(
            menu_label_for_status(&Status::Unknown, Locale::English),
            "Meerkat Cloud…"
        );
        assert_eq!(
            menu_label_for_status(&Status::Unknown, Locale::Chinese),
            "Meerkat Cloud…"
        );
        assert_eq!(
            menu_label_for_status(&Status::SignedOut, Locale::English),
            "Sign in to Meerkat Cloud…"
        );
        assert_eq!(
            menu_label_for_status(&Status::SignedOut, Locale::Chinese),
            "登录 Meerkat Cloud…"
        );
        let session = crate::cloud_account::Session::test_signed_in();
        assert_eq!(
            menu_label_for_status(&Status::SignedIn(session.clone()), Locale::English),
            "Meerkat Cloud (Signed in)…"
        );
        assert_eq!(
            menu_label_for_status(&Status::SignedIn(session), Locale::Chinese),
            "Meerkat Cloud（已登录）…"
        );
    }
}
