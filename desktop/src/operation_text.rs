//! What the Settings window and the project dialogs say of a request to the Host that did
//! not simply succeed, in the desktop's language: the Host's failure codes are stable and
//! its messages English, so the text is chosen here by code.

use crate::host_setup::{LocalSetup, SetupFailure, SetupStep};
use crate::state::Asked;
use meerkat_client::NotSentReason;
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::OperationFailure;

/// A failure the Host answered or shows, by its code; a code without words of its own shows
/// the Host's message.
pub(crate) fn failure(failure: &OperationFailure, locale: Locale) -> String {
    // What the Host could not do, followed by its reason.
    let because = match failure.code.as_str() {
        "settings_save_failed" => Some(locale.text(
            "The Host could not save its settings: ",
            "Host 无法保存设置：",
        )),
        "revoke_not_saved" => Some(locale.text(
            "The removal wasn't saved; this device will come back after a restart: ",
            "踢出未能保存，重启后该设备会恢复：",
        )),
        "rename_not_saved" => Some(locale.text("The name wasn't saved: ", "备注未能保存：")),
        "pairing_not_saved" => Some(locale.text(
            "The newly paired remote device wasn't saved; pair it again: ",
            "新配对的远程设备未能保存，请重新配对：",
        )),
        "reconnect_not_saved" => Some(locale.text(
            "A reconnecting remote device couldn't be saved, so it was disconnected: ",
            "远程设备重新连接时未能保存，连接已断开：",
        )),
        "integration_update_failed" => Some(locale.text(
            "Couldn't update the Meerkat link: ",
            "Meerkat 接入自动更新失败：",
        )),
        "forwarder_update_failed" => Some(locale.text(
            "Couldn't update the Meerkat link's hook forwarder: ",
            "Meerkat 接入的 hook 转发程序更新失败：",
        )),
        _ => None,
    };
    if let Some(because) = because {
        return format!("{because}{}", failure.message);
    }
    let text = match failure.code.as_str() {
        "device_not_paired" => {
            locale.text("This device is no longer paired.", "这台设备已不再配对。")
        }
        "revision_conflict" => locale.text(
            "This changed meanwhile. Check what it shows now and try again.",
            "内容已被更新，请确认当前显示后重试。",
        ),
        "integration_busy" => {
            locale.text("The plugin is being changed already.", "插件正在变更中。")
        }
        "integration_unsupported" => locale.text(
            "This Host cannot install that Agent's plugin.",
            "这个 Host 不能安装该 Agent 的插件。",
        ),
        "runtime_not_found" => locale.text(
            "The Agent's executable has not been found yet.",
            "尚未找到该 Agent 的可执行文件。",
        ),
        "remote_off" => locale.text("Remote control is not listening.", "远程控制未在监听。"),
        "peer_no_route" => locale.text(
            "No route is available for pairing. Connect the Host to your network or set a relay address.",
            "当前没有可用于配对的地址。请让 Host 接入网络，或设置中继地址。",
        ),
        "pairing_busy" => locale.text(
            "Another client is pairing a remote device.",
            "另一个客户端正在配对远程设备。",
        ),
        "not_found" => locale.text("It is no longer there.", "它已经不在了。"),
        "import_running" => locale.text("An import runs already.", "已有导入在进行。"),
        "project_home" => locale.text("The home folder cannot be a project", "主目录不能作为项目"),
        "project_root" => locale.text("The root folder cannot be a project", "根目录不能作为项目"),
        "project_projectless" => locale.text(
            "Folders of threads without a project cannot be projects",
            "临时会话所在的目录不能作为项目",
        ),
        "project_worktree" => locale.text(
            "A worktree cannot be a project",
            "worktree 目录不能作为项目",
        ),
        "forbidden" | "owner_only" => locale.text(
            "Only the Host's owner can change this.",
            "只有 Host 的所有者能修改这里。",
        ),
        _ => return failure.message.clone(),
    };
    text.to_owned()
}

/// A request that never left: safe to ask again.
pub(crate) fn not_sent(reason: &NotSentReason, locale: Locale) -> &'static str {
    match reason {
        NotSentReason::EpochChanged { .. } => locale.text(
            "The Host restarted since this was shown. Try again.",
            "Host 已重启，请重试。",
        ),
        _ => locale.text(
            "Not sent: the Host is not connected.",
            "未发送：未连接到 Host。",
        ),
    }
}

