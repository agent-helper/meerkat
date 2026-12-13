//! Versioned, client-only workspace. Stable Host/session identities survive disconnection;
//! transient requests, attachments and running Agent operations are never replayed.
use super::sessions::{NewSession, Origin};
use super::{Axis, PaneNode, Selection, State};
use meerkat_protocol::view::{
    HostId, PermissionSelection, Provider, SessionAddress, SessionLocation,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Version 1 snapshots originally encoded the provider as a boolean named `codex`.
mod workspace_provider {
    use super::Provider;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(remote = "Provider", rename_all = "lowercase")]
    enum Named {
        Claude,
        Codex,
        Antigravity,
    }

    pub(super) fn serialize<S: Serializer>(
        provider: &Provider,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        Named::serialize(provider, serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Provider, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Legacy(bool),
            Named(#[serde(with = "Named")] Provider),
        }

        match Stored::deserialize(deserializer)? {
            Stored::Legacy(true) => Ok(Provider::Codex),
            Stored::Legacy(false) => Ok(Provider::Claude),
            Stored::Named(provider) => Ok(provider),
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Workspace {
    version: u8,
    tabs: Vec<SavedTab>,
    selected: usize,
}
#[derive(Serialize, Deserialize)]
struct SavedTab {
    panes: Vec<SavedPane>,
    layout: Node,
    focus: usize,
    key: usize,
}
#[derive(Serialize, Deserialize)]
struct SavedPane {
    host: String,
    #[serde(with = "workspace_provider", alias = "codex")]
    provider: Provider,
    session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native: Option<String>,
    draft: Option<SavedDraft>,
    text: String,
}
#[derive(Serialize, Deserialize)]
struct Address {
    #[serde(with = "workspace_provider", alias = "codex")]
    provider: Provider,
    id: String,
}
impl Address {
    fn capture(a: &SessionAddress) -> Self {
        Self {
            provider: a.provider,
            id: a.session_id.clone(),
        }
    }
    fn restore(&self) -> Result<SessionAddress, meerkat_protocol::view::ProtocolError> {
        SessionAddress::new(self.provider, self.id.clone())
    }
}
#[derive(Serialize, Deserialize)]
enum SavedOrigin {
    New {
        project: Option<String>,
        directory: Option<String>,
        source: Option<Address>,
    },
    Fork {
        source: Address,
        through: Option<String>,
    },
    Deferred {
        source: Address,
        intent_id: String,
        revision: u64,
    },
}
impl SavedOrigin {
    fn capture(origin: &Origin) -> Self {
        match origin {
            Origin::New { location, source } => Self::New {
                project: match location {
                    SessionLocation::Project(p) => Some(p.clone()),
                    _ => None,
                },
                directory: match location {
                    SessionLocation::Directory(p) => Some(p.clone()),
                    _ => None,
                },
                source: source.as_ref().map(Address::capture),
            },
            Origin::Fork { source, through } => Self::Fork {
                source: Address::capture(source),
                through: through.clone(),
            },
            Origin::Deferred {
                source,
                intent_id,
                revision,
            } => Self::Deferred {
                source: Address::capture(source),
                intent_id: intent_id.clone(),
                revision: *revision,
            },
        }
    }
    fn restore(&self) -> Option<Origin> {
        Some(match self {
            Self::New {
                project,
                directory,
                source,
            } => Origin::New {
                location: project
                    .clone()
                    .map(SessionLocation::Project)
                    .or_else(|| directory.clone().map(SessionLocation::Directory))
                    .unwrap_or(SessionLocation::Default),
                source: source.as_ref().map(Address::restore).transpose().ok()?,
            },
            Self::Fork { source, through } => Origin::Fork {
                source: source.restore().ok()?,
                through: through.clone(),
            },
            Self::Deferred {
                source,
                intent_id,
                revision,
            } => Origin::Deferred {
                source: source.restore().ok()?,
                intent_id: intent_id.clone(),
                revision: *revision,
            },
        })
    }
}
#[derive(Serialize, Deserialize)]
struct SavedDraft {
    origin: SavedOrigin,
    permission: Option<i32>,
    model: Option<String>,
    effort: Option<String>,
    worktree: bool,
}
impl SavedDraft {
    fn capture(d: &NewSession) -> Self {
        Self {
            origin: SavedOrigin::capture(&d.origin),
            permission: d.permission.map(Into::into),
            model: d.model.clone(),
            effort: d.effort.clone(),
            worktree: d.worktree,
        }
    }
    fn valid(&self) -> bool {
        self.origin.restore().is_some()
            && self
                .permission
                .is_none_or(|p| PermissionSelection::try_from(p).is_ok())
    }
}
#[derive(Serialize, Deserialize)]
enum Node {
    Pane(usize),
    Split {
        vertical: bool,
        ratio: f32,
        a: Box<Node>,
        b: Box<Node>,
    },
}
impl Node {
    fn capture(node: &PaneNode, panes: &[Selection]) -> Self {
        match node {
            PaneNode::Pane(p) => Self::Pane(panes.iter().position(|s| s == p).unwrap()),
            PaneNode::Split { axis, ratio, a, b } => Self::Split {
                vertical: *axis == Axis::Column,
                ratio: *ratio,
                a: Box::new(Self::capture(a, panes)),
                b: Box::new(Self::capture(b, panes)),
            },
        }
    }
    fn valid(&self, count: usize, depth: usize, seen: &mut HashSet<usize>) -> bool {
        if depth > 32 {
            return false;
        }
        match self {
            Self::Pane(i) => *i < count && seen.insert(*i),
            Self::Split { ratio, a, b, .. } => {
                ratio.is_finite()
                    && (super::panes::MIN_RATIO..=super::panes::MAX_RATIO).contains(ratio)
                    && a.valid(count, depth + 1, seen)
                    && b.valid(count, depth + 1, seen)
            }
        }
    }
    fn restore(&self, panes: &[Selection]) -> PaneNode {
        match self {
            Self::Pane(i) => PaneNode::leaf(panes[*i].clone()),
            Self::Split {
                vertical,
                ratio,
                a,
                b,
            } => PaneNode::Split {
                axis: if *vertical { Axis::Column } else { Axis::Row },
                ratio: *ratio,
                a: Box::new(a.restore(panes)),
                b: Box::new(b.restore(panes)),
            },
        }
    }
}
impl SavedPane {
    fn valid(&self) -> bool {
        HostId::new(self.host.clone()).is_ok()
            && match (&self.session, &self.draft) {
                (Some(_), None) => true,
                (None, Some(d)) => d.valid(),
                _ => false,
            }
            && self
                .session
                .as_ref()
                .is_none_or(|s| SessionAddress::new(self.provider, s.clone()).is_ok())
    }
}
impl State {
    /// Called when the main window is drawn; wait for a usable Host without waking UI.
    pub(crate) fn prepare_startup_session(&mut self) {
        if !self.startup_session_pending || self.settings_open || !self.chat_open {
            return;
        }
        if self.chat.selection.is_some() || !self.tab_order().is_empty() {
            self.startup_session_pending = false;
        } else if self.current_host().is_some_and(|host| {
            self.snapshot(host).is_some()
                && self
                    .hosts
                    .slot(host)
                    .is_some_and(|slot| slot.read_model.settings().is_some())
        }) {
            self.new_session(None);
            self.startup_session_pending = false;
            self.chat_focus_requested = true;
            self.save_workspace();
        }
    }

    pub(super) fn save_workspace(&mut self) {
        // Do not overwrite a config that failed to load just because a Host sent an event.
        if !self.position_autosave || self.configuration_recovery_pending {
            return;
        }
        let saved = if self.config.restore_sessions && !self.tab_order().is_empty() {
            let order = self.tab_order();
            let mut wanted: HashMap<HostId, HashSet<SessionAddress>> = HashMap::new();
            for pane in order.iter().flat_map(|tab| self.panes_of(tab)) {
                if let Selection::Session { host_id, address } = pane
                    && super::tabs::live_epoch(&address.session_id).is_some()
                {
                    wanted.entry(host_id).or_default().insert(address);
                }
            }
            self.chat.native_tabs.retain(|pane, _| matches!(pane,
                Selection::Session { host_id, address } if wanted.get(host_id).is_some_and(|set| set.contains(address))));
            for (host, addresses) in wanted {
                if addresses.iter().all(|a| {
                    self.chat
                        .native_tabs
                        .contains_key(&Selection::session(&host, a))
                }) {
                    continue;
                }
                let known: Vec<_> = self
                    .snapshot(&host)
                    .into_iter()
                    .flat_map(|s| &s.sessions)
                    .filter(|s| addresses.contains(&s.address))
                    .filter_map(|s| {
                        Some((Selection::session(&host, &s.address), s.native_id.clone()?))
                    })
                    .collect();
                self.chat.native_tabs.extend(known);
            }
            let active = self.active_tab();
            let tabs = order
                .iter()
                .map(|tab| {
                    let panes = self.panes_of(tab);
                    let saved = panes
                        .iter()
                        .map(|p| {
                            let (host, provider, session, draft) = match p {
                                Selection::Session { host_id, address } => (
                                    host_id,
                                    address.provider,
                                    Some(address.session_id.clone()),
                                    None,
                                ),
                                Selection::Draft(id) => {
                                    let d = &self.chat.drafts[id];
                                    (&d.host_id, d.provider, None, Some(SavedDraft::capture(d)))
                                }
                            };
                            SavedPane {
                                host: host.as_str().into(),
                                provider,
                                native: self.chat.native_tabs.get(p).cloned(),
                                session,
                                draft,
                                text: self
                                    .chat
                                    .composers
                                    .get(p)
                                    .map(|c| c.draft.clone())
                                    .unwrap_or_default(),
                            }
                        })
                        .collect();
                    let layout = self
                        .tabs
                        .layouts
                        .get(tab)
                        .cloned()
                        .unwrap_or_else(|| PaneNode::leaf(tab.clone()));
                    let focused = if active.as_ref() == Some(tab) {
                        self.chat.selection.as_ref()
                    } else {
                        self.tabs.focus.get(tab)
                    };
                    SavedTab {
                        panes: saved,
                        layout: Node::capture(&layout, &panes),
                        key: panes.iter().position(|p| p == tab).unwrap_or(0),
                        focus: focused
                            .and_then(|p| panes.iter().position(|s| s == p))
                            .unwrap_or(0),
                    }
                })
                .collect();
            Some(
                serde_json::to_value(Workspace {
                    version: 1,
                    tabs,
                    selected: active
                        .and_then(|t| order.iter().position(|p| *p == t))
                        .unwrap_or(0),
                })
                .expect("finite workspace data"),
            )
        } else {
            None
        };
        if self.config.workspace != saved {
            self.config.workspace = saved;
            self.changed();
        }
    }

    pub(super) fn restore_workspace(&mut self) {
        if !self.config.restore_sessions {
            return;
        }
        let Some(value) = self.config.workspace.clone() else {
            return;
        };
        let parsed = serde_json::from_value::<Workspace>(value);
        let Ok(saved) = parsed else {
            self.position_autosave = false;
            self.error = Some(
                self.locale()
                    .text("Cannot restore thread layout", "无法恢复会话布局")
                    .into(),
            );
            return;
        };
        let mut sessions = HashSet::new();
        let valid = saved.version == 1
            && (saved.tabs.is_empty() || saved.selected < saved.tabs.len())
            && saved.tabs.iter().all(|t| {
                let mut seen = HashSet::new();
                !t.panes.is_empty()
                    && t.focus < t.panes.len()
                    && t.key < t.panes.len()
                    && t.layout.valid(t.panes.len(), 0, &mut seen)
                    && seen.len() == t.panes.len()
                    && t.panes.iter().all(|p| {
                        p.valid()
                            && p.session.as_ref().is_none_or(|s| {
                                sessions.insert((p.host.clone(), p.provider, s.clone()))
                            })
                    })
            });
        if !valid {
            self.position_autosave = false;
            self.error = Some(
                self.locale()
                    .text("Cannot restore thread layout", "无法恢复会话布局")
                    .into(),
            );
            return;
        }
        for (i, tab) in saved.tabs.into_iter().enumerate() {
            let panes: Vec<_> = tab
                .panes
                .into_iter()
                .map(|p| {
                    let host = HostId::new(p.host.clone()).unwrap();
                    let provider = p.provider;
                    let selection = if let Some(id) = p.session {
                        Selection::session(&host, &SessionAddress::new(provider, id).unwrap())
                    } else {
                        let d = p.draft.unwrap();
                        let id = self.add_draft(host, provider, d.origin.restore().unwrap());
                        let draft = self.chat.drafts.get_mut(&id).unwrap();
                        draft.permission = d
                            .permission
                            .map(|p| PermissionSelection::try_from(p).unwrap());
                        draft.model = d.model;
                        draft.effort = d.effort;
                        draft.worktree = d.worktree;
                        Selection::Draft(id)
                    };
                    if let Some(native) = p.native {
                        self.chat.native_tabs.insert(selection.clone(), native);
                    }
                    // An empty saved input also replaces an existing live draft.
                    if let Some(composer) = self.chat.composers.get_mut(&selection) {
                        composer.draft = p.text;
                    } else if !p.text.is_empty() {
                        self.chat
                            .composers
                            .entry(selection.clone())
                            .or_default()
                            .draft = p.text;
                    }
                    selection
                })
                .collect();
            let key = panes[tab.key].clone();
            let focused = panes[tab.focus].clone();
            // Reopened conversations are kept tabs: their order must not depend on a
            // catalog that has not arrived, or be replaced by the next history click.
            self.tabs.pinned.push(key.clone());
            if panes.len() > 1 {
                self.tabs
                    .layouts
                    .insert(key.clone(), tab.layout.restore(&panes));
                self.tabs.focus.insert(key, focused.clone());
            }
            if i == saved.selected {
                self.chat.selection = Some(focused);
            }
        }
        if self.chat.selection.is_some() {
            self.startup_session_pending = false;
            self.chat_open = true;
        }
    }
}

#[cfg(test)]
mod provider_tests {
    use super::*;

    #[test]
    fn workspace_preserves_antigravity_and_reads_legacy_provider_flags() {
        for (flag, expected) in [(false, Provider::Claude), (true, Provider::Codex)] {
            let saved: Address =
                serde_json::from_value(serde_json::json!({"codex": flag, "id": "same-id"}))
                    .unwrap();
            assert_eq!(saved.restore().unwrap().provider, expected);
        }
        let address = SessionAddress::new(Provider::Antigravity, "same-id").unwrap();
        let json = serde_json::to_value(Address::capture(&address)).unwrap();
        assert_eq!(json["provider"], "antigravity");
        assert_eq!(
            serde_json::from_value::<Address>(json)
                .unwrap()
                .restore()
                .unwrap(),
            address
        );
    }
}
