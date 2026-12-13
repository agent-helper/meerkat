//! What the conversation window says of what the Host reports by stable code or kind: the
//! failures of sessions and requests, the permission presets, the choices of an approval,
//! the reasoning efforts. The Host's English message is the fallback for a code not known
//! here, and the text an Agent gave is shown as given.
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{
    OperationFailure, PermissionSelection, PermissionSetting, PermissionValue, Provider,
    SessionOriginKind,
};

/// What `failure` means, in `locale`; `cwd` is the folder of the session it is of, and
/// `started` whether that session has started (a directory error then says to start over).
pub(crate) fn failure(
    failure: &OperationFailure,
    locale: Locale,
    cwd: &str,
    started: bool,
) -> String {
    let cwd = meerkat_presentation::paths::plain_path(cwd);
    let message = failure.message.as_str();
    let given = || (!message.is_empty()).then(|| message.to_owned());
    match failure.code.as_str() {
        "directory_missing" if !started => locale
            .text(
                "This project folder no longer exists. Choose another project",
                "该项目目录已不存在，请选择其他项目",
            )
            .into(),
        "directory_missing" => format!(
            "{}{cwd}{}",
            locale.text(
                "This thread's working directory no longer exists: ",
                "该会话的工作目录已不存在：",
            ),
            locale.text(
                ". To continue, start a new thread in an existing project",
                "。如需继续，请在现有项目中新建会话",
            )
        ),
        "directory_root" if !started => match locale {
            Locale::English => {
                format!("Agents cannot run in {cwd}. Choose another working directory")
            }
            Locale::Chinese => format!("Agent 不能在根目录 {cwd} 中运行，请选择其他工作目录"),
        },
        "directory_root" => match locale {
            Locale::English => format!(
                "This thread's working directory is {cwd}, where Agents cannot run. To continue, start a new thread in an existing project"
            ),
            Locale::Chinese => format!(
                "该会话的工作目录是根目录 {cwd}，Agent 不能在其中运行。如需继续，请在现有项目中新建会话"
            ),
        },
        "agent_unavailable" => locale
            .text(
                "The Agent cannot take commands now",
                "Agent 当前无法接收指令",
            )
            .into(),
        "agent_exited" => {
            // The Host's English message names the exit code, when there was one.
            let code = message
                .rsplit_once("(code ")
                .and_then(|(_, code)| code.strip_suffix(')'))
                .unwrap_or("-");
            match locale {
                Locale::English => format!("The Agent process exited (code {code})"),
                Locale::Chinese => format!("Agent 进程已退出（退出码 {code}）"),
            }
        }
        "daemon_lost" => locale
            .text(
                "Lost the connection to the Codex background server.",
                "与 Codex 后台服务的连接已断开。",
            )
            .into(),
        "join_failed" => {
            let error = given().unwrap_or_else(|| locale.text("not connected", "未连接").into());
            match locale {
                Locale::English => {
                    format!("Can't join this conversation on the Codex background server: {error}")
                }
                Locale::Chinese => format!("无法通过 Codex 后台服务加入这个会话：{error}"),
            }
        }
        "queue_full" => locale
            .text("The queue is full", "队列已满")
            .into(),
        "project_unavailable" => locale
            .text(
                "This project folder can't be used. Choose another project",
                "无法使用这个项目目录，请选择其他项目",
            )
            .into(),
        "policy_disallowed" => locale
            .text(
                "Your organization's policy does not allow this mode.",
                "组织策略不允许这种审批方式。",
            )
            .into(),
        "config_unknown" => locale
            .text(
                "config.toml's own settings are known once a thread starts without settings of meerkat's; choose it before sending, or in a new thread.",
                "只有不带 meerkat 设置启动的会话才知道 config.toml 的设置；请在发送前或在新会话里选择它。",
            )
            .into(),
        // The Agent's own words, or the Host's English for a code not known here.
        _ => given().unwrap_or_else(|| failure.code.clone()),
    }
}

/// The presets the mode picker of a draft of `provider` offers, in order.
pub(crate) fn presets(provider: Provider) -> &'static [PermissionValue] {
    match provider {
        Provider::Antigravity => &[
            PermissionValue::Default,
            PermissionValue::AcceptEdits,
            PermissionValue::Auto,
            PermissionValue::Plan,
        ],
        Provider::Claude => &[
            PermissionValue::Default,
            PermissionValue::AcceptEdits,
            PermissionValue::Plan,
            PermissionValue::Auto,
        ],
        Provider::Codex => &[
            PermissionValue::Ask,
            PermissionValue::AutoReview,
            PermissionValue::FullAccess,
            PermissionValue::Config,
        ],
    }
}