/// A request whose answer was lost: it may have been done, and is not sent again.
pub(crate) fn unknown(locale: Locale) -> &'static str {
    locale.text(
        "Unknown whether this was done: the connection to the Host dropped.",
        "不确定是否已完成：与 Host 的连接中断了。",
    )
}

/// What to say of a request that did not succeed; `None` while it waits or once it did.
pub(crate) fn problem(asked: &Asked<'_>, locale: Locale) -> Option<String> {
    match asked {
        Asked::Waiting | Asked::Answered(_) => None,
        Asked::Failed(why) => Some(failure(why, locale)),
        Asked::NotSent(reason) => Some(not_sent(reason, locale).to_owned()),
        Asked::Unknown => Some(unknown(locale).to_owned()),
        Asked::Error(error) => Some((*error).to_owned()),
    }
}

/// Said over a Settings page before the local Host was first reached.
pub(crate) fn connecting(locale: Locale) -> &'static str {
    locale.text("Connecting to the Host", "正在连接 Host")
}

/// How bringing up this machine's Host service goes, while it is not connected: the step
/// it is at, or why it stopped. `None` once connected, or when only remote Hosts are used.
pub(crate) fn local_setup(setup: &LocalSetup, locale: Locale) -> Option<String> {
    let (because, reason) = match setup {
        LocalSetup::NotStarted | LocalSetup::Skipped | LocalSetup::Ready { .. } => return None,
        LocalSetup::Working(step) => {
            let text = match step {
                SetupStep::Connecting => {
                    locale.text("Connecting to the Host service", "正在连接 Host 服务")
                }
                SetupStep::Starting => {
                    locale.text("Starting the Host service", "正在启动 Host 服务")
                }
                SetupStep::Installing => locale.text("Installing the Host", "正在安装 Host"),
                SetupStep::Updating => locale.text("Updating the Host", "正在更新 Host"),
                SetupStep::Stopping => {
                    locale.text("Stopping the Host service", "正在停止 Host 服务")
                }
                SetupStep::WaitingReady => locale.text(
                    "Waiting for the Host service to answer",
                    "正在等待 Host 服务响应",
                ),
            };
            return Some(text.to_owned());
        }
        LocalSetup::NotInstalled => {
            return Some(
                locale
                    .text(
                        "Local Host is unavailable; its service or program may have been removed.",
                        "本机 Host 不可用，服务或程序可能已被移除。",
                    )
                    .to_owned(),
            );
        }
        LocalSetup::Stopped => {
            return Some(
                locale
                    .text(
                        "The Host service on this computer is not running.",
                        "本机 Host 服务未运行。",
                    )
                    .to_owned(),
            );
        }
        LocalSetup::Mismatch {
            host_revision,
            host_version,
        } => {
            return Some(match locale {
                Locale::English => format!(
                    "The Host on this computer (version {host_version}, protocol revision {host_revision}) does not match this Meerkat and is left as it is."
                ),
                Locale::Chinese => format!(
                    "本机 Host（版本 {host_version}，协议修订 {host_revision}）与此 Meerkat 不匹配，已保持原样。"
                ),
            });
        }
        LocalSetup::Busy { reasons, .. } => {
            let reasons = reasons.join(", ");
            return Some(match locale {
                Locale::English => format!("The Host is busy and was left as it is: {reasons}."),
                Locale::Chinese => format!("Host 正忙，已保持原样：{reasons}。"),
            });
        }
        LocalSetup::Incompatible(reason) => (
            locale.text(
                "The Host service here speaks another protocol version and is left as it is: ",
                "本机 Host 服务使用另一个协议版本，已保持原样：",
            ),
            reason,
        ),
        LocalSetup::Failed(SetupFailure::RolledBack { failure, ready }) => {
            return Some(match (ready, locale) {
                (Ok(()), Locale::English) => format!(
                    "Cannot update the Host: the update failed ({failure}); the previous Host \
                     was put back."
                ),
                (Ok(()), Locale::Chinese) => {
                    format!("无法更新 Host：更新失败（{failure}）；已换回原 Host。")
                }
                (Err(error), Locale::English) => format!(
                    "Cannot update the Host: the update failed ({failure}); the previous Host \
                     was put back but did not come up: {error}"
                ),
                (Err(error), Locale::Chinese) => format!(
                    "无法更新 Host：更新失败（{failure}）；已换回原 Host，但它没有就绪：{error}"
                ),
            });
        }
        LocalSetup::Failed(failure) => match failure {
            SetupFailure::Inspect(reason) => (
                locale.text(
                    "Cannot read the Host service's installation: ",
                    "无法读取 Host 服务的安装：",
                ),
                reason,
            ),
            SetupFailure::Start(reason) => (
                locale.text("Cannot start the Host service: ", "无法启动 Host 服务："),
                reason,
            ),
            SetupFailure::ExecutableUnavailable(reason) => (
                locale.text(
                    "The installed Host program cannot run: ",
                    "已安装的 Host 程序无法运行：",
                ),
                reason,
            ),
            SetupFailure::NotReady(reason) => (
                locale.text("The Host service does not answer: ", "Host 服务没有响应："),
                reason,
            ),
            SetupFailure::Install(reason) => (
                locale.text("Cannot install the Host: ", "无法安装 Host："),
                reason,
            ),
            SetupFailure::Upgrade(reason) => (
                locale.text("Cannot update the Host: ", "无法更新 Host："),
                reason,
            ),
            SetupFailure::Stop(reason) => (
                locale.text("Cannot stop the Host: ", "无法停止 Host："),
                reason,
            ),
            SetupFailure::Worker(reason) => (
                locale.text(
                    "Meerkat cannot reach this computer's Host: ",
                    "Meerkat 无法连接本机 Host：",
                ),
                reason,
            ),
            SetupFailure::RolledBack { .. } => unreachable!("worded above"),
        },
    };
    Some(format!("{because}{reason}"))
}

