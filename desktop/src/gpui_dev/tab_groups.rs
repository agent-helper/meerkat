//! The strip and keyboard navigation share the State's folding model.
use crate::state::{Selection, TabGroup, TabHostRun};
use std::collections::HashSet;

#[derive(Debug, PartialEq)]
pub(super) enum Item {
    Group {
        group: TabGroup,
        count: usize,
        folded: bool,
    },
    Tab(Selection),
}

/// An inclusive range of visible strip items. Parent lines paint first.
pub(super) struct Span {
    pub group: TabGroup,
    pub first: usize,
    pub last: usize,
}

#[cfg(test)]
fn items(runs: Vec<TabHostRun>, folded: &HashSet<TabGroup>) -> Vec<Item> {
    layout(runs, folded).0
}

pub(super) fn layout(runs: Vec<TabHostRun>, folded: &HashSet<TabGroup>) -> (Vec<Item>, Vec<Span>) {
    let mut items = Vec::new();
    let mut spans = Vec::new();
    for host in runs {
        let host_group = host
            .grouped
            .then(|| {
                host.host
                    .clone()
                    .map(TabGroup::Host)
                    .or(host.multi.then_some(TabGroup::Multi))
            })
            .flatten();
        let host_span = host_group.map(|group| {
            let count = host.runs.iter().map(|run| run.tabs.len()).sum();
            push_group(&mut items, &mut spans, folded, group, count)
        });
        if let Some((_, true)) = host_span {
            continue;
        }

        for run in host.runs {
            let project_span = if run.grouped
                && let (Some(host), Some(project)) = (&host.host, &run.project)
            {
                let group = TabGroup::Project(host.clone(), project.clone());
                Some(push_group(
                    &mut items,
                    &mut spans,
                    folded,
                    group,
                    run.tabs.len(),
                ))
            } else {
                None
            };
            if let Some((_, true)) = project_span {
                continue;
            }
            items.extend(run.tabs.into_iter().map(Item::Tab));
            if let Some((index, false)) = project_span {
                spans[index].last = items.len() - 1;
            }
        }
        if let Some((index, false)) = host_span {
            spans[index].last = items.len() - 1;
        }
    }
    (items, spans)
}

fn push_group(
    items: &mut Vec<Item>,
    spans: &mut Vec<Span>,
    folded: &HashSet<TabGroup>,
    group: TabGroup,
    count: usize,
) -> (usize, bool) {
    let hidden = folded.contains(&group);
    let first = items.len();
    items.push(Item::Group {
        group: group.clone(),
        count,
        folded: hidden,
    });
    let index = spans.len();
    spans.push(Span {
        group,
        first,
        last: first,
    });
    (index, hidden)
}

pub(super) fn colour(state: &crate::state::State, group: &TabGroup) -> usize {
    use crate::ui_support::tabs::{MULTI_COLOUR, host_colour, project_colour};
    match group {
        TabGroup::Host(host) => host_colour(state, host),
        TabGroup::Project(host, project) => project_colour(state, host, project),
        TabGroup::Multi => MULTI_COLOUR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{TabRun, fixtures};

    #[test]
    fn underline_stops_at_the_last_item_in_each_visible_group() {
        let host = fixtures::host();
        let tab = |name| Selection::session(&host, &fixtures::address(name));
        let project = TabGroup::Project(host.clone(), "p".into());
        let runs = vec![TabHostRun {
            grouped: true,
            host: Some(host.clone()),
            multi: false,
            runs: vec![
                TabRun {
                    grouped: true,
                    project: Some("p".into()),
                    tabs: vec![tab("a"), tab("b")],
                },
                TabRun {
                    grouped: false,
                    project: None,
                    tabs: vec![tab("c")],
                },
            ],
        }];
        let ranges = |folded| {
            layout(runs.clone(), &folded)
                .1
                .into_iter()
                .map(|span| (span.group, span.first, span.last))
                .collect::<Vec<_>>()
        };
        let host = TabGroup::Host(host);
        assert_eq!(
            ranges(HashSet::new()),
            vec![(host.clone(), 0, 4), (project.clone(), 1, 3)]
        );
        assert_eq!(
            ranges(HashSet::from([project.clone()])),
            vec![(host.clone(), 0, 2), (project, 1, 1)]
        );
        assert_eq!(ranges(HashSet::from([host.clone()])), vec![(host, 0, 0)]);
    }

    #[test]
    fn folded_groups_keep_their_control_and_hide_nested_tabs() {
        let host = fixtures::host();
        let tab = Selection::session(&host, &fixtures::address("a"));
        let run = TabHostRun {
            grouped: true,
            host: Some(host.clone()),
            multi: false,
            runs: vec![TabRun {
                grouped: true,
                project: Some("p".into()),
                tabs: vec![tab.clone()],
            }],
        };
        let host_group = TabGroup::Host(host.clone());
        let project_group = TabGroup::Project(host, "p".into());
        assert_eq!(
            items(vec![run.clone()], &HashSet::from([host_group.clone()])),
            vec![Item::Group {
                group: host_group.clone(),
                count: 1,
                folded: true
            }]
        );
        assert_eq!(
            items(vec![run.clone()], &HashSet::from([project_group.clone()])),
            vec![
                Item::Group {
                    group: host_group.clone(),
                    count: 1,
                    folded: false
                },
                Item::Group {
                    group: project_group.clone(),
                    count: 1,
                    folded: true
                }
            ]
        );
        assert_eq!(
            items(vec![run], &HashSet::new()),
            vec![
                Item::Group {
                    group: host_group,
                    count: 1,
                    folded: false
                },
                Item::Group {
                    group: project_group,
                    count: 1,
                    folded: false
                },
                Item::Tab(tab)
            ]
        );
    }

    #[test]
    fn multi_host_and_ungrouped_tabs_follow_the_same_order() {
        let tab = Selection::session(&fixtures::host(), &fixtures::address("a"));
        let run = TabHostRun {
            grouped: true,
            host: None,
            multi: true,
            runs: vec![TabRun {
                grouped: false,
                project: None,
                tabs: vec![tab.clone()],
            }],
        };
        assert_eq!(
            items(vec![run.clone()], &HashSet::from([TabGroup::Multi])),
            vec![Item::Group {
                group: TabGroup::Multi,
                count: 1,
                folded: true
            }]
        );
        assert_eq!(
            items(
                vec![TabHostRun {
                    grouped: false,
                    multi: false,
                    ..run
                }],
                &HashSet::new()
            ),
            vec![Item::Tab(tab)]
        );
    }
}