/// The preset to write for `value`; `None` for one not known here.
pub(crate) fn selection(value: PermissionValue) -> Option<PermissionSelection> {
    Some(match value {
        PermissionValue::Default => PermissionSelection::Default,
        PermissionValue::AcceptEdits => PermissionSelection::AcceptEdits,
        PermissionValue::Plan => PermissionSelection::Plan,
        PermissionValue::Auto => PermissionSelection::Auto,
        PermissionValue::Ask => PermissionSelection::Ask,
        PermissionValue::AutoReview => PermissionSelection::AutoReview,
        PermissionValue::FullAccess => PermissionSelection::FullAccess,
        PermissionValue::Config => PermissionSelection::Config,
        PermissionValue::Unknown(_) => return None,
    })
}

/// The value read back for preset `selection`.
pub(crate) fn value(selection: PermissionSelection) -> PermissionValue {
    match selection {
        PermissionSelection::Default => PermissionValue::Default,
        PermissionSelection::AcceptEdits => PermissionValue::AcceptEdits,
        PermissionSelection::Plan => PermissionValue::Plan,
        PermissionSelection::Auto => PermissionValue::Auto,
        PermissionSelection::Ask => PermissionValue::Ask,
        PermissionSelection::AutoReview => PermissionValue::AutoReview,
        PermissionSelection::FullAccess => PermissionValue::FullAccess,
        PermissionSelection::Config => PermissionValue::Config,
    }
}

/// Asked to confirm before it is chosen.
pub(crate) fn risky(value: PermissionValue) -> bool {
    value == PermissionValue::FullAccess
}

pub(crate) fn permission_title(
    provider: Provider,
    value: PermissionValue,
    locale: Locale,
) -> &'static str {
    match value {
        PermissionValue::Default if provider == Provider::Antigravity => {
            locale.text("Default", "默认")
        }
        PermissionValue::Default => locale.text("Manual", "手动"),
        PermissionValue::AcceptEdits => locale.text("Accept edits", "接受编辑"),
        PermissionValue::Plan => locale.text("Plan", "规划"),
        PermissionValue::Auto => locale.text("Auto", "自动"),
        PermissionValue::Ask => locale.text("Ask for approval", "请求批准"),
        PermissionValue::AutoReview => locale.text("Approve for me", "替我批准"),
        PermissionValue::FullAccess => locale.text("Full access", "完全访问"),
        PermissionValue::Config => locale.text("Follow Codex settings", "跟随 Codex 设置"),
        PermissionValue::Unknown(_) => locale.text("Unknown", "未知"),
    }
}

/// The checked preset and button caption, including the source used to resume history.
pub(crate) fn permission_caption(
    provider: Provider,
    draft: Option<Option<PermissionSelection>>,
    setting: Option<&PermissionSetting>,
    resuming: Option<SessionOriginKind>,
    locale: Locale,
) -> (Option<PermissionValue>, &str) {
    let preset = |preset| (Some(preset), permission_title(provider, preset, locale));
    let agent_settings = || match provider {
        Provider::Antigravity => (
            None,
            locale.text("Follow Antigravity settings", "跟随 Antigravity 设置"),
        ),
        Provider::Codex => preset(PermissionValue::Config),
        Provider::Claude => (
            None,
            locale.text("Follow Claude settings", "跟随 Claude 设置"),
        ),
    };
    if let Some(choice) = draft {
        return choice.map_or_else(agent_settings, |choice| preset(value(choice)));
    }
    let unknown = locale.text("Permission mode unknown", "权限模式未知");
    let Some(setting) = setting else {
        return match resuming {
            Some(SessionOriginKind::History) => agent_settings(),
            Some(SessionOriginKind::Shared) if provider == Provider::Codex => (
                None,
                locale.text("Use Codex session settings", "沿用 Codex 会话设置"),
            ),
            _ => (None, unknown),
        };
    };
    if !matches!(setting.pending, PermissionValue::Unknown(_)) {
        preset(setting.pending)
    } else if !matches!(setting.current, PermissionValue::Unknown(_)) {
        preset(setting.current)
    } else {
        let label = match (provider, setting.native_mode.as_deref()) {
            (Provider::Antigravity, Some("auto (default)")) => {
                locale.text("auto (default)", "auto（默认）")
            }
            (_, mode) => mode.unwrap_or(unknown),
        };
        (None, label)
    }
}