/// Whether "Try again" (connect again) is the right way on: a bring-up that failed or met
/// another protocol, but not when the desktop has no Host worker to ask with. A Host that is
/// not installed, stopped, a different revision or busy has its own buttons instead.
pub(crate) fn local_setup_retryable(setup: &LocalSetup) -> bool {
    match setup {
        LocalSetup::Failed(failure) => !matches!(failure, SetupFailure::Worker(_)),
        LocalSetup::Incompatible(_) => true,
        _ => false,
    }
}

/// The Host's token for what keeps it busy, in words.
pub(crate) fn busy_reason(reason: &str, locale: Locale) -> String {
    match reason {
        "turn_running" => locale
            .text("a task is running", "有任务正在运行")
            .to_owned(),
        "queued_input" => locale
            .text(
                "messages are queued, not sent yet",
                "有排队中、尚未发送的消息",
            )
            .to_owned(),
        "approval_pending" => locale
            .text("an approval is waiting for an answer", "有待回答的批准请求")
            .to_owned(),
        "deferred_fork" => locale
            .text(
                "a fork is waiting for its session to finish",
                "有分叉正在等待原会话结束",
            )
            .to_owned(),
        "integration_job" => locale
            .text(
                "an Agent plugin is being installed or removed",
                "正在安装或移除 Agent 插件",
            )
            .to_owned(),
        "project_import" => locale
            .text("projects are being imported", "正在导入项目")
            .to_owned(),
        "worktree_job" => locale
            .text(
                "a worktree is being created, removed or checked",
                "正在创建、移除或检查 worktree",
            )
            .to_owned(),
        other => other.to_owned(),
    }
}

/// How the last check for or download of a Host program stands, for the Host page. `None`
/// when there is nothing to say. The flag: it is a problem.
pub(crate) fn local_release(
    release: &crate::hosts::LocalRelease,
    installed: bool,
    locale: Locale,
) -> Option<(String, bool)> {
    use crate::hosts::LocalRelease;
    Some(match release {
        LocalRelease::Unknown => return None,
        LocalRelease::Checking => (
            locale
                .text("Checking for updates", "正在检查更新")
                .to_owned(),
            false,
        ),
        LocalRelease::Fetching => (
            locale.text("Getting the Host", "正在获取 Host").to_owned(),
            false,
        ),
        LocalRelease::UpToDate if installed => (
            locale
                .text(
                    "No newer bundled Host is available.",
                    "随包 Host 无需更新；已安装版本相同或较新。",
                )
                .to_owned(),
            false,
        ),
        LocalRelease::UpToDate => (
            locale
                .text(
                    "No Host release was found for this computer.",
                    "没有找到适用于这台电脑的 Host 版本。",
                )
                .to_owned(),
            false,
        ),
        LocalRelease::CheckFailed(failure) => {
            use crate::host_package::CheckFailure;
            let CheckFailure::Other(reason) = failure;
            (
                format!(
                    "{}{reason}",
                    locale.text("Cannot check for updates: ", "无法检查更新：")
                ),
                true,
            )
        }
        // Their own confirmations show them.
        LocalRelease::NeedsConfirmation(_) | LocalRelease::NotNewer(_) => return None,
        LocalRelease::Ready(package) => (
            match locale {
                Locale::English => format!("Host {} is ready.", package.version),
                Locale::Chinese => format!("Host {} 已准备好。", package.version),
            },
            false,
        ),
        LocalRelease::Failed(reason) => (
            format!(
                "{}{reason}",
                locale.text("Cannot get the Host: ", "无法获取 Host：")
            ),
            true,
        ),
    })
}

