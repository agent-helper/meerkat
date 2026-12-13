use super::*;
use crate::state::github_projects::{GithubProjectAction as Action, ProjectKey};
use gpui_kit::{
    base::SelectableText,
    component::{Icon, dialog::Dialog},
};
use std::sync::Arc;

pub(in crate::gpui_dev) fn entry(key: ProjectKey) -> DesktopAction {
    DesktopAction::GithubProject(Action::Open(key))
}

pub(in crate::gpui_dev) fn more(key: ProjectKey) -> DesktopAction {
    DesktopAction::GithubProject(Action::More(key))
}

pub(in crate::gpui_dev) fn project_icon(
    entity: &WeakEntity<Conversation>,
    key: ProjectKey,
    fallback: IconName,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    sized_project_icon(entity, key, fallback, px(14.), window, cx)
}

pub(super) fn sized_project_icon(
    entity: &WeakEntity<Conversation>,
    key: ProjectKey,
    fallback: IconName,
    size: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    if let Some(owner) = entity.upgrade() {
        let state = &owner.read(cx).state;
        let repos = &state.github_projects;
        if let Some(bytes) = repos.icon(&key) {
            let image = window.use_keyed_state(
                SharedString::from(format!(
                    "github-icon/{}/{}/{:p}",
                    key.0.as_str(),
                    key.1,
                    bytes.as_ptr()
                )),
                cx,
                |_, _| {
                    (
                        bytes.clone(),
                        Arc::new(gpui_kit::Image::from_bytes(
                            ImageFormat::Png,
                            bytes.to_vec(),
                        )),
                    )
                },
            );
            return img(image.read(cx).1.clone())
                .size(size)
                .flex_none()
                .into_any_element();
        }
        if repos.needs_icon(&key) {
            let entity = entity.clone();
            window.defer(cx, move |window, cx| {
                let _ = entity.update(cx, |view, cx| {
                    if view.state.github_projects.needs_icon(&key) {
                        view.dispatch(
                            DesktopAction::GithubProject(Action::LoadIcon(key)),
                            window,
                            cx,
                        );
                    }
                });
            });
        }
    }
    Icon::new(fallback)
        .size(size)
        .text_color(cx.theme().muted_foreground)
        .into_any_element()
}

