//! Desktop-owned workspace organization. Bindings use the authenticated Host
//! identity and its project ID. The saved path is a label for offline Hosts.
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::HostId;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Binding {
    host: String,
    project: String,
    path: String,
}

impl Binding {
    pub fn new(host: HostId, project: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            host: host.as_str().into(),
            project: project.into(),
            path: path.into(),
        }
    }

    pub fn key(&self) -> (&str, &str) {
        (&self.host, &self.project)
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    id: u64,
    name: String,
    bindings: Vec<Binding>,
}

impl Project {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    id: u64,
    name: String,
    projects: Vec<Project>,
}

impl Workspace {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn projects(&self) -> &[Project] {
        &self.projects
    }

    pub fn project(&self, id: u64) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    host_orders: std::collections::BTreeMap<String, Vec<String>>,
    last_id: u64,
    workspaces: Vec<Workspace>,
}

#[derive(Clone, Debug)]
pub enum Edit {
    HostOrder(HostId, Vec<String>),
    MoveWorkspace {
        source: u64,
        target: u64,
        after: bool,
    },
    MoveProject {
        workspace: u64,
        source: u64,
        target: u64,
        after: bool,
    },
    Create(String),
    Rename(u64, String),
    Remove(u64),
    LinkProjects {
        workspace: u64,
        projects: Vec<(String, Binding)>,
    },
    Attach {
        workspace: u64,
        project: u64,
        bindings: Vec<Binding>,
    },
    Detach {
        workspace: u64,
        project: u64,
        binding: Binding,
    },
    RenameProject {
        workspace: u64,
        project: u64,
        name: String,
    },
    SaveProject {
        workspace: u64,
        project: Option<u64>,
        name: String,
        bindings: Vec<Binding>,
    },
    RemoveProject {
        workspace: u64,
        project: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Name,
    DuplicateWorkspace,
    DuplicateProject,
    DuplicateBinding,
    Missing,
    Invalid,
}

impl Problem {
    pub fn text(self, locale: Locale) -> &'static str {
        match self {
            Self::Name => locale.text(
                "Enter a name of up to 120 characters on one line.",
                "请输入单行名称，最多 120 个字符。",
            ),
            Self::DuplicateWorkspace => {
                locale.text("A workspace already uses this name.", "已有同名工作区。")
            }
            Self::DuplicateProject => locale.text(
                "This workspace already has a project with this name.",
                "这个工作区已有同名项目。",
            ),
            Self::DuplicateBinding => locale.text(
                "A Host directory can belong to only one project in this workspace.",
                "同一个 Host 目录在此工作区中只能关联到一个项目。",
            ),
            Self::Missing => locale.text(
                "The workspace or project was removed.",
                "这个工作区或项目已被移除。",
            ),
            Self::Invalid => locale.text("Workspace data is invalid.", "工作区数据无效。"),
        }
    }
}

impl Catalog {
    pub(super) fn is_default(&self) -> bool {
        self.host_orders.is_empty() && self.last_id == 0 && self.workspaces.is_empty()
    }

    pub fn host_order(&self, host: &HostId) -> &[String] {
        self.host_orders
            .get(host.as_str())
            .map_or(&[], Vec::as_slice)
    }

    pub fn items(&self) -> &[Workspace] {
        &self.workspaces
    }

    pub fn get(&self, id: u64) -> Option<&Workspace> {
        self.workspaces.iter().find(|workspace| workspace.id == id)
    }