/// What the last install or update did, for the Host page.
pub(crate) fn local_update(update: &crate::hosts::LocalUpdate, locale: Locale) -> String {
    use crate::hosts::LocalUpdate;
    match (update, locale) {
        (LocalUpdate::Upgraded { from, to }, Locale::English) => {
            format!("The Host was updated from {from} to {to}.")
        }
        (LocalUpdate::Upgraded { from, to }, Locale::Chinese) => {
            format!("Host 已从 {from} 更新到 {to}。")
        }
        (LocalUpdate::AlreadyCurrent, _) => locale
            .text(
                "That version is installed already.",
                "已安装的就是这个版本。",
            )
            .to_owned(),
    }
}

/// How a Host connection stands at a glance: the colour of its words (`status_text`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkTone {
    Connected,
    /// On its way: connecting, reconnecting, starting, restarting.
    Pending,
    /// Not reached and not getting there by itself: failed, refused, incompatible.
    Failed,
    /// Stopped, disconnected (by the user too) or not installed, with nothing under way.
    Off,
}

/// How a saved remote Host's connection stands, in a word or a sentence, with its
/// [`LinkTone`], decided together.
pub(crate) fn remote_link_status(
    hosts: &crate::hosts::Hosts,
    host_id: &meerkat_protocol::view::HostId,
    locale: Locale,
) -> (LinkTone, String) {
    use crate::hosts::RemoteLink;
    use meerkat_client::ConnectionState;
    let pair_again = locale.text(
        "This Host no longer accepts this computer: pair again.",
        "该 Host 不再接受这台电脑：请重新配对。",
    );
    let link = |link: &RemoteLink| match link {
        RemoteLink::Connecting => (
            LinkTone::Pending,
            locale.text("Connecting", "正在连接").into(),
        ),
        RemoteLink::Failed { reason, retrying } => {
            let retry = if *retrying {
                locale.text(" Retrying.", "稍后重试。")
            } else {
                ""
            };
            (LinkTone::Failed, format!("{reason}.{retry}"))
        }
        RemoteLink::Unauthorized(_) => (LinkTone::Failed, pair_again.into()),
    };
    // The user's own choice, grey as a Host not used: not the red of a lost connection.
    if hosts.remote_disconnected(host_id) {
        return (LinkTone::Off, locale.text("Not connected", "未连接").into());
    }
    if let Some(slot) = hosts.slot(host_id) {
        // Connecting anew another way (its connection changed here) and failing: why.
        if slot.connection_state != ConnectionState::Connected
            && let Some(failed @ (RemoteLink::Failed { .. } | RemoteLink::Unauthorized(_))) =
                hosts.remote_link(host_id)
        {
            return link(failed);
        }
        if slot.manage.restarting {
            return (
                LinkTone::Pending,
                locale.text("Restarting", "正在重启").into(),
            );
        }
        if slot.stopped_here && slot.connection_state != ConnectionState::Connected {
            return (
                LinkTone::Off,
                locale
                    .text(
                        "Stopped from here. Start it on that computer (the CLI or Meerkat there).",
                        "已停止，需在该机器上启动（CLI 或那台机器的 Meerkat）",
                    )
                    .into(),
            );
        }
        return match slot.connection_state {
            ConnectionState::Connected => (
                LinkTone::Connected,
                locale.text("Connected", "已连接").into(),
            ),
            ConnectionState::Reconnecting => (
                LinkTone::Pending,
                match &slot.disconnected {
                    Some(reason) => {
                        format!("{} ({reason})", locale.text("Reconnecting", "正在重新连接"))
                    }
                    None => locale.text("Reconnecting", "正在重新连接").into(),
                },
            ),
            ConnectionState::Unauthorized => (LinkTone::Failed, pair_again.into()),
            ConnectionState::Incompatible => (
                LinkTone::Failed,
                format!(
                    "{} {}",
                    locale.text("Incompatible:", "不兼容："),
                    slot.disconnected.as_deref().unwrap_or_default()
                ),
            ),
            ConnectionState::Closed => {
                (LinkTone::Off, locale.text("Disconnected", "已断开").into())
            }
        };
    }
    link(
        hosts
            .remote_link(host_id)
            .unwrap_or(&RemoteLink::Connecting),
    )
}