pub(super) fn content(
    mut dialog: Dialog,
    entity: &WeakEntity<Conversation>,
    input: &Entity<InputState>,
    view: &Conversation,
    icon: Option<AnyElement>,
    cx: &App,
) -> Dialog {
    let Some(page) = &view.state.github_projects.page else {
        return dialog;
    };
    let locale = view.state.locale();
    let repo = view.state.github_projects.repository(&page.key);
    let project = view
        .state
        .listed_projects(&page.key.0)
        .iter()
        .find(|p| p.id == page.key.1);
    let project_name = project.map(|p| p.name.as_str()).unwrap_or(&page.key.1);
    dialog = dialog.width(px(580.));
    if page.more {
        let refreshing = view.state.github_projects.refreshing(&page.key);
        let available = view.state.can_refresh_project_icon(&page.key);
        let identity = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .truncate()
                    .font_semibold()
                    .child(project_name.to_owned()),
            )
            .when_some(
                repo.filter(|repo| !repo.slug.is_empty()),
                |identity, repo| {
                    identity.child(
                        div()
                            .truncate()
                            .text_xs()
                            .font_normal()
                            .text_color(cx.theme().muted_foreground)
                            .child(repo.slug.clone()),
                    )
                },
            );
        let row = div()
            .flex()
            .w_full()
            .items_center()
            .gap_3()
            .pr_7()
            .child(
                div()
                    .size_11()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .children(icon),
            )
            .child(identity)
            .child(
                button(
                    "project-icon-refresh",
                    if refreshing {
                        locale.text("Refreshing…", "正在刷新…")
                    } else {
                        locale.text("Refresh icon", "刷新图标")
                    },
                    entity,
                    DesktopAction::GithubProject(Action::RefreshIcon),
                )
                .small()
                .icon(IconName::RefreshCw)
                .when(
                    view.state.hosts.slot(&page.key.0).is_some_and(|slot| {
                        let caps = &slot.client.welcome.capabilities;
                        caps.github && !caps.github_icon_refresh
                    }),
                    |button| {
                        button.tooltip(locale.text(
                            "Update this Host to refresh project icons",
                            "更新此 Host 后可刷新项目图标",
                        ))
                    },
                )
                .disabled(refreshing || !available),
            );
        dialog = dialog.title(row);
        if let Some(error) = &page.icon_error {
            dialog = dialog.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error.clone()),
            );
        }
        if !page.show_issues {
            return dialog;
        }
        dialog = dialog.child(
            div()
                .mt_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_4()
                .pb_2()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(gpui_kit::assets::IconName::CircleDot)
                        .size_4()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(div().text_sm().font_semibold().child("GitHub Issues")),
        );
    } else {
        let name = repo
            .map(|repo| {
                if page.upstream {
                    &repo.parent
                } else {
                    &repo.slug
                }
            })
            .filter(|slug| !slug.is_empty())
            .map_or(project_name, String::as_str);
        dialog = dialog.title(format!("{name} · GitHub Issues"));
    }
    if let Some(repo) = repo.filter(|r| !r.parent.is_empty() && page.selected.is_none()) {
        let mut choices = div().pb_2().flex().gap_2().items_center();
        for (upstream, label, slug) in [
            (false, locale.text("Origin", "当前仓库"), &repo.slug),
            (true, locale.text("Upstream", "上游仓库"), &repo.parent),
        ] {
            let entity = entity.clone();
            let input = input.clone();
            choices = choices.child(
                Button::new(if upstream {
                    "github-issues-upstream"
                } else {
                    "github-issues-origin"
                })
                .small()
                .label(label)
                .tooltip(slug.clone())
                .when(page.upstream == upstream, |button| button.primary())
                .on_click(move |_, w, cx| {
                    let query = input.read(cx).value().to_string();
                    let _ = entity.update(cx, |view, cx| {
                        view.dispatch(
                            DesktopAction::GithubProject(Action::SetUpstream(upstream, query)),
                            w,
                            cx,
                        )
                    });
                }),
            );
        }
        dialog = dialog.child(choices);
    }
    if let Some(error) = &page.error {
        dialog = dialog.child(div().text_color(cx.theme().danger).child(error.clone()));
    }
    if page.selected.is_some() {
        let mut footer = div().flex().justify_between().gap_2().child(button(
            "github-issues-back",
            locale.text("Back to issues", "返回列表"),
            entity,
            DesktopAction::GithubProject(Action::Back),
        ));
        if let Some(issue) = &page.detail {
            let mut detail = div()
                .id("github-issue-detail")
                .h(px(300.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .font_semibold()
                        .child(format!("#{} {}", issue.number, issue.title)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{} · {}", issue.author, issue.state)),
                )
                .child(
                    div()
                        .text_sm()
                        .child(SelectableText::new("github-issue-body", issue.body.clone())),
                );
            if !issue.comments.is_empty() {
                detail = detail.child(div().font_semibold().child(locale.text("Comments", "评论")));
            }
            for (index, comment) in issue.comments.iter().enumerate() {
                detail = detail.child(
                    div()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .pt_2()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .child(comment.author.clone()),
                        )
                        .child(div().text_sm().child(SelectableText::new(
                            ("github-issue-comment", index),
                            comment.body.clone(),
                        ))),
                );
            }
            dialog = dialog.child(detail);
            footer = footer.child(
                button(
                    "github-issue-open",
                    locale.text("Open on GitHub", "在 GitHub 打开"),
                    entity,
                    DesktopAction::OpenUrl(issue.url.clone()),
                )
                .ghost(),
            );
            footer = footer.child(
                button(
                    "github-issue-draft",
                    locale.text("New session from issue", "从 Issue 新建会话"),
                    entity,
                    DesktopAction::GithubProject(Action::Draft(issue.number)),
                )
                .primary(),
            );
        } else if page.waiting {
            dialog = dialog.child(locale.text("Loading issue…", "正在加载 Issue…"));
        }
        return dialog.footer(footer);
    }

    let owner = entity.clone();
    let query = input.clone();
    dialog = dialog.child(
        div()
            .flex()
            .gap_2()
            .items_center()
            .child(div().flex_1().min_w_0().child(Input::new(input)))
            .child(
                Button::new("github-issue-search")
                    .label(locale.text("Search", "搜索"))
                    .on_click(move |_, window, cx| {
                        let text = query.read(cx).value().to_string();
                        let _ = owner.update(cx, |view, cx| {
                            view.dispatch(
                                DesktopAction::GithubProject(Action::Search(text)),
                                window,
                                cx,
                            )
                        });
                    }),
            ),
    );
    if page.waiting || page.issues.is_empty() {
        if page.error.is_none() {
            let message = if page.waiting {
                locale.text("Loading issues…", "正在加载 Issue…")
            } else {
                locale.text("No matching issues", "没有符合条件的 Issue")
            };
            dialog = dialog.child(
                div()
                    .mt_2()
                    .py_5()
                    .text_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(message),
            );
        }
        return dialog;
    }
    let issues = page.issues.clone();
    let owner = entity.clone();
    let list = uniform_list("github-issue-list", issues.len(), move |range, _, cx| {
        range
            .map(|i| {
                let issue = &issues[i];
                let number = issue.number;
                let entity = owner.clone();
                div().h(px(44.)).child(
                    Button::new(SharedString::from(format!("github-issue/{number}")))
                        .ghost()
                        .w_full()
                        .h_full()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_left()
                                .truncate()
                                .child(format!("#{number} {}", issue.title)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(issue.state.clone()),
                        )
                        .on_click(move |_, window, cx| {
                            let _ = entity.update(cx, |view, cx| {
                                view.dispatch(
                                    DesktopAction::GithubProject(Action::Select(number)),
                                    window,
                                    cx,
                                )
                            });
                        }),
                )
            })
            .collect::<Vec<_>>()
    });
    dialog.child(
        div()
            .mt_2()
            .h(px((page.issues.len().min(7) * 44) as f32))
            .child(list.h_full()),
    )
}
