//! Host settings presentation independent of the window toolkit.
use crate::{
    host_setup::LocalSetup,
    hosts::LocalRelease,
    operation_text::LinkTone,
    state::{HostKey, State},
};
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{HostId, Provider};
pub(crate) struct ListedHost {
    pub key: HostKey,
    pub id: Option<HostId>,
    pub name: String,
    pub tone: LinkTone,
}
pub(crate) fn hosts(state: &State) -> Vec<ListedHost> {
    let locale = state.locale();
    let used = state.used_hosts();
    let mut listed: Vec<ListedHost> = used
        .into_iter()
        .map(|host| ListedHost {
            key: host.key,
            id: host.id,
            name: host.name,
            tone: host.tone,
        })
        .collect();
    if !listed.iter().any(|host| host.key == HostKey::Local) {
        listed.insert(
            0,
            ListedHost {
                key: HostKey::Local,
                id: None,
                name: locale.text("This computer", "本机").into(),
                tone: LinkTone::Off,
            },
        );
    }
    listed
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    InstallBundled,
    InstallFromFile,
    Start,
    TryAgain,
}
impl Step {
    pub(crate) fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::InstallBundled => locale.text("Restore and start Host", "修复并启动 Host"),
            Self::InstallFromFile => locale.text("Install from a file", "从文件安装"),
            Self::Start => locale.text("Start", "启动"),
            Self::TryAgain => locale.text("Try again", "重试"),
        }
    }
}
const fn can_choose_file() -> bool {
    cfg!(all(
        any(target_os = "macos", target_os = "windows"),
        any(debug_assertions, feature = "diagnostics")
    ))
}
pub(crate) fn steps(state: &State) -> Vec<(Step, bool)> {
    if state.local_host_preparing() {
        return Vec::new();
    }
    let hosts = &state.hosts;
    let setup = &hosts.local_setup;
    let free = !matches!(setup, LocalSetup::Working(_));
    let getting = free
        && !matches!(
            hosts.release,
            LocalRelease::Checking | LocalRelease::Fetching
        );
    let mut steps = match setup {
        LocalSetup::NotInstalled
        | LocalSetup::Failed(crate::host_setup::SetupFailure::ExecutableUnavailable(_)) => vec![
            (Step::InstallBundled, getting),
            (Step::InstallFromFile, getting && can_choose_file()),
        ],
        LocalSetup::Stopped => vec![(Step::Start, free)],
        _ => Vec::new(),
    };
    // A bring-up that failed or met another protocol is the one thing "Try again" is for;
    // every other state has its own way on.
    if crate::operation_text::local_setup_retryable(setup) {
        steps.push((Step::TryAgain, free));
    }
    steps.retain(|(step, _)| *step != Step::InstallFromFile || can_choose_file());
    steps
}
pub(crate) fn connection_note(locale: Locale) -> &'static str {
    locale.text(
        "Iroh selects a route to the Host using the direct address and any configured private HTTPS relay. \
         The route can change during the connection. The relay forwards encrypted traffic and can see \
         when and how much data is sent. It can also cut the connection. Without a relay address, \
         this computer connects directly only.",
        "Iroh 会在直连与已配置的私有 HTTPS 中继之间自动选择路径，连接期间也可切换。\
         中继转发加密流量，可以看到通信时间和流量大小，也能中断连接。没有配置中继时只走直连。",
    )
}
pub(crate) fn remove_note(locale: Locale, name: &str) -> String {
    match locale {
        Locale::English => {
            format!("Removes it from this computer only; the pairing on {name} is not affected.")
        }
        _ => format!("只从这台电脑移除；{name} 上的配对记录不受影响。"),
    }
}
/// A point-in-time reading from the selected Host. No timers or local path lookups.
pub(crate) fn hook_details(
    status: &meerkat_protocol::view::IntegrationStatus,
    locale: Locale,
) -> (String, bool) {
    use meerkat_presentation::time;
    use std::time::{Duration, UNIX_EPOCH};
    let (transport, problem) = match status.hook_forwarder.as_str() {
        "direct" => (locale.text("Direct socket", "直接连接"), false),
        "current" => (locale.text("Forwarder up to date", "转发器已是最新"), false),
        "missing" => (locale.text("Forwarder missing", "缺少转发器"), true),
        "outdated" => (locale.text("Forwarder outdated", "转发器需要更新"), true),
        "source unavailable" => (
            locale.text("Bundled forwarder unavailable", "随包转发器不可用"),
            true,
        ),
        "unreadable" => (locale.text("Cannot read forwarder", "无法读取转发器"), true),
        _ => (locale.text("Forwarder not checked", "转发器未检查"), false),
    };
    let received = status
        .last_hook_unix
        .and_then(|s| UNIX_EPOCH.checked_add(Duration::from_secs(s)))
        .map(|t| {
            let offset = time::utc_offset();
            let clock =
                (status.last_hook_unix.unwrap_or_default() as i64 + offset).rem_euclid(86400);
            format!(
                "{} {:02}:{:02}:{:02}",
                time::local_date(t, offset),
                clock / 3600,
                clock / 60 % 60,
                clock % 60
            )
        })
        .unwrap_or_else(|| locale.text("No reports yet", "暂无上报").to_owned());
    let last = locale.text("Last report", "最近上报");
    (format!("{transport}  ·  {last}  {received}"), problem)
}

