use super::{Conversation, DesktopAction, Selection, host_settings};
use crate::{
    state::Origin,
    ui_support::{progress, texts},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, Selectable, Sizable, Size,
        button::{Button, ButtonVariants},
        menu::{DropdownMenu, PopupMenu, PopupMenuItem},
        popover::Popover,
        scroll::ScrollableElement,
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_protocol::view::{HostId, PendingKind, ProjectAvailability, Provider, SessionLocation};

type ClickHandler = std::rc::Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

struct UsageTooltip {
    conversation: Entity<Conversation>,
    host: HostId,
    provider: Provider,
    watching: bool,
}

impl UsageTooltip {
    fn open(
        conversation: Entity<Conversation>,
        host: HostId,
        provider: Provider,
        cx: &mut App,
    ) -> AnyView {
        let watching = conversation.update(cx, |view, _| {
            let watching = view.state.watch_agent_usage(&host, provider);
            view.send_commands();
            watching
        });
        cx.new(|cx| {
            cx.observe(&conversation, |_, _, cx| cx.notify()).detach();
            cx.on_release(|this: &mut Self, cx| {
                if this.watching {
                    this.conversation.update(cx, |view, _| {
                        view.state.unwatch_agent_usage(&this.host, this.provider);
                        view.send_commands();
                    });
                }
            })
            .detach();
            Self {
                conversation,
                host,
                provider,
                watching,
            }
        })
        .into()
    }
}

impl Render for UsageTooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.conversation.read(cx).state;
        let locale = state.locale();
        let online = state.hosts.slot(&self.host).is_some_and(|slot| {
            slot.connection_state == meerkat_client::ConnectionState::Connected
        });
        let value = state.account_usage(&self.host, self.provider);
        let panel = super::settings::card(cx)
            .w(px(360.))
            .shadow_md()
            .text_color(cx.theme().foreground);
        if (!online || !self.watching) && value.is_none() {
            return panel.p_3().child(if online {
                locale.text("Usage unavailable", "用量不可用")
            } else {
                locale.text("Host is offline", "主机未连接")
            });
        }
        panel.child(host_settings::agent_usage(
            self.provider,
            value,
            locale,
            None,
            cx,
        ))
    }
}

#[derive(Clone)]
struct Choice {
    label: SharedString,
    checked: bool,
    disabled: bool,
    handler: Option<ClickHandler>,
}

impl Choice {
    fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            checked: false,
            disabled: false,
            handler: None,
        }
    }

    fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.handler = Some(std::rc::Rc::new(handler));
        self
    }

    fn into_item(self) -> PopupMenuItem {
        let item = PopupMenuItem::new(self.label)
            .checked(self.checked)
            .disabled(self.disabled);
        match self.handler {
            Some(handler) => item.on_click(move |event, window, cx| handler(event, window, cx)),
            None => item,
        }
    }
}

