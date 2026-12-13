use crate::state::State;
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::HostId;
pub(crate) const MULTI_COLOUR: usize = 7;
pub(crate) fn project_short(name: &str) -> String {
    if name.chars().count() <= 8 {
        return name.to_owned();
    }
    let parts: Vec<&str> = name
        .split(|c: char| matches!(c, '-' | '_' | '.') || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() > 1 {
        parts
            .iter()
            .filter_map(|part| part.chars().next())
            .take(3)
            .collect()
    } else {
        name.chars().take(3).collect()
    }
}

fn step_off(index: usize, host: usize) -> usize {
    let colour = (index + 3) % 8;
    if colour == host {
        (colour + 1) % 8
    } else {
        colour
    }
}

pub(crate) fn host_colour(state: &State, host: &HostId) -> usize {
    let key = state.host_key(host);
    state
        .used_hosts()
        .iter()
        .position(|used| used.key == key)
        .unwrap_or(0)
        % 8
}

pub(crate) fn project_colour(state: &State, host: &HostId, project: &str) -> usize {
    let index = state
        .listed_projects(host)
        .iter()
        .position(|listed| listed.id == project)
        .unwrap_or(0);
    step_off(index, host_colour(state, host))
}

pub(crate) fn project_name(state: &State, host: &HostId, project: &str) -> String {
    state
        .listed_projects(host)
        .iter()
        .find(|listed| listed.id == project)
        .map(|listed| listed.name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| {
            let project = meerkat_presentation::paths::plain_path(project);
            std::path::Path::new(&project)
                .file_name()
                .map_or_else(|| project.to_owned(), |name| name.to_string_lossy().into())
        })
}

fn tabs_en(count: usize) -> String {
    if count == 1 {
        "1 tab".into()
    } else {
        format!("{count} tabs")
    }
}

pub(crate) fn fold_hint(locale: Locale, count: usize, folded: bool) -> String {
    let tabs = tabs_en(count);
    match (locale, folded) {
        (Locale::English, false) => format!("{tabs} · click to fold"),
        (Locale::English, true) => format!("{tabs} · click to unfold"),
        (Locale::Chinese, false) => format!("{count} 个标签 · 点击折叠"),
        (Locale::Chinese, true) => format!("{count} 个标签 · 点击展开"),
    }
}