pub(crate) fn integration_notice(state: &State, provider: Provider) -> Option<String> {
    use meerkat_protocol::view::{IntegrationAction, IntegrationState, ManagementJobState};
    let locale = state.locale();
    let job = match state.integration_outcome(provider)? {
        Ok(job) => job,
        Err(asked) => return crate::operation_text::problem(&asked, locale),
    };
    let installed = job
        .result
        .as_ref()
        .filter(|status| status.state == IntegrationState::Installed);
    let error = job.error.as_ref().map(|error| error.message.clone());
    let succeeded = job.state == ManagementJobState::Succeeded;
    let text = match (provider, job.action, installed.map(|status| status.trusted)) {
        (_, IntegrationAction::TestForwarder, _) if succeeded => locale.text(
            "The shared forwarder reached this Host. Agent events are shown separately.",
            "共享转发器已连通此主机。实际 Agent 上报请查看最近事件。",
        ),
        (_, IntegrationAction::RepairForwarder, _) if succeeded => {
            locale.text("Shared forwarder repaired.", "共享转发器已修复。")
        }
        (Provider::Antigravity, IntegrationAction::Install, Some(_)) if succeeded => locale.text(
            "Configured. Check /hooks in Antigravity to confirm it loaded.",
            "已配置。在 Antigravity 中执行 /hooks 可确认是否已加载。",
        ),
        (Provider::Antigravity, IntegrationAction::Remove, None) if succeeded => locale.text(
            "Removed Meerkat from the global hooks file.",
            "已从全局 Hook 配置中移除 Meerkat。",
        ),
        (Provider::Claude, IntegrationAction::Install, Some(_)) if succeeded => locale.text(
            "Installed. Run /reload-plugins in Claude Code sessions that are already open.",
            "已安装。已打开的 Claude Code 会话需执行 /reload-plugins 才能接入。",
        ),
        (Provider::Codex, IntegrationAction::Install, Some(Some(true))) if succeeded => locale
            .text(
                "Installed and trusted. New Codex sessions report to Meerkat.",
                "已安装并信任。新开的 Codex 会话会向 Meerkat 上报。",
            ),
        (Provider::Codex, IntegrationAction::Trust, Some(Some(true))) if succeeded => locale.text(
            "Trusted. New Codex sessions report to Meerkat.",
            "已信任。新开的 Codex 会话会向 Meerkat 上报。",
        ),
        // Installed, but not trusted as this Meerkat computes it: the trust did not take,
        // or Codex holds hashes Meerkat cannot tell. The user can still trust in Codex.
        (Provider::Codex, IntegrationAction::Install | IntegrationAction::Trust, Some(_)) => {
            let trust = locale.text(
                "Installed. Trust its hooks once in Codex: in the review shown when Codex starts in a terminal, or in the Codex app under Settings → Coding → Hooks → Trust all.",
                "已安装。请在 Codex 中信任一次：终端里启动 Codex 时的审核对话框，或 Codex App 的 设置 → 编码 → 钩子 → 全部信任。",
            );
            return Some(match error {
                Some(error) => format!("{trust}\n{error}"),
                None => trust.to_owned(),
            });
        }
        _ => return error,
    };
    Some(text.to_owned())
}
pub(crate) fn auto_update_notice(
    provider: Provider,
    update: &meerkat_protocol::view::IntegrationAutoUpdate,
    locale: Locale,
) -> String {
    use meerkat_protocol::view::IntegrationAutoUpdate as U;
    // As the Agent's own CLI names itself where the plugin is listed.
    let agent = match provider {
        Provider::Claude => "Claude Code",
        Provider::Codex => "Codex",
        Provider::Antigravity => "Antigravity",
    };
    match (update, locale) {
        (U::Updated { version }, Locale::English) => format!(
            "Meerkat link updated to {version}. Run /reload-plugins in {agent} sessions that are already open."
        ),
        (U::Updated { version }, _) => format!(
            "Meerkat 接入已更新到 {version}。已打开的 {agent} 会话需执行 /reload-plugins 才能接入。"
        ),
        (U::StillOutdated, Locale::English) => format!(
            "{agent} still lists the older Meerkat link. Update it in Settings → Agent runtimes."
        ),
        (U::StillOutdated, _) => {
            format!("{agent} 仍显示旧版 Meerkat 接入，请在 设置 → Agent 运行环境 中更新。")
        }
        (U::Failed(failure), _) => crate::operation_text::failure(failure, locale),
    }
}
pub(crate) fn integration_notices(state: &State, provider: Provider) -> Vec<String> {
    let locale = state.locale();
    let own = state
        .integration_status(provider)
        .and_then(|status| status.auto_update.as_ref());
    let Some(own) = own else {
        return integration_notice(state, provider).into_iter().collect();
    };
    let refused = match state.integration_outcome(provider) {
        Some(Err(asked)) => crate::operation_text::problem(&asked, locale),
        _ => None,
    };
    std::iter::once(auto_update_notice(provider, own, locale))
        .chain(refused)
        .collect()
}

