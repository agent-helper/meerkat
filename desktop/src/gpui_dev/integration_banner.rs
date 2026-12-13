//! Agent plugin offers and dismissible outcomes above the conversation.
use super::{Conversation, DesktopAction};
use crate::{host_settings_model, state::State};
use gpui_kit::{
    component::{ActiveTheme, Sizable, button::Button},
    *,
};
use meerkat_protocol::view::{HostId, Provider};

fn notices(state: &State, provider: Provider) -> Vec<String> {
    let asked = state.chat.integration_asked.contains(&provider);
    let own = state
        .integration_status(provider)
        .and_then(|status| status.auto_update.as_ref());
    match own {
        Some(update) if state.chat.update_dismissed.get(&provider) == Some(update) => Vec::new(),
        Some(_) if asked => host_settings_model::integration_notices(state, provider),
        Some(update) => vec![host_settings_model::auto_update_notice(
            provider,
            update,
            state.locale(),
        )],
        None if asked => host_settings_model::integration_notice(state, provider)
            .into_iter()
            .collect(),
        None => Vec::new(),
    }
}

fn offered(state: &State, provider: Provider) -> bool {
    state.settings_online() && state.integration_prompt(provider)
}

// A click from an old frame must never install on a different Host.
fn current_host(state: &State, host: &HostId) -> bool {
    state.settings_online() && state.settings_host_id().as_ref() == Some(host)
}