    pub fn edited(&self, edit: Edit) -> Result<(Self, Option<u64>), Problem> {
        let mut catalog = self.clone();
        let workspace = match edit {
            Edit::HostOrder(host, order) => {
                catalog.host_orders.insert(host.as_str().into(), order);
                None
            }
            Edit::MoveWorkspace {
                source,
                target,
                after,
            } => {
                let from = catalog
                    .workspaces
                    .iter()
                    .position(|w| w.id == source)
                    .ok_or(Problem::Missing)?;
                let to = catalog
                    .workspaces
                    .iter()
                    .position(|w| w.id == target)
                    .ok_or(Problem::Missing)?;
                if from != to {
                    let workspace = catalog.workspaces.remove(from);
                    catalog
                        .workspaces
                        .insert(to + usize::from(after) - usize::from(from < to), workspace);
                }
                None
            }
            Edit::MoveProject {
                workspace,
                source,
                target,
                after,
            } => {
                let projects = &mut catalog.workspace_mut(workspace)?.projects;
                let from = projects
                    .iter()
                    .position(|p| p.id == source)
                    .ok_or(Problem::Missing)?;
                let to = projects
                    .iter()
                    .position(|p| p.id == target)
                    .ok_or(Problem::Missing)?;
                if from != to {
                    let project = projects.remove(from);
                    projects.insert(to + usize::from(after) - usize::from(from < to), project);
                }
                Some(workspace)
            }
            Edit::Create(name) => {
                let id = catalog.allocate()?;
                catalog.workspaces.push(Workspace {
                    id,
                    name: name.trim().to_owned(),
                    projects: Vec::new(),
                });
                Some(id)
            }
            Edit::Rename(id, name) => {
                catalog.workspace_mut(id)?.name = name.trim().to_owned();
                Some(id)
            }
            Edit::Remove(id) => {
                let position = catalog
                    .workspaces
                    .iter()
                    .position(|workspace| workspace.id == id)
                    .ok_or(Problem::Missing)?;
                catalog.workspaces.remove(position);
                None
            }
            Edit::LinkProjects {
                workspace,
                projects,
            } => {
                for (name, binding) in projects {
                    if let Some(project) = catalog
                        .workspace_mut(workspace)?
                        .projects
                        .iter_mut()
                        .find(|project| project.name.to_lowercase() == name.trim().to_lowercase())
                    {
                        project.bindings.push(binding);
                    } else {
                        let id = catalog.allocate()?;
                        catalog.workspace_mut(workspace)?.projects.push(Project {
                            id,
                            name: name.trim().to_owned(),
                            bindings: vec![binding],
                        });
                    }
                }
                Some(workspace)
            }
            Edit::Attach {
                workspace,
                project,
                bindings,
            } => {
                catalog
                    .workspace_mut(workspace)?
                    .projects
                    .iter_mut()
                    .find(|item| item.id == project)
                    .ok_or(Problem::Missing)?
                    .bindings
                    .extend(bindings);
                Some(workspace)
            }
            Edit::Detach {
                workspace,
                project,
                binding,
            } => {
                let locations = &mut catalog
                    .workspace_mut(workspace)?
                    .projects
                    .iter_mut()
                    .find(|item| item.id == project)
                    .ok_or(Problem::Missing)?
                    .bindings;
                locations.retain(|row| row.key() != binding.key());
                Some(workspace)
            }
            Edit::RenameProject {
                workspace,
                project,
                name,
            } => {
                let entry = catalog
                    .workspace_mut(workspace)?
                    .projects
                    .iter_mut()
                    .find(|entry| entry.id == project)
                    .ok_or(Problem::Missing)?;
                entry.name = name.trim().to_owned();
                Some(workspace)
            }
            Edit::SaveProject {
                workspace,
                project,
                name,
                bindings,
            } => {
                let id = match project {
                    Some(id) => id,
                    None => catalog.allocate()?,
                };
                let projects = &mut catalog.workspace_mut(workspace)?.projects;
                let entry = Project {
                    id,
                    name: name.trim().to_owned(),
                    bindings,
                };
                if let Some(id) = project {
                    *projects
                        .iter_mut()
                        .find(|project| project.id == id)
                        .ok_or(Problem::Missing)? = entry;
                } else {
                    projects.push(entry);
                }
                Some(workspace)
            }
            Edit::RemoveProject { workspace, project } => {
                let projects = &mut catalog.workspace_mut(workspace)?.projects;
                let index = projects
                    .iter()
                    .position(|row| row.id == project)
                    .ok_or(Problem::Missing)?;
                projects.remove(index);
                Some(workspace)
            }
        };
        catalog.validate()?;
        Ok((catalog, workspace))
    }

    fn workspace_mut(&mut self, id: u64) -> Result<&mut Workspace, Problem> {
        self.workspaces
            .iter_mut()
            .find(|workspace| workspace.id == id)
            .ok_or(Problem::Missing)
    }

    fn allocate(&mut self) -> Result<u64, Problem> {
        self.last_id = self.last_id.checked_add(1).ok_or(Problem::Invalid)?;
        Ok(self.last_id)
    }