/// What a reasoning effort level is called; one not known here keeps the Agent's name.
pub(crate) fn effort_name(level: &str, locale: Locale) -> &str {
    match level {
        "low" => locale.text("Low", "低"),
        "medium" => locale.text("Medium", "中"),
        "high" => locale.text("High", "高"),
        "xhigh" => locale.text("Extra high", "超高"),
        "max" => locale.text("Max", "最高"),
        "ultra" => locale.text("Ultra", "极限"),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(code: &str, message: &str) -> OperationFailure {
        OperationFailure {
            code: code.into(),
            message: message.into(),
        }
    }

    #[test]
    fn failures_say_their_code_in_either_language_and_keep_the_agents_words() {
        let exited = code("agent_exited", "The Agent process exited (code 3)");
        assert_eq!(
            failure(&exited, Locale::Chinese, "", true),
            "Agent 进程已退出（退出码 3）"
        );
        let gone = code("directory_missing", "");
        assert_eq!(
            failure(&gone, Locale::English, "/w/app", true),
            "This thread's working directory no longer exists: /w/app. To continue, start a new thread in an existing project"
        );
        let said = code("agent_error", "Rate limited");
        assert_eq!(failure(&said, Locale::Chinese, "", true), "Rate limited");
        let unknown = code("brand_new", "");
        assert_eq!(failure(&unknown, Locale::English, "", true), "brand_new");
    }

    #[test]
    fn antigravity_draft_offers_the_four_acp_modes() {
        let provider = Provider::Antigravity;
        let choices: Vec<_> = presets(provider)
            .iter()
            .map(|value| permission_title(provider, *value, Locale::English))
            .collect();
        assert_eq!(choices, ["Default", "Accept edits", "Auto", "Plan"]);
        let (_, caption) = permission_caption(
            provider,
            Some(Some(PermissionSelection::Default)),
            None,
            None,
            Locale::Chinese,
        );
        assert_eq!(caption, "默认");
    }

    #[test]
    fn permission_caption_distinguishes_inherited_reported_and_selected_modes() {
        let locale = Locale::Chinese;
        assert_eq!(
            permission_caption(Provider::Codex, None, None, None, locale),
            (None, "权限模式未知")
        );
        assert_eq!(
            permission_caption(Provider::Codex, Some(None), None, None, locale),
            (Some(PermissionValue::Config), "跟随 Codex 设置")
        );
        assert_eq!(
            permission_caption(Provider::Claude, Some(None), None, None, locale),
            (None, "跟随 Claude 设置")
        );
        assert_eq!(
            permission_caption(
                Provider::Claude,
                Some(Some(PermissionSelection::Default)),
                None,
                None,
                locale
            ),
            (Some(PermissionValue::Default), "手动")
        );
        let mut setting = PermissionSetting {
            current: PermissionValue::Unknown(0),
            pending: PermissionValue::Unknown(0),
            applies: meerkat_protocol::view::ConfigurationApplies::Unknown(0),
            options: Vec::new(),
            error: None,
            native_mode: Some("dontAsk".into()),
        };
        assert_eq!(
            permission_caption(Provider::Claude, None, Some(&setting), None, locale),
            (None, "dontAsk")
        );
        setting.native_mode = Some("auto (default)".into());
        assert_eq!(
            permission_caption(Provider::Antigravity, None, Some(&setting), None, locale),
            (None, "auto（默认）")
        );
        setting.current = PermissionValue::Ask;
        setting.pending = PermissionValue::AutoReview;
        assert_eq!(
            permission_caption(
                Provider::Codex,
                None,
                Some(&setting),
                Some(SessionOriginKind::Shared),
                locale
            ),
            (Some(PermissionValue::AutoReview), "替我批准")
        );
    }

    #[test]
    fn resuming_history_names_the_permissions_used_before_the_agent_reports() {
        let locale = Locale::Chinese;
        for (provider, kind, expected) in [
            (
                Provider::Claude,
                SessionOriginKind::History,
                (None, "跟随 Claude 设置"),
            ),
            (
                Provider::Codex,
                SessionOriginKind::History,
                (Some(PermissionValue::Config), "跟随 Codex 设置"),
            ),
            (
                Provider::Codex,
                SessionOriginKind::Shared,
                (None, "沿用 Codex 会话设置"),
            ),
            (
                Provider::Codex,
                SessionOriginKind::Owned,
                (None, "权限模式未知"),
            ),
            (
                Provider::Claude,
                SessionOriginKind::External,
                (None, "权限模式未知"),
            ),
        ] {
            assert_eq!(
                permission_caption(provider, None, None, Some(kind), locale),
                expected
            );
        }
    }

    #[test]
    fn every_preset_offered_is_one_that_can_be_written() {
        for provider in [Provider::Claude, Provider::Codex, Provider::Antigravity] {
            for preset in presets(provider) {
                assert_eq!(value(selection(*preset).unwrap()), *preset);
            }
        }
    }
}