/// Formats an Agent's raw plan identifier (`planType` / `subscription_type`) for display.
pub(crate) fn account_plan_label(provider: Provider, raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let mapped = match (provider, lower.as_str()) {
        (Provider::Codex, "prolite") => Some("Pro 100"),
        (Provider::Codex, "free") => Some("Free"),
        (Provider::Codex, "go") => Some("Go"),
        (Provider::Codex, "plus") => Some("Plus"),
        (Provider::Codex, "pro") => Some("Pro"),
        (Provider::Codex, "team") => Some("Team"),
        (Provider::Codex, "business" | "self_serve_business_usage_based") => Some("Business"),
        (
            Provider::Codex,
            "enterprise" | "enterprise_cbp_usage_based" | "enterprise_cbp_usage_base",
        ) => Some("Enterprise"),
        (Provider::Codex, "edu") => Some("Edu"),
        (Provider::Codex, "unknown") => Some("Unknown"),
        (Provider::Claude, "free") => Some("Free"),
        (Provider::Claude, "pro") => Some("Pro"),
        (Provider::Claude, "max") => Some("Max"),
        (Provider::Claude, "team") => Some("Team"),
        (Provider::Claude, "enterprise") => Some("Enterprise"),
        _ => None,
    };
    if let Some(label) = mapped {
        return label.to_owned();
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_ascii_uppercase() || ch.is_whitespace())
    {
        return trimmed.to_owned();
    }
    let words: Vec<String> = trimmed
        .split(['_', '-'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() {
        trimmed.to_owned()
    } else {
        words.join(" ")
    }
}

/// Usage reads share one failure code. Only the resolver's diagnostic means that
/// the Host could not find a usable CLI; login and provider errors remain distinct.
pub(crate) fn usage_runtime_unavailable(
    provider: Provider,
    error: &meerkat_protocol::view::OperationFailure,
) -> bool {
    error.code == "account_usage_unavailable"
        && error
            .message
            .starts_with(&format!("{provider:?} runtime unavailable."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        host_setup::{LocalSetupAction, LocalSetupEvent},
        state::settings_fixtures as fx,
        tray::Action,
    };
    use meerkat_presentation::language::Language;
    use meerkat_protocol::view::{GlobalResource, IntegrationAutoUpdate, IntegrationState};

    #[test]
    fn usage_distinguishes_missing_cli_from_account_failure() {
        let mut error = meerkat_protocol::view::OperationFailure {
            code: "account_usage_unavailable".into(),
            message: "Claude runtime unavailable. Install its CLI or set a custom executable path."
                .into(),
        };
        assert!(super::usage_runtime_unavailable(Provider::Claude, &error));
        error.message = "not logged in".into();
        assert!(!super::usage_runtime_unavailable(Provider::Claude, &error));
    }
    #[test]
    fn account_plan_labels_map_known_tiers_and_format_fallbacks() {
        assert_eq!(account_plan_label(Provider::Codex, "prolite"), "Pro 100");
        assert_eq!(account_plan_label(Provider::Codex, "plus"), "Plus");
        assert_eq!(account_plan_label(Provider::Codex, "pro"), "Pro");
        assert_eq!(
            account_plan_label(Provider::Codex, "self_serve_business_usage_based"),
            "Business"
        );
        assert_eq!(
            account_plan_label(Provider::Codex, "enterprise_cbp_usage_based"),
            "Enterprise"
        );
        assert_eq!(account_plan_label(Provider::Claude, "max"), "Max");
        assert_eq!(account_plan_label(Provider::Claude, "pro"), "Pro");
        assert_eq!(account_plan_label(Provider::Codex, "pro_500"), "Pro 500");
        assert_eq!(account_plan_label(Provider::Claude, "max_5x"), "Max 5x");
        assert_eq!(account_plan_label(Provider::Codex, "Pro 200"), "Pro 200");
    }

    #[test]
    fn stopped_host_offers_start_without_retry_or_reinstallation() {
        let (mut state, _dir) = fx::offline(Language::English, true);
        state.apply(Action::LocalSetup(LocalSetupEvent::Stopped));
        assert_eq!(steps(&state), vec![(Step::Start, true)]);
        state.apply(Action::SetupLocalHost(LocalSetupAction::Start));
        assert!(steps(&state).is_empty());
    }

    #[test]
    fn host_settings_keep_local_enable_entry_without_a_connection() {
        let (mut state, _dir) = fx::offline(Language::English, true);
        state.apply(Action::SetUseLocalHost(false));
        let listed = hosts(&state);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].key, HostKey::Local);
        assert_eq!(listed[0].tone, LinkTone::Off);
        assert!(listed[0].id.is_none());
    }

    #[test]
    fn automatic_plugin_update_notice_survives_without_a_local_change() {
        let (mut state, _dir) = fx::connected(Language::English, true);
        let mut plugin = fx::plugin(Provider::Claude, IntegrationState::Installed, None, 2);
        plugin.auto_update = Some(IntegrationAutoUpdate::Updated {
            version: "0.1.0".into(),
        });
        fx::deliver(
            &mut state,
            fx::global(GlobalResource::Integrations),
            fx::integrations(vec![plugin]),
        );
        let notices = integration_notices(&state, Provider::Claude);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("0.1.0"));
        assert!(notices[0].contains("/reload-plugins"));
    }
}