    pub(super) fn validate(&self) -> Result<(), Problem> {
        let mut ids = HashSet::new();
        let mut workspace_names = HashSet::new();
        let mut valid_id = |id| id > 0 && id <= self.last_id && ids.insert(id);
        for workspace in &self.workspaces {
            if !valid_id(workspace.id) {
                return Err(Problem::Invalid);
            }
            if !workspace_names.insert(name_key(&workspace.name)?) {
                return Err(Problem::DuplicateWorkspace);
            }
            let mut project_names = HashSet::new();
            let mut bindings = HashSet::new();
            for project in &workspace.projects {
                if !valid_id(project.id) {
                    return Err(Problem::Invalid);
                }
                if !project_names.insert(name_key(&project.name)?) {
                    return Err(Problem::DuplicateProject);
                }
                for binding in &project.bindings {
                    if HostId::new(&binding.host).is_err()
                        || binding.project.is_empty()
                        || binding.path.is_empty()
                    {
                        return Err(Problem::Invalid);
                    }
                    if !bindings.insert(binding.key()) {
                        return Err(Problem::DuplicateBinding);
                    }
                }
            }
        }
        Ok(())
    }
}

fn name_key(name: &str) -> Result<String, Problem> {
    if name.is_empty()
        || name != name.trim()
        || name.chars().count() > 120
        || name.contains(['\r', '\n'])
    {
        return Err(Problem::Name);
    }
    Ok(name.to_lowercase())
}

#[cfg(test)]
mod reorder_tests {
    use super::*;

    #[test]
    fn host_and_workspace_orders_round_trip_independently() {
        let host = HostId::new("local").unwrap();
        let (catalog, workspace) = Catalog::default()
            .edited(Edit::Create("Dev".into()))
            .unwrap();
        let workspace = workspace.unwrap();
        let (catalog, _) = catalog
            .edited(Edit::LinkProjects {
                workspace,
                projects: ["a", "b", "c"]
                    .map(|id| (id.into(), Binding::new(host.clone(), id, id)))
                    .into(),
            })
            .unwrap();
        let ids: Vec<_> = catalog
            .get(workspace)
            .unwrap()
            .projects()
            .iter()
            .map(Project::id)
            .collect();
        let (catalog, _) = catalog
            .edited(Edit::MoveProject {
                workspace,
                source: ids[2],
                target: ids[0],
                after: false,
            })
            .unwrap();
        let (catalog, _) = catalog
            .edited(Edit::HostOrder(
                host.clone(),
                vec!["b".into(), "a".into(), "c".into()],
            ))
            .unwrap();
        let restored: Catalog =
            serde_json::from_slice(&serde_json::to_vec(&catalog).unwrap()).unwrap();
        assert_eq!(restored.host_order(&host), ["b", "a", "c"]);
        assert_eq!(
            restored
                .get(workspace)
                .unwrap()
                .projects()
                .iter()
                .map(Project::id)
                .collect::<Vec<_>>(),
            [ids[2], ids[0], ids[1]]
        );
    }

    #[test]
    fn move_workspace_reorders_workspaces_and_round_trips() {
        let (catalog, first) = Catalog::default()
            .edited(Edit::Create("Alpha".into()))
            .unwrap();
        let (catalog, second) = catalog.edited(Edit::Create("Beta".into())).unwrap();
        let (catalog, third) = catalog.edited(Edit::Create("Gamma".into())).unwrap();
        let (first, second, third) = (first.unwrap(), second.unwrap(), third.unwrap());
        let (catalog, _) = catalog
            .edited(Edit::MoveWorkspace {
                source: third,
                target: first,
                after: false,
            })
            .unwrap();
        assert_eq!(
            catalog
                .items()
                .iter()
                .map(Workspace::id)
                .collect::<Vec<_>>(),
            [third, first, second]
        );
        let (catalog, _) = catalog
            .edited(Edit::MoveWorkspace {
                source: third,
                target: second,
                after: true,
            })
            .unwrap();
        let restored: Catalog =
            serde_json::from_slice(&serde_json::to_vec(&catalog).unwrap()).unwrap();
        assert_eq!(
            restored
                .items()
                .iter()
                .map(Workspace::id)
                .collect::<Vec<_>>(),
            [first, second, third]
        );
    }
}
