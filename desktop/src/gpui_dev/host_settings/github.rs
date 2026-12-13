use super::*;
use meerkat_presentation::time;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) fn quota(view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let state = &view.state;
    let locale = state.locale();
    let entry = state.github_quota.current();
    let pending = entry.is_some_and(|entry| entry.pending.is_some());
    if let Some(slot) = state.settings_slot() {
        if !slot.client.welcome.capabilities.github {
            return note(
                locale.text(
                    "Update this Host to query its GitHub API budget.",
                    "更新此 Host 后即可查询 GitHub API 额度。",
                ),
                cx,
            );
        }
        if slot.client.welcome.role != meerkat_protocol::view::DeviceRole::Owner {
            return note(
                locale.text(
                    "Only the Host owner can query the GitHub account budget.",
                    "仅主机所有者可查询 GitHub 账号额度。",
                ),
                cx,
            );
        }
    }
    let result = entry.and_then(|entry| entry.result.as_ref());
    let mut actions = div().flex().items_center().justify_end().gap_2();
    if let Some(Ok((_, updated))) = result {
        actions = actions.justify_between().child(note(
            format!(
                "{} {}",
                locale.text("Updated", "更新于"),
                time::relative(SystemTime::now(), *updated, time::utc_offset(), locale)
            ),
            cx,
        ));
    }
    let mut panel = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(actions.child(action_button(
            "refresh-github-quota",
            locale.text("Refresh", "刷新"),
            state.settings_online() && !pending,
            DesktopAction::RefreshGithubQuota,
            cx,
        )));
    if !state.settings_online() {
        return panel;
    }
    if pending {
        panel = panel.child(note(
            locale.text("Reading GitHub API budget…", "正在读取 GitHub API 额度…"),
            cx,
        ));
    }
    let status = match result {
        Some(Ok((status, _))) => status,
        Some(Err(message)) => {
            return panel.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(message.clone()),
            );
        }
        None => return panel,
    };
    if !status.account.is_empty() {
        panel = panel.child(
            div()
                .text_sm()
                .child(format!("GitHub · @{}", status.account)),
        );
    }
    if !status.message.is_empty() {
        panel = panel.child(note(status.message.clone(), cx));
    }
    let mut limits = card(cx);
    let now = SystemTime::now();
    let offset = time::utc_offset();
    for bucket in &status.buckets {
        let name = match bucket.name.to_ascii_lowercase().as_str() {
            "core" | "rest" => "REST API",
            "search" => "Search API",
            "graphql" => "GraphQL API",
            _ => &bucket.name,
        };
        let mut details = format!("{} / {}", bucket.remaining, bucket.limit);
        if let Ok(seconds) = u64::try_from(bucket.reset_unix_seconds)
            && seconds > 0
            && let Some(at) = UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
        {
            details.push_str(&format!(
                " · {} {}",
                locale.text("Resets", "重置于"),
                time::reset_time(now, at, offset, locale)
            ));
        }
        limits = limits.child(
            row()
                .child(div().text_sm().child(name.to_owned()))
                .child(note(details, cx)),
        );
    }
    panel.when(!status.buckets.is_empty(), |panel| panel.child(limits))
}