fn choice_menu(menu: PopupMenu, choices: &[Choice]) -> PopupMenu {
    choices
        .iter()
        .cloned()
        .fold(menu, |menu, choice| menu.item(choice.into_item()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Placement {
    AboveInput,
    Footer,
}

/// The fill ends under the percentage label. Reserve space for both labels even
/// in a narrow split pane or when the window is full.
pub(super) fn context_meter(view: &Conversation, key: &Selection, cx: &App) -> Option<Div> {
    let usage = view
        .state
        .shown_of(key)?
        .detail?
        .transcript
        .context_window?;
    let percent = usage.percent();
    let muted = cx.theme().muted_foreground;
    let labels = div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .child(div().w(relative(percent / 100.)))
                .child(div().flex_none().child(format!("{percent:.0}%"))),
        )
        .child(progress::compact(usage.capacity).to_uppercase());
    let track = div()
        .h(px(1.))
        .w_full()
        .bg(cx.theme().border)
        .child(div().h_full().w(relative(percent / 100.)).bg(muted));
    Some(
        super::reading_column()
            .px_3()
            .text_xs()
            .text_color(muted)
            .child(labels)
            .child(track),
    )
}

pub(super) fn render(
    view: &Conversation,
    key: &Selection,
    compact: bool,
    placement: Placement,
    cx: &mut Context<Conversation>,
) -> Option<Div> {
    let shown = view.state.shown_of(key)?;
    let provider = shown.provider()?;
    let draft = shown.draft;
    let above_input = placement == Placement::AboveInput;
    if above_input && draft.is_none() {
        return None;
    }
    let locale = view.state.locale();
    let online = shown.online && !shown.external();
    let chat_style = view.state.config.input_style.is_chat();
    let button_size = if chat_style {
        Size::Small
    } else {
        Size::XSmall
    };
    let mut bar = div()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .when(!above_input && !chat_style, |bar| {
            bar.border_t_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
        });
    let entity = cx.weak_entity();
    let selection = key.clone();
    let listener = move |action: DesktopAction| {
        let view = entity.clone();
        let key = selection.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |view, cx| {
                if let DesktopAction::SetAgentPermission(preset) = action
                    && texts::risky(texts::value(preset))
                {
                    view.pane_action(&key, DesktopAction::SelectPane(key.clone()), window, cx);
                    host_settings::confirm_action(
                        view,
                        locale.text("Enable full access?", "启用完全访问？"),
                        locale.text("Enable", "启用"),
                        action.clone(),
                        window,
                        cx,
                    );
                } else {
                    view.pane_action(&key, action.clone(), window, cx);
                }
            });
        }
    };
    if chat_style == above_input
        && let Some(draft) = draft
        && let Origin::New { location, .. } = &draft.origin
    {
        let projects = view.state.listed_projects(shown.host_id);
        let project = projects
            .iter()
            .find(|p| matches!(location, SessionLocation::Project(id) if *id == p.id));
        let label = match location {
            SessionLocation::Directory(path) => meerkat_presentation::paths::plain_path(path),
            _ => project
                .map(|p| p.name.clone())
                .unwrap_or_else(|| locale.text("No project", "未关联项目").into()),
        };
        let items = std::iter::once(
            Choice::new(locale.text("No project", "未关联项目"))
                .checked(matches!(location, SessionLocation::Default))
                .on_click(listener(DesktopAction::SetAgentCwd(String::new()))),
        )
        .chain(projects.iter().map(|p| {
            Choice::new(p.name.clone())
                .checked(project.is_some_and(|selected| selected.id == p.id))
                .disabled(p.availability != ProjectAvailability::Available)
                .on_click(listener(DesktopAction::SetAgentCwd(p.path.clone())))
        }))
        .collect::<Vec<_>>();
        bar = bar.child(
            Button::new("project")
                .with_size(button_size)
                .ghost()
                .icon(IconName::Folder)
                .label(label)
                .max_w(px(165.))
                .disabled(!online)
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                    items
                        .iter()
                        .cloned()
                        .fold(menu, |menu, item| menu.item(item.into_item()))
                }),
        );
        if project.is_some_and(|p| p.git) || draft.worktree {
            bar = bar.child(
                Button::new("worktree")
                    .with_size(button_size)
                    .ghost()
                    .disabled(!online)
                    .label(if draft.worktree {
                        locale.text("New worktree", "新 worktree")
                    } else {
                        locale.text("Local", "本地")
                    })
                    .on_click(listener(DesktopAction::SetAgentWorktree(!draft.worktree))),
            );
        }
    }

    let mut status = (!above_input && draft.is_none())
        .then(|| session_status(view, key, compact, chat_style, cx))
        .flatten();
    if !chat_style {
        bar = bar.children(status.take());
        if !above_input
            && view.can_send(key)
            && !super::fork::readonly(&view.state, key)
            && let Some(usage) = shown.detail.and_then(|d| d.transcript.context_window)
        {
            let percent = usage.percent();
            bar = bar.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        gpui_kit::component::progress::ProgressCircle::new("context-window")
                            .small()
                            .value(percent)
                            .color(cx.theme().muted_foreground)
                            .accessibility_label(locale.text("Context window usage", "上下文占用")),
                    )
                    .child(format!("{percent:.0}%")),
            );
        }
    }
    if above_input || (!chat_style && draft.is_some()) {
        bar = bar.child(div().flex_1());
    }

    let configuration = shown.configuration;
    if !above_input {
        let resuming = if shown.resumable() {
            shown
                .summary
                .and_then(|summary| summary.presentation.as_ref())
                .map(|presentation| presentation.kind)
        } else {
            None
        };
        let (permission, permission_label) = texts::permission_caption(
            provider,
            draft.map(|d| d.permission),
            configuration.map(|c| &c.permission),
            resuming,
            locale,
        );
        let permission_label = SharedString::from(permission_label.to_owned());
        let permissions = if let Some(c) = configuration {
            c.permission
                .options
                .iter()
                .map(|opt| (opt.id, opt.available))
                .collect::<Vec<_>>()
        } else {
            texts::presets(provider)
                .iter()
                .map(|value| (*value, true))
                .collect()
        };
        let permission_items = permissions
            .into_iter()
            .filter_map(|(value, available)| {
                Some(
                    Choice::new(texts::permission_title(provider, value, locale))
                        .checked(permission == Some(value))
                        .disabled(!available)
                        .on_click(listener(DesktopAction::SetAgentPermission(
                            texts::selection(value)?,
                        ))),
                )
            })
            .collect::<Vec<_>>();
        bar = bar.child(
            Button::new("permission")
                .with_size(button_size)
                .ghost()
                .disabled(
                    !online
                        || (draft.is_none() && configuration.is_none())
                        || permission_items.is_empty(),
                )
                .accessibility_label(permission_label.clone())
                .when(compact, |button| {
                    button
                        .icon(IconName::Shield)
                        .tooltip(permission_label.clone())
                })
                .when(!compact, |button| button.label(permission_label))
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                    choice_menu(menu, &permission_items)
                }),
        );
        if let Some(error) = configuration.and_then(|c| c.permission.error.as_ref()) {
            bar = bar.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(texts::failure(error, locale, shown.cwd(), true)),
            );
        }
    }

    if chat_style && !above_input {
        bar = bar.child(div().flex_1());
    }
    if above_input {
        let agent_name = |provider| match provider {
            Provider::Claude => "Claude",
            Provider::Codex => "Codex",
            Provider::Antigravity => "Antigravity",
        };
        bar = bar.child(
            Button::new("agent")
                .with_size(button_size)
                .ghost()
                .child(super::agent_icon(provider, 14.))
                .accessibility_label(agent_name(provider))
                .when(!compact, |button| button.label(agent_name(provider)))
                .when(compact, |button| button.tooltip(agent_name(provider)))
                .disabled(!online)
                .dropdown_menu_with_anchor(Anchor::BottomRight, move |menu, _, _| {
                    [Provider::Claude, Provider::Codex, Provider::Antigravity]
                        .into_iter()
                        .fold(menu, |menu, agent| {
                            let name = agent_name(agent);
                            menu.item(
                                PopupMenuItem::element(move |_, _| {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(super::agent_icon(agent, 14.))
                                        .child(Text::new(name.into(), name.into()))
                                })
                                .checked(provider == agent)
                                .on_click(listener(DesktopAction::SetChatAgent(agent))),
                            )
                        })
                }),
        );
        return Some(bar);
    }

    let mut tuning = div().min_w_0().flex().items_center().gap_1();
    if draft.is_none() {
        let host = shown.host_id.clone();
        let conversation = cx.entity();
        tuning = tuning.child(
            div()
                .id("session-agent-usage")
                .px_1()
                .child(super::agent_icon(provider, 14.))
                .tooltip(move |_, cx| {
                    UsageTooltip::open(conversation.clone(), host.clone(), provider, cx)
                }),
        );
    }
    let model = draft.and_then(|d| d.model.as_deref()).or_else(|| {
        configuration.and_then(|c| c.model.pending.as_deref().or(c.model.current.as_deref()))
    });
    let effort = draft.and_then(|d| d.effort.as_deref()).or_else(|| {
        configuration.and_then(|c| c.effort.pending.as_deref().or(c.effort.current.as_deref()))
    });
    let models = view.state.models(shown.host_id, provider);
    let model_label = models
        .and_then(|m| m.items.iter().find(|m| Some(m.id.as_str()) == model))
        .map(|m| m.name.as_str())
        .or(model)
        .or_else(|| configuration.and_then(|c| c.model.name.as_deref()))
        .unwrap_or_else(|| locale.text("Default model", "默认模型"));
    let model_title = locale.text("Model", "模型");
    let effort_title = locale.text("Reasoning effort", "推理强度");
    let models_unavailable = if models.is_some() {
        locale.text("No models available", "暂无可用模型")
    } else {
        locale.text("Loading models…", "正在加载模型…")
    };
    let changing_model = shown
        .address
        .zip(configuration)
        .is_some_and(|(address, c)| {
            view.state
                .hosts
                .model_change_pending(shown.host_id, address, c.revision)
        });
    let disabled =
        changing_model || shown.external() || (draft.is_none() && configuration.is_none());
    let items = models
        .into_iter()
        .flat_map(|m| &m.items)
        .map(|m| (m.id.clone(), m.name.clone()))
        .collect::<Vec<_>>();
    let efforts = configuration
        .map(|c| c.effort.options.as_slice())
        .or_else(|| {
            models.and_then(|m| {
                m.items
                    .iter()
                    .find(|m| model.map_or(m.default, |id| id == m.id))
                    .map(|m| m.efforts.as_slice())
            })
        })
        .unwrap_or_default()
        .to_vec();

    let label = effort
        .filter(|_| provider != Provider::Antigravity || model.is_none())
        .map_or_else(
            || model_label.to_owned(),
            |level| format!("{model_label} · {}", texts::effort_name(level, locale)),
        );
    let model = model.map(str::to_owned);
    let effort = effort.map(str::to_owned);
    let description = locale.text("Model and reasoning effort", "模型和推理强度");
    let want = listener(DesktopAction::WantAgentModels);
    let trigger = Button::new("model")
        .with_size(button_size)
        .ghost()
        .accessibility_label(format!("{description}, {label}"))
        .label(label)
        .child(Icon::new(IconName::ChevronDown).size(px(12.)))
        .tooltip(description)
        .max_w(if compact { px(150.) } else { px(220.) })
        .disabled(!online);
    tuning = if online {
        let listener = listener.clone();
        let picker_focus = view.panes[key].model_picker_focus.clone();
        tuning.child(
            Popover::new("model-picker")
                .anchor(Anchor::BottomRight)
                .w(px(260.))
                .p_1()
                .trigger(trigger)
                .track_focus(&picker_focus)
                .content(move |_, window, cx| {
                    let muted = cx.theme().muted_foreground;
                    let accent = cx.theme().primary;
                    let heading = |label| {
                        div()
                            .px_2()
                            .pt_1()
                            .pb_0p5()
                            .text_xs()
                            .text_color(muted)
                            .child(label)
                    };
                    let scroll = window
                        .use_keyed_state("model-scroll", cx, |_, _| ScrollHandle::new())
                        .read(cx)
                        .clone();
                    let mut model_focus = Vec::new();
                    let models = div()
                        .id("model-options")
                        .flex()
                        .flex_col()
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .when(items.is_empty(), |list| {
                            list.child(heading(models_unavailable))
                        })
                        .children(items.iter().enumerate().map(|(index, (id, name))| {
                            let selected = model.as_ref() == Some(id);
                            let row =
                                ElementId::from(SharedString::from(format!("model-option/{id}")));
                            let focus = window
                                .use_keyed_state(
                                    (row.clone(), index.to_string()),
                                    cx,
                                    |window, cx| {
                                        let focus = cx.focus_handle();
                                        let scroll = scroll.clone();
                                        let subscription =
                                            window.on_focus_in(&focus, cx, move |window, _| {
                                                scroll.scroll_to_item(index);
                                                window.refresh();
                                            });
                                        (focus, subscription)
                                    },
                                )
                                .read(cx)
                                .0
                                .clone();
                            model_focus.push(focus.clone());
                            Button::new(row)
                                .small()
                                .ghost()
                                .w_full()
                                .track_focus(&focus)
                                .accessibility_label(if selected {
                                    format!("{name}, {}", locale.text("selected", "已选中"))
                                } else {
                                    name.clone()
                                })
                                .disabled(disabled)
                                .child(super::agent_icon(provider, 14.))
                                .child(div().flex_1().min_w_0().text_ellipsis().child(name.clone()))
                                .when(selected, |row| {
                                    row.child(
                                        Icon::new(IconName::Check).size(px(14.)).text_color(accent),
                                    )
                                })
                                .on_click(listener(DesktopAction::SetAgentModel(id.clone())))
                        }))
                        .vertical_scrollbar(&scroll);
                    div()
                        .id("model-picker-content")
                        .flex()
                        .flex_col()
                        .track_focus(&picker_focus)
                        .when(!disabled && !model_focus.is_empty(), |panel| {
                            panel.on_key_down(move |event, window, cx| {
                                let count = model_focus.len();
                                let focused =
                                    model_focus.iter().position(|row| row.is_focused(window));
                                let next = match event.keystroke.key.as_str() {
                                    "down" => focused.map_or(0, |row| (row + 1) % count),
                                    "up" => focused
                                        .filter(|row| *row > 0)
                                        .map_or(count - 1, |row| row - 1),
                                    _ => return,
                                };
                                model_focus[next].focus(window, cx);
                                cx.stop_propagation();
                            })
                        })
                        .child(heading(model_title))
                        .child(models)
                        .when(!efforts.is_empty(), |panel| {
                            let popover = cx.entity().downgrade();
                            panel
                                .child(div().mx_1().my_1().h(px(1.)).bg(cx.theme().border))
                                .child(heading(effort_title))
                                .child(div().flex().flex_wrap().gap_0p5().p_1().children(
                                    efforts.iter().map(|level| {
                                        let popover = popover.clone();
                                        let choose =
                                            listener(DesktopAction::SetAgentEffort(level.clone()));
                                        Button::new(SharedString::from(format!(
                                            "effort-option/{level}"
                                        )))
                                        .xsmall()
                                        .px_2()
                                        .ghost()
                                        .selected(effort.as_ref() == Some(level))
                                        .disabled(disabled)
                                        .label(texts::effort_name(level, locale).to_owned())
                                        .on_click(
                                            move |event, window, cx| {
                                                let _ = popover.update(cx, |state, cx| {
                                                    state.dismiss(window, cx)
                                                });
                                                choose(event, window, cx);
                                                window.refresh();
                                            },
                                        )
                                    }),
                                ))
                        })
                })
                .on_open_change(move |open, window, cx| {
                    if *open {
                        want(&ClickEvent::default(), window, cx);
                    }
                }),
        )
    } else {
        tuning.child(trigger)
    };
    bar = bar.child(tuning);

    let agent_count = view.state.transcript_of(key).map_or(0, |transcript| {
        crate::ui_support::progress::agents(&transcript).count()
    });
    if agent_count > 0 {
        bar = bar.child(
            Button::new("background-agents")
                .with_size(button_size)
                .ghost()
                .label(if compact {
                    format!("{agent_count} Agent")
                } else {
                    match locale {
                        meerkat_presentation::language::Locale::Chinese => {
                            format!("{agent_count} 个后台 Agent")
                        }
                        meerkat_presentation::language::Locale::English => {
                            format!("{agent_count} background agents")
                        }
                    }
                })
                .on_click(listener(DesktopAction::ShowAgents(None))),
        );
    }

    Some(bar.children(status))
}