/// The [`LinkTone`] of bringing up the local Host, before it is connected.
pub(crate) fn local_setup_tone(setup: &LocalSetup) -> LinkTone {
    match setup {
        LocalSetup::Ready { .. } => LinkTone::Connected,
        // Busy waits on the user's choice; the Host was left running.
        LocalSetup::NotStarted | LocalSetup::Working(_) | LocalSetup::Busy { .. } => {
            LinkTone::Pending
        }
        LocalSetup::Failed(_) | LocalSetup::Incompatible(_) | LocalSetup::Mismatch { .. } => {
            LinkTone::Failed
        }
        LocalSetup::Skipped | LocalSetup::NotInstalled | LocalSetup::Stopped => LinkTone::Off,
    }
}

/// How the last pairing went; `None` before any.
pub(crate) fn remote_pairing(
    pairing: &crate::hosts::RemotePairing,
    locale: Locale,
) -> Option<String> {
    use crate::hosts::RemotePairing;
    Some(match pairing {
        RemotePairing::Idle => return None,
        RemotePairing::Working => locale.text("Pairing", "正在配对").into(),
        RemotePairing::Failed(reason) => {
            format!("{} {reason}", locale.text("Not paired:", "未配对："))
        }
        RemotePairing::Paired(_) => locale.text("Paired.", "已配对。").into(),
        RemotePairing::SameAsLocal => locale
            .text(
                "That is this computer's own Host: it is in use already.",
                "这是本机的 Host，已经在使用。",
            )
            .into(),
    })
}

#[cfg(test)]
pub(crate) fn local_setup_failed(setup: &LocalSetup) -> bool {
    matches!(
        setup,
        LocalSetup::Failed(_)
            | LocalSetup::Incompatible(_)
            | LocalSetup::NotInstalled
            | LocalSetup::Stopped
            | LocalSetup::Mismatch { .. }
            | LocalSetup::Busy { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_busy_reason_the_host_gives_has_words_in_both_languages() {
        // The tokens of `HostCore::busy_reasons` (crates/meerkat-host, management.rs).
        let tokens = [
            "turn_running",
            "queued_input",
            "approval_pending",
            "deferred_fork",
            "integration_job",
            "project_import",
            "worktree_job",
        ];
        for locale in [Locale::English, Locale::Chinese] {
            let texts: Vec<String> = tokens
                .iter()
                .map(|token| busy_reason(token, locale))
                .collect();
            for (token, text) in tokens.iter().zip(&texts) {
                assert!(!text.contains('_'), "{token} → {text}");
            }
            let mut unique = texts.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(unique.len(), tokens.len(), "{texts:?}");
        }
        assert_eq!(
            busy_reason("worktree_job", Locale::Chinese),
            "正在创建、移除或检查 worktree"
        );
        // A token this desktop does not know yet is shown as the Host said it.
        assert_eq!(busy_reason("new_reason", Locale::English), "new_reason");
    }

    #[test]
    fn a_rolled_back_update_says_whether_the_previous_host_came_up() {
        let not_ready = LocalSetup::Failed(SetupFailure::RolledBack {
            failure: "the new Host did not start".into(),
            ready: Err("Host is unavailable: no answer".into()),
        });
        assert_eq!(
            local_setup(&not_ready, Locale::English).unwrap(),
            "Cannot update the Host: the update failed (the new Host did not start); the \
             previous Host was put back but did not come up: Host is unavailable: no answer"
        );
        assert_eq!(
            local_setup(&not_ready, Locale::Chinese).unwrap(),
            "无法更新 Host：更新失败（the new Host did not start）；已换回原 Host，\
             但它没有就绪：Host is unavailable: no answer"
        );
        let running = LocalSetup::Failed(SetupFailure::RolledBack {
            failure: "the new Host did not start".into(),
            ready: Ok(()),
        });
        assert_eq!(
            local_setup(&running, Locale::English).unwrap(),
            "Cannot update the Host: the update failed (the new Host did not start); the \
             previous Host was put back."
        );
        assert_eq!(
            local_setup(&running, Locale::Chinese).unwrap(),
            "无法更新 Host：更新失败（the new Host did not start）；已换回原 Host。"
        );
    }
}
