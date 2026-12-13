use super::filter_label;
use crate::{
    session_list::Filter,
    state::{HostScope, State},
};
use meerkat_protocol::view::HostId;
pub(crate) enum Choice {
    Complete(&'static str),
    Filter(Filter),
    Project(HostId, String),
    Host(HostScope),
}

pub(crate) struct Candidate {
    pub(crate) label: String,
    pub(crate) detail: String,
    pub(crate) choice: Choice,
}

pub(crate) fn candidates(state: &State, query: &str) -> Vec<Candidate> {
    let locale = state.locale();
    let query = query.to_lowercase();
    if let Some(needle) = query.strip_prefix("/filter ") {
        let needle = needle.trim();
        return Filter::ALL
            .into_iter()
            .filter_map(|filter| {
                let label = filter_label(filter, locale);
                let keyword = match filter {
                    Filter::All => "all",
                    Filter::NeedsInput => "input",
                    Filter::ToReview => "review",
                    Filter::Running => "running",
                    Filter::Done => "done",
                    Filter::Archived => "archived",
                };
                (keyword.contains(needle) || label.to_lowercase().contains(needle)).then(|| {
                    Candidate {
                        label: label.into(),
                        detail: String::new(),
                        choice: Choice::Filter(filter),
                    }
                })
            })
            .collect();
    }
    if let Some(needle) = query.strip_prefix("/project ") {
        let needle = needle.trim();
        let hosts = state.scoped_hosts();
        let mut rows = Vec::new();
        for listed in &hosts {
            let Some((id, snapshot)) = listed
                .id
                .as_ref()
                .and_then(|id| state.snapshot(id).map(|snapshot| (id, snapshot)))
            else {
                continue;
            };
            for project in &snapshot.projects {
                if !project.name.to_lowercase().contains(needle)
                    && !project.path.to_lowercase().contains(needle)
                {
                    continue;
                }
                rows.push(Candidate {
                    label: if project.name.is_empty() {
                        project.path.clone()
                    } else {
                        project.name.clone()
                    },
                    detail: if hosts.len() > 1 {
                        format!("{} · {}", listed.name, project.path)
                    } else {
                        project.path.clone()
                    },
                    choice: Choice::Project(id.clone(), project.id.clone()),
                });
            }
        }
        rows.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.detail.cmp(&b.detail)));
        return rows;
    }
    if let Some(needle) = query.strip_prefix("/host ") {
        let needle = needle.trim();
        let hosts = state.used_hosts();
        if hosts.len() < 2 {
            return Vec::new();
        }
        let all = locale.text("All Hosts", "全部主机");
        let mut rows = Vec::new();
        if all.to_lowercase().contains(needle) || "all".contains(needle) {
            rows.push(Candidate {
                label: all.into(),
                detail: String::new(),
                choice: Choice::Host(HostScope::All),
            });
        }
        rows.extend(
            hosts
                .into_iter()
                .filter(|host| host.name.to_lowercase().contains(needle))
                .map(|host| Candidate {
                    label: host.name,
                    detail: host.status.unwrap_or_default(),
                    choice: Choice::Host(HostScope::One(host.key)),
                }),
        );
        return rows;
    }

    let mut rows = Vec::new();
    let mut add = |name: &str, detail: &str, choice| {
        if name.starts_with(query.trim_end()) || detail.to_lowercase().contains(&query[1..]) {
            rows.push(Candidate {
                label: name.into(),
                detail: detail.into(),
                choice,
            });
        }
    };
    add(
        "/project",
        locale.text("Focus a project", "聚焦项目"),
        Choice::Complete("/project "),
    );
    if state.used_hosts().len() > 1 {
        add(
            "/host",
            locale.text("Switch Host", "切换主机"),
            Choice::Complete("/host "),
        );
    }
    add(
        "/filter",
        locale.text("Filter by status", "按状态筛选"),
        Choice::Complete("/filter "),
    );
    rows
}
