//! Local Host decisions follow State across settings pages and the startup reminder.
use super::{Conversation, DesktopAction};
use crate::host_package::{Acquire, HostPackage, StagedFile};
use crate::host_setup::{LocalSetup, Pending};
use crate::hosts::LocalRelease;
use crate::state::{QuitFlow, State};
use gpui_kit::component::{WindowExt, button::ButtonVariant, dialog::DialogButtonProps};
use gpui_kit::*;
use meerkat_presentation::language::Locale;
use meerkat_presentation::paths::display_path;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Prompt {
    Busy(Pending, Vec<String>),
    Force(Pending, Vec<String>),
    Unverified(StagedFile),
    NotNewer(HostPackage, Option<String>),
    Update(HostPackage),
    Desktop(String),
}

#[derive(Default)]
pub(super) struct Dialogs {
    active: Option<Prompt>,
    force: Option<(Pending, Vec<String>)>,
}

fn current(state: &State, force: &Option<(Pending, Vec<String>)>) -> Option<Prompt> {
    if state.quit != QuitFlow::None {
        return None;
    }
    if let LocalSetup::Busy { pending, reasons } = &state.hosts.local_setup {
        return Some(
            if force
                .as_ref()
                .is_some_and(|(p, r)| p == pending && r == reasons)
            {
                Prompt::Force(pending.clone(), reasons.clone())
            } else {
                Prompt::Busy(pending.clone(), reasons.clone())
            },
        );
    }
    match &state.hosts.release {
        LocalRelease::NeedsConfirmation(staged) => Some(Prompt::Unverified(staged.clone())),
        LocalRelease::NotNewer(package) => Some(Prompt::NotNewer(
            package.clone(),
            state.hosts.local_version().map(str::to_owned),
        )),
        _ => state
            .host_update_offer()
            .cloned()
            .map(Prompt::Update)
            .or_else(|| state.desktop_update.clone().map(Prompt::Desktop)),
    }
}

pub(super) fn sync(view: &mut Conversation, window: &mut Window, cx: &mut Context<Conversation>) {
    if view.host_dialogs.active.is_some() || window.has_active_dialog(cx) {
        return;
    }
    if !matches!(view.state.hosts.local_setup, LocalSetup::Busy { .. }) {
        view.host_dialogs.force = None;
    }
    let Some(prompt) = current(&view.state, &view.host_dialogs.force) else {
        return;
    };
    if matches!(prompt, Prompt::Update(_) | Prompt::Desktop(_))
        && (view.state.project_import_dialog.is_some()
            || view.state.project_removal.is_some()
            || view.state.quick_open.is_some())
    {
        return;
    }
    view.host_dialogs.active = Some(prompt.clone());
    let locale = view.state.locale();
    let entity = cx.weak_entity();
    // The builder runs when Root actually renders this dialog, not when it is queued.
    let marked = Rc::new(Cell::new(false));
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        if let Prompt::Update(package) = &prompt
            && !marked.replace(true)
        {
            let entity = entity.clone();
            let package = package.clone();
            window.defer(cx, move |window, cx| {
                let _ = entity.update(cx, |view, cx| {
                    if view.host_dialogs.active == Some(Prompt::Update(package.clone()))
                        && view.state.host_update_offer() == Some(&package)
                    {
                        view.dispatch(
                            DesktopAction::HostUpdateNoticeShown(package.staged.sha256),
                            window,
                            cx,
                        );
                    }
                });
            });
        }
        let (title, primary, cancel, detail) = words(&prompt, locale);
        let accept_entity = entity.clone();
        let close_entity = entity.clone();
        let accepted = prompt.clone();
        let closed = prompt.clone();
        let destructive = matches!(
            prompt,
            Prompt::Force(..) | Prompt::NotNewer(..) | Prompt::Unverified(..)
        );
        super::host_settings::settings_dialog(
            dialog,
            locale,
            primary,
            if destructive {
                ButtonVariant::Danger
            } else {
                ButtonVariant::Primary
            },
        )
        .button_props(
            DialogButtonProps::default()
                .cancel_text(cancel)
                .ok_text(primary)
                .ok_variant(if destructive {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Primary
                }),
        )
        .title(div().text_size(rems(15. / 16.)).child(title))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(detail.into_iter().map(|line| div().child(line))),
        )
        .on_ok(move |_, window, cx| {
            let _ = accept_entity.update(cx, |view, cx| choose(view, &accepted, true, window, cx));
            true
        })
        .on_close(move |_, window, cx| {
            let _ = close_entity.update(cx, |view, cx| choose(view, &closed, false, window, cx));
            // Root schedules Enter's close before calling on_close; enqueue after it.
            let entity = close_entity.clone();
            window.defer(cx, move |window, cx| {
                let _ = entity.update(cx, |view, cx| sync(view, window, cx));
            });
        })
    });
}