pub(super) fn render(view: &Conversation, cx: &mut Context<Conversation>) -> Option<AnyElement> {
    let host = view.state.settings_host_id()?;
    let locale = view.state.locale();
    let providers = [Provider::Claude, Provider::Codex];
    let offers: Vec<_> = providers
        .into_iter()
        .filter(|provider| offered(&view.state, *provider))
        .collect();
    let notices: Vec<_> = providers
        .into_iter()
        .map(|provider| (provider, notices(&view.state, provider)))
        .filter(|(_, lines)| !lines.is_empty())
        .collect();
    if offers.is_empty() && notices.is_empty() {
        return None;
    }
    let mut banner = div()
        .id("integration-banner")
        .flex_none()
        .flex()
        .flex_col()
        .gap_2()
        .px_4()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .text_sm();
    if view.state.is_remote_host(&host) {
        banner = banner.child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(view.state.host_name(&host)),
        );
    }
    for (provider, lines) in notices {
        let host = host.clone();
        banner = banner.child(
            div()
                .flex()
                .items_start()
                .gap_2()
                .child(div().flex_1().child(lines.join("\n")))
                .child(
                    Button::new(SharedString::from(format!(
                        "dismiss-integration-{provider:?}"
                    )))
                    .xsmall()
                    .icon(gpui_kit::assets::IconName::X)
                    .accessibility_label(locale.text("Dismiss notice", "关闭提示"))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        if view.state.settings_host_id().as_ref() == Some(&host) {
                            view.dispatch(
                                DesktopAction::DismissIntegrationNotice(provider),
                                window,
                                cx,
                            );
                        }
                    })),
                ),
        );
    }
    for provider in offers {
        let text = match provider {
            Provider::Antigravity => continue,
            Provider::Claude => locale.text("Install the Meerkat plugin for Claude Code so Meerkat knows when its sessions need you. You can remove it in Settings.", "为 Claude Code 安装 Meerkat 接入插件，Meerkat 才能知道它的会话何时需要你。可随时在设置中移除。"),
            Provider::Codex => locale.text("Install the Meerkat plugin for Codex and trust its 8 hooks (the same as Trust all in Codex) so Meerkat knows when its sessions need you. You can remove it in Settings.", "为 Codex 安装 Meerkat 接入插件并信任它的 8 个 hook（等同于在 Codex 中点「全部信任」），Meerkat 才能知道它的会话何时需要你。可随时在设置中移除。"),
        };
        let install = if provider == Provider::Codex {
            locale.text("Install and trust", "安装并信任")
        } else {
            locale.text("Install", "安装")
        };
        let buttons = [
            (
                "install",
                install,
                DesktopAction::InstallIntegration(provider),
            ),
            (
                "later",
                locale.text("Later", "稍后"),
                DesktopAction::IntegrationLater(provider),
            ),
            (
                "never",
                locale.text("Don't ask again", "不再提示"),
                DesktopAction::IntegrationNever(provider),
            ),
        ];
        banner = banner
            .child(div().child(text))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(buttons.into_iter().map(|(id, label, action)| {
                        let host = host.clone();
                        Button::new(SharedString::from(format!("integration-{provider:?}-{id}")))
                            .small()
                            .label(label)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                if current_host(&view.state, &host) {
                                    view.dispatch(action.clone(), window, cx);
                                }
                            }))
                    })),
            );
    }
    Some(banner.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hosts::{ClientUpdate, WorkerCommand},
        state::settings_fixtures as fx,
    };
    use meerkat_presentation::language::Language;
    use meerkat_protocol::view::{
        ClientOperation, GlobalResource, IntegrationAction, IntegrationAutoUpdate,
        IntegrationOperation, IntegrationState, IntegrationStatus, RuntimeSource,
    };

    fn ready(remote: bool) -> (State, tempfile::TempDir) {
        let (mut state, dir) = if remote {
            fx::remote_shown(Language::English)
        } else {
            fx::connected(Language::English, false)
        };
        let host = state.settings_host_id().unwrap();
        for (resource, payload) in [
            (
                GlobalResource::Runtimes,
                fx::runtimes(vec![fx::found(
                    Provider::Claude,
                    "/auto/claude",
                    RuntimeSource::Path,
                )]),
            ),
            (
                GlobalResource::Integrations,
                fx::integrations(vec![fx::plugin(
                    Provider::Claude,
                    IntegrationState::Missing,
                    None,
                    2,
                )]),
            ),
        ] {
            let mut cached = fx::cached(payload);
            cached.identity.host_id = host.clone();
            state.apply(DesktopAction::ClientEvent {
                host_id: host.clone(),
                event: ClientUpdate::changed(vec![(fx::global(resource), Some(cached))]),
            });
        }
        state.take_worker_commands();
        (state, dir)
    }

    #[::core::prelude::v1::test]
    fn offers_require_online_host_missing_plugin_and_found_runtime() {
        let (mut state, _dir) = ready(false);
        assert!(offered(&state, Provider::Claude));
        assert!(!offered(&state, Provider::Codex));
        for status in [
            fx::plugin(Provider::Claude, IntegrationState::Installed, None, 3),
            IntegrationStatus {
                supported: false,
                ..fx::plugin(Provider::Claude, IntegrationState::Missing, None, 3)
            },
            IntegrationStatus {
                busy: true,
                ..fx::plugin(Provider::Claude, IntegrationState::Missing, None, 3)
            },
        ] {
            fx::deliver(
                &mut state,
                fx::global(GlobalResource::Integrations),
                fx::integrations(vec![status]),
            );
            assert!(!offered(&state, Provider::Claude));
        }
        let (mut offline, _offline_dir) = ready(false);
        offline.apply(DesktopAction::ClientEvent {
            host_id: fx::host_id(),
            event: ClientUpdate::Disconnected {
                reason: "test".into(),
            },
        });
        assert!(!offered(&offline, Provider::Claude));
        assert!(!current_host(&offline, &fx::host_id()));
        let (state, _dir) = fx::remote_saved(Language::English);
        assert!(!offered(&state, Provider::Claude));
        let (mut state, _dir) = ready(false);
        fx::deliver(
            &mut state,
            fx::global(GlobalResource::Runtimes),
            fx::runtimes(vec![]),
        );
        assert!(!offered(&state, Provider::Claude));
    }

    #[::core::prelude::v1::test]
    fn later_and_never_suppress_offers_without_installing() {
        for action in [
            DesktopAction::IntegrationLater(Provider::Claude),
            DesktopAction::IntegrationNever(Provider::Claude),
        ] {
            let (mut state, _dir) = ready(false);
            state.apply(action.clone());
            assert!(!offered(&state, Provider::Claude));
            assert!(fx::sent(&mut state).is_empty());
            if matches!(action, DesktopAction::IntegrationNever(_)) {
                assert_eq!(
                    state.config.integration_prompts.claude,
                    meerkat::config::Prompt::Never
                );
            }
        }
    }

    #[::core::prelude::v1::test]
    fn install_uses_the_selected_remote_host_and_stale_click_is_rejected() {
        let (mut state, _dir) = ready(true);
        let host = fx::remote_host_id();
        assert!(offered(&state, Provider::Claude));
        assert!(current_host(&state, &host));
        assert!(!current_host(&state, &fx::host_id()));
        state.apply(DesktopAction::InstallIntegration(Provider::Claude));
        let sends: Vec<_> = state
            .take_worker_commands()
            .into_iter()
            .filter_map(|command| match command {
                WorkerCommand::Operation {
                    host_id, operation, ..
                } => Some((host_id, operation)),
                _ => None,
            })
            .collect();
        assert_eq!(sends.len(), 1);
        assert_eq!(sends[0].0, host);
        assert_eq!(
            sends[0].1,
            ClientOperation::Integrations(IntegrationOperation::Change {
                provider: Provider::Claude,
                expected_revision: 2,
                action: IntegrationAction::Install
            })
        );
        assert!(!offered(&state, Provider::Claude));
    }

    #[::core::prelude::v1::test]
    fn auto_update_notice_stays_dismissed_until_outcome_changes() {
        let (mut state, _dir) = ready(false);
        let update = |outcome| {
            fx::integrations(vec![IntegrationStatus {
                auto_update: Some(outcome),
                ..fx::plugin(Provider::Claude, IntegrationState::Installed, None, 3)
            }])
        };
        fx::deliver(
            &mut state,
            fx::global(GlobalResource::Integrations),
            update(IntegrationAutoUpdate::Updated {
                version: "0.2.0".into(),
            }),
        );
        assert!(notices(&state, Provider::Claude)[0].contains("0.2.0"));
        state.apply(DesktopAction::DismissIntegrationNotice(Provider::Claude));
        assert!(notices(&state, Provider::Claude).is_empty());
        fx::deliver(
            &mut state,
            fx::global(GlobalResource::Integrations),
            update(IntegrationAutoUpdate::StillOutdated),
        );
        assert!(notices(&state, Provider::Claude)[0].contains("older"));
    }

    #[::core::prelude::v1::test]
    fn requested_install_outcome_is_shown_until_dismissed() {
        use meerkat_protocol::view::ManagementJobState;
        let (mut state, _dir) = ready(false);
        state.apply(DesktopAction::InstallIntegration(Provider::Claude));
        let install = fx::one(&mut state);
        let installed = fx::plugin(Provider::Claude, IntegrationState::Installed, None, 3);
        fx::answer(
            &mut state,
            install.ticket,
            fx::integration_job(
                "job-1",
                Provider::Claude,
                IntegrationAction::Install,
                ManagementJobState::Succeeded,
                Some(installed.clone()),
                None,
            ),
        );
        fx::deliver(
            &mut state,
            fx::global(GlobalResource::Integrations),
            fx::integrations(vec![installed]),
        );
        assert_eq!(
            notices(&state, Provider::Claude),
            ["Installed. Run /reload-plugins in Claude Code sessions that are already open."]
        );
        state.apply(DesktopAction::DismissIntegrationNotice(Provider::Claude));
        assert!(notices(&state, Provider::Claude).is_empty());
    }
}