fn session_status(
    view: &Conversation,
    key: &Selection,
    compact: bool,
    chat_style: bool,
    cx: &mut Context<Conversation>,
) -> Option<Div> {
    let shown = view.state.shown_of(key)?;
    let summary = shown.summary?;
    let locale = view.state.locale();
    let pending = shown.detail.and_then(|detail| detail.pending.first());
    let waiting =
        summary.state.waiting_approval || summary.state.waiting_input || pending.is_some();
    let running = shown.online && summary.state.running && !waiting;
    if chat_style && running {
        return None;
    }
    let mut icon = None;
    let mut detail = None;
    let status = if !shown.online {
        locale.text("Offline", "未连接")
    } else if waiting {
        icon = Some((IconName::Square, cx.theme().warning));
        match pending.map(|request| request.kind) {
            Some(PendingKind::Plan) => locale.text("Waiting for confirmation", "待确认"),
            Some(PendingKind::Question) => locale.text("Waiting for input", "待回答"),
            None if summary.state.waiting_input => locale.text("Waiting for input", "待回答"),
            _ => locale.text("Waiting for approval", "待审批"),
        }
    } else if running {
        icon = Some((IconName::LoaderCircle, cx.theme().muted_foreground));
        if !compact {
            detail = progress::run_line_of(&view.state, key);
        }
        locale.text("Running", "运行中")
    } else if summary.error.is_some() {
        locale.text("Turn failed", "执行失败")
    } else if summary.state.unread {
        locale.text("To review", "待审阅")
    } else if chat_style {
        return None;
    } else {
        icon = Some((IconName::Check, cx.theme().success));
        locale.text("Ready", "已就绪")
    };
    let label = detail.as_ref().map_or_else(
        || status.to_owned(),
        |line| {
            line.object.as_ref().map_or_else(
                || line.words.clone(),
                |object| {
                    format!(
                        "{} {}",
                        line.words,
                        object.lines().last().unwrap_or_default().trim()
                    )
                },
            )
        },
    );
    let full = detail
        .and_then(|line| line.full)
        .unwrap_or_else(|| label.clone());
    let content = div()
        .flex()
        .min_w_0()
        .items_center()
        .gap_1()
        .children(icon.map(|(icon, color)| Icon::new(icon).size(px(12.)).text_color(color)))
        .child(div().min_w_0().truncate().child(label));
    let mut status_row = div()
        .flex()
        .min_w_0()
        .items_center()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .when(!chat_style, |row| row.flex_1());
    if shown.online && !shown.external() && pending.is_some() {
        let key = key.clone();
        let action = locale.text("Go to pending request", "跳到待处理请求");
        status_row = status_row.child(
            Button::new("jump-to-pending")
                .xsmall()
                .ghost()
                .accessibility_label(action)
                .tooltip(action)
                .child(content)
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.pane_action(&key, DesktopAction::SelectPane(key.clone()), window, cx);
                    if let Some(pane) = view.panes.get(&key) {
                        pane.transcript.read(cx).reveal_footer();
                        window.refresh();
                    }
                })),
        );
    } else if running {
        status_row = status_row.child(content.id("composer-run-status").tooltip(
            move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
            },
        ));
    } else {
        status_row = status_row.child(content);
    }
    Some(status_row)
}