fn choose(
    view: &mut Conversation,
    prompt: &Prompt,
    accept: bool,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    // on_close also follows on_ok. Consume once, and never approve a changed package/task.
    if view.host_dialogs.active.as_ref() != Some(prompt) {
        return;
    }
    view.host_dialogs.active = None;
    let valid = current(&view.state, &view.host_dialogs.force).as_ref() == Some(prompt);
    let mut action = None;
    if valid {
        match (prompt, accept) {
            (Prompt::Busy(pending, reasons), true) => {
                view.host_dialogs.force = Some((pending.clone(), reasons.clone()));
            }
            (Prompt::Busy(..), false) => action = Some(DesktopAction::CancelHostBusy),
            (Prompt::Force(..), true) => {
                view.host_dialogs.force = None;
                action = Some(DesktopAction::ForceHostBusy);
            }
            // Back returns to the first question; no work is interrupted.
            (Prompt::Force(..), false) => view.host_dialogs.force = None,
            (Prompt::Unverified(staged), true) => {
                action = Some(DesktopAction::AcquireHost(Acquire::ConfirmUnverified(
                    staged.clone(),
                )))
            }
            (Prompt::Unverified(staged), false) => {
                action = Some(DesktopAction::AcquireHost(Acquire::Discard(staged.clone())))
            }
            (Prompt::NotNewer(..), true) => action = Some(DesktopAction::ReplaceHostAnyway),
            (Prompt::NotNewer(package, _), false) => {
                action = Some(DesktopAction::AcquireHost(Acquire::Discard(
                    package.staged.clone(),
                )))
            }
            (Prompt::Desktop(_), restart) => {
                action = Some(DesktopAction::DesktopUpdateChoice(restart))
            }
            (Prompt::Update(_), true) => action = Some(DesktopAction::UpdateHostFromNotice),
            (Prompt::Update(_), false) => action = Some(DesktopAction::DismissHostUpdateNotice),
        }
    }
    if let Some(action) = action {
        view.dispatch(action, window, cx);
    }
}

fn words(
    prompt: &Prompt,
    locale: Locale,
) -> (&'static str, &'static str, &'static str, Vec<String>) {
    let cancel = if matches!(prompt, Prompt::Desktop(_)) {
        locale.text("Next launch", "下次启动时更新")
    } else if matches!(prompt, Prompt::Update(_)) {
        locale.text("Later", "稍后")
    } else if matches!(
        prompt,
        Prompt::Busy(Pending::Upgrade(_), _) | Prompt::Force(Pending::Upgrade(_), _)
    ) {
        locale.text("Not now", "暂不更新")
    } else {
        locale.text("Cancel", "取消")
    };
    let (title, primary, detail) = match prompt {
        Prompt::Busy(pending, reasons) => {
            let change = match pending {
                Pending::Stop => locale.text("stop", "停止"),
                Pending::Restart => locale.text("restart", "重启"),
                Pending::Upgrade(_) => locale.text("update", "更新"),
            };
            let mut detail = vec![match locale {
                Locale::English => format!("The Host cannot {change} now, because:"),
                Locale::Chinese => format!("Host 现在无法{change}，因为："),
            }];
            detail.extend(reasons.iter().map(|reason| format!("• {}", crate::operation_text::busy_reason(reason, locale))));
            detail.push(locale.text("Cancel leaves the Host as it is. Force cancels this work and goes on.", "取消将保持 Host 现状。强制会取消这些工作并继续。").into());
            (locale.text("The Host is busy", "Host 正忙"), if matches!(pending, Pending::Upgrade(_)) { locale.text("Interrupt tasks and update", "中止任务并更新") } else { locale.text("Force", "强制") }, detail)
        }
        Prompt::Force(pending, reasons) => {
            let (title, primary) = match pending {
                Pending::Stop => (locale.text("Stop the Host anyway?", "仍要停止 Host？"), locale.text("Force stop", "强制停止")),
                Pending::Restart => (locale.text("Restart the Host anyway?", "仍要重启 Host？"), locale.text("Force restart", "强制重启")),
                Pending::Upgrade(_) => (locale.text("Update the Host anyway?", "仍要更新 Host？"), locale.text("Interrupt tasks and update", "中止任务并更新")),
            };
            let mut detail: Vec<String> = reasons.iter().map(|reason| format!("• {}", crate::operation_text::busy_reason(reason, locale))).collect();
            detail.push(locale.text("Running tasks will be interrupted. Interrupted sessions can be resumed later from the conversation. Messages waiting to be sent and approvals not yet answered are dropped.", "运行中的任务将被中断，被中断的会话之后可在会话中继续。排队等待发送的消息和尚未回答的批准请求会被丢弃。").into());
            (title, primary, detail)
        }
        Prompt::Unverified(staged) => (
            locale.text("Cannot confirm where this file comes from", "无法确认文件来源"),
            locale.text("Install anyway", "仍然安装"),
            vec![locale.text("This file is not in a release signed by Meerkat, so Meerkat cannot tell who made it. Installing it runs it on this computer with your permissions. Continue only if you trust where you got it.", "这个文件不在 Meerkat 签名的发布中，无法确认是谁制作的。安装后它会以你的权限在这台电脑上运行。仅当你信任它的来源时才继续。").into(), display_path(&staged.executable), format!("SHA-256 {}", staged.sha256)],
        ),
        Prompt::NotNewer(package, running) => (
            locale.text("This file is not newer than the Host. Replace it anyway?", "该文件不比当前 Host 新，仍然替换？"),
            locale.text("Replace anyway", "仍然替换"),
            vec![match (running, locale) {
                (Some(running), Locale::English) => format!("The Host running is {running}; this file is {}.", package.version),
                (Some(running), Locale::Chinese) => format!("当前运行的 Host 是 {running}，此文件是 {}。", package.version),
                (None, Locale::English) => format!("This file is {}.", package.version),
                (None, Locale::Chinese) => format!("此文件是 {}。", package.version),
            }],
        ),
        Prompt::Desktop(version) => (
            locale.text("Meerkat is ready to update","Meerkat 更新已就绪"),
            locale.text("Restart now","立即重启"),
            vec![match locale {
                Locale::English => format!("Meerkat {version} has been downloaded and verified. Restart now or it will install automatically the next time you open Meerkat."),
                Locale::Chinese => format!("Meerkat {version} 已下载并通过验证。现在重启即可更新，也可以等到下次启动时自动安装。"),
            }],
        ),
        Prompt::Update(package) => (
            locale.text("A local Host update is available", "本机 Host 有可用更新"),
            locale.text("Update Host", "更新 Host"),
            vec![match locale {
                Locale::English => format!("Meerkat includes Host {}.", package.version),
                Locale::Chinese => format!("Meerkat 随附 Host {}。", package.version),
            }, locale.text("Updating restarts the Host. Running tasks will be checked before updating.", "更新需要重启 Host。运行中的任务会在更新前检查。").into()],
        ),
    };
    (title, primary, cancel, detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_package::Verification;
    use crate::state::settings_fixtures;
    use meerkat_presentation::language::Language;

    #[::core::prelude::v1::test]
    fn force_confirmation_is_bound_to_the_pending_operation_and_reasons() {
        let (mut state, _dir) = settings_fixtures::offline(Language::English, true);
        let reasons = vec!["turn_running".into()];
        state.hosts.local_setup = LocalSetup::Busy {
            pending: Pending::Stop,
            reasons: reasons.clone(),
        };
        let asked = Some((Pending::Stop, reasons.clone()));
        assert_eq!(
            current(&state, &asked),
            Some(Prompt::Force(Pending::Stop, reasons.clone()))
        );
        state.hosts.local_setup = LocalSetup::Busy {
            pending: Pending::Restart,
            reasons: reasons.clone(),
        };
        assert_eq!(
            current(&state, &asked),
            Some(Prompt::Busy(Pending::Restart, reasons))
        );
    }

    #[::core::prelude::v1::test]
    fn changed_staged_file_cannot_match_an_existing_approval() {
        let (mut state, _dir) = settings_fixtures::offline(Language::English, true);
        let staged = StagedFile {
            dir: "/staging/host-a".into(),
            executable: "/staging/host-a/meerkat-host".into(),
            hook: None,
            sha256: "aa".repeat(32),
            verification: Verification::Unverified,
        };
        state.hosts.release = LocalRelease::NeedsConfirmation(staged.clone());
        let original = current(&state, &None);
        let mut replacement = staged;
        replacement.sha256 = "bb".repeat(32);
        state.hosts.release = LocalRelease::NeedsConfirmation(replacement.clone());
        assert_ne!(current(&state, &None), original);
        assert_eq!(
            current(&state, &None),
            Some(Prompt::Unverified(replacement))
        );
    }
}
