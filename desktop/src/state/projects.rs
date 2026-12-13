//! The project dialogs in [`State`] (import, removal) and adding a project, over the
//! protocol client of the Host they were asked for: the last project action names its Host,
//! and the dialogs and the addition then work on that Host's list. The list and its
//! revision are the Host's `Projects` resource, watched while a dialog is open or an
//! addition waits for it; an import is a job of the Host, read again as the list changes.
//! Closing a dialog forgets only the desktop's side.

use super::State;
use super::settings::{Asked, Job, payload};
use crate::hosts::Ticket;
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, GlobalResource, HostId, ProjectImportJob,
    ProjectOperation, ProjectPage, Provider,
};

/// What the project dialogs asked of their Host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProjectWork {
    /// The Host the last project action was for; `None`: none was asked yet.
    host: Option<HostId>,
    /// The import asked from the dialog open now.
    import: Option<Job>,
    /// The removal asked from the confirmation open now.
    removal: Option<Ticket>,
    /// A folder to add once the project list is read.
    adding: Option<(String, Option<String>)>,
    /// The last addition asked, whose failure shows.
    pub add: Option<Ticket>,
}

/// How the import of the dialog stands.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Importing<'a> {
    /// Nothing asked yet, or asked and refused (why, if so).
    Idle(Option<Asked<'a>>),
    Running,
    Done(&'a ProjectImportJob),
}

impl State {
    /// The Host the project dialogs and an addition work on: the one the last project
    /// action named, else the one Settings manage.
    pub(crate) fn project_host(&self) -> Option<HostId> {
        self.settings_client
            .projects
            .host
            .clone()
            .or_else(|| self.settings_host_id())
    }

    /// The project actions from now on are for `host`: what was asked of another Host's
    /// list is no longer followed here (the Host keeps its own).
    pub(super) fn projects_on(&mut self, host: HostId) {
        let work = &mut self.settings_client.projects;
        if work.host.as_ref() != Some(&host) {
            *work = ProjectWork {
                host: Some(host),
                ..Default::default()
            };
        }
    }

    fn projects_read(&self) -> Option<&meerkat_client::CachedResource> {
        let host = self.project_host()?;
        self.hosts
            .slot(&host)?
            .read_model
            .get(&meerkat_protocol::view::ResourceKey::Global(
                GlobalResource::Projects,
            ))
    }

    fn projects_online(&self) -> bool {
        self.project_host()
            .and_then(|host| self.hosts.slot(&host))
            .is_some_and(|slot| slot.connection_state == meerkat_client::ConnectionState::Connected)
    }

    pub(crate) fn projects(&self) -> Option<&ProjectPage> {
        payload!(self.projects_read()?, Projects)
    }

    /// Whether the project list is to be watched: a dialog is open or an addition waits.
    pub(super) fn wants_projects(&self) -> bool {
        let work = &self.settings_client.projects;
        self.project_import_dialog.is_some()
            || self.project_removal.is_some()
            || work.adding.is_some()
            || work
                .add
                .is_some_and(|ticket| self.asked(ticket).is_some_and(|asked| asked.waiting()))
    }

    /// Asks `operation` of the project list, from its revision as last read.
    fn ask_projects(&mut self, operation: impl FnOnce(u64) -> ProjectOperation) -> Option<Ticket> {
        let host = self.project_host()?;
        let cached = self.projects_read().cloned()?;
        let revision = payload!(cached, Projects)?.revision;
        let operation = ClientOperation::Projects(operation(revision));
        self.hosts
            .submit_from(&host, operation, &cached.identity.epoch)
            .inspect_err(|refusal| log::debug!("Projects not changed: {refusal:?}"))
            .ok()
    }

    /// Imports the projects `sources` know.
    pub(super) fn import_projects(&mut self, sources: Vec<Provider>) {
        if sources.is_empty() || matches!(self.importing(), Importing::Running) {
            return;
        }
        let list = self.projects_read().cloned();
        let import = |expected_revision| ProjectOperation::Import {
            sources,
            expected_revision,
        };
        if let Some(ticket) = self.ask_projects(import) {
            self.settings_client.projects.import = Some(Job::new(ticket, list.as_ref()));
        }
    }

    /// How the import of the dialog stands.
    pub(crate) fn importing(&self) -> Importing<'_> {
        let Some(job) = &self.settings_client.projects.import else {
            return Importing::Idle(None);
        };
        if job.running(&self.hosts) {
            return Importing::Running;
        }
        match job.latest(&self.hosts) {
            Some(ClientReplyPayload::ProjectImport(import)) => Importing::Done(import),
            _ => Importing::Idle(job.started(&self.hosts)),
        }
    }

    /// Whether an import can be asked: the list was read, and none runs.
    pub(crate) fn can_import(&self) -> bool {
        self.projects_online()
            && self.projects().is_some()
            && !matches!(self.importing(), Importing::Running)
    }

    /// The dialog's import is forgotten (the Host keeps its own).
    pub(super) fn forget_import(&mut self) {
        self.settings_client.projects.import = None;
    }

    /// Removes the project `id` (the folder its list keeps) from the list.
    pub(super) fn remove_project(&mut self, id: String) {
        let remove = |expected_revision| ProjectOperation::Remove {
            project_id: id,
            expected_revision,
        };
        self.settings_client.projects.removal = self.ask_projects(remove);
    }

    /// How the removal asked from the confirmation stands.
    pub(crate) fn project_removing(&self) -> Option<Asked<'_>> {
        self.asked(self.settings_client.projects.removal?)
    }

    /// Whether the confirmation can remove: the list was read, and no removal is under way
    /// or of unknown outcome (that one is not sent again).
    pub(crate) fn can_remove_project(&self) -> bool {
        self.projects_online()
            && self.projects().is_some()
            && !self
                .project_removing()
                .is_some_and(|asked| matches!(asked, Asked::Waiting | Asked::Unknown))
    }

    pub(super) fn forget_removal(&mut self) {
        self.settings_client.projects.removal = None;
    }

    /// Adds the folder `path` (a path on `host`) to `host`'s project list, once the list is
    /// read.
    pub(super) fn add_project(&mut self, host: HostId, path: String, name: Option<String>) {
        self.projects_on(host);
        self.settings_client.projects.adding = Some((path, name));
        self.add_when_read();
    }

    fn add_when_read(&mut self) {
        if self.projects().is_none() {
            return;
        }
        let Some((path, name)) = self.settings_client.projects.adding.take() else {
            return;
        };
        let add = |expected_revision| ProjectOperation::Add {
            path,
            name,
            expected_revision,
        };
        self.settings_client.projects.add = self.ask_projects(add);
    }

    /// Why the last addition did not go through, if it did not.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn project_add_problem(&self) -> Option<Asked<'_>> {
        let asked = self.asked(self.settings_client.projects.add?)?;
        match asked {
            Asked::Waiting => None,
            Asked::Answered(ClientReplyPayload::Projects(page)) => {
                page.error.as_ref().map(Asked::Failed)
            }
            Asked::Answered(_) => None,
            _ => Some(asked),
        }
    }

    /// What follows from what arrived: the import read again as the list changes, the
    /// confirmation closed once its removal went through, an addition sent once the list
    /// is read.
    pub(super) fn sync_projects(&mut self) {
        let Some(host_id) = self.project_host() else {
            return;
        };
        let list = self.projects_read().cloned();
        if let Some(job) = &mut self.settings_client.projects.import {
            job.follow(&mut self.hosts, &host_id, list.as_ref(), |job_id| {
                ClientOperation::Projects(ProjectOperation::ReadImport { job_id })
            });
        }
        if matches!(self.project_removing(), Some(Asked::Answered(_))) {
            self.project_removal = None;
            self.settings_client.projects.removal = None;
        }
        self.add_when_read();
    }
}

#[cfg(test)]
mod tests {
    use super::super::settings_fixtures::*;
    use super::*;
    use crate::tray::Action;
    use meerkat_presentation::language::Language;
    use meerkat_protocol::view::{
        ManagementJobState, ProjectImportCounts, ProjectImportOutcome, ResourceKey,
    };

    fn projects_key() -> ResourceKey {
        global(GlobalResource::Projects)
    }

    #[test]
    fn the_project_list_is_watched_while_a_dialog_is_open() {
        let (mut state, _dir) = connected(Language::English, false);
        state.apply(Action::OpenProjectImport(host_id()));
        assert_eq!(
            watches(&state.take_worker_commands()),
            [(true, vec![projects_key()])]
        );
        state.apply(Action::CloseProjectImport);
        state.apply(Action::AskRemoveProject(
            host_id(),
            "/w/a".into(),
            "a".into(),
        ));
        assert_eq!(
            watches(&state.take_worker_commands()),
            [(false, vec![projects_key()]), (true, vec![projects_key()])]
        );
        state.apply(Action::CloseRemoveProject);
        assert_eq!(
            watches(&state.take_worker_commands()),
            [(false, vec![projects_key()])]
        );
    }

    #[test]
    fn an_import_waits_for_the_list_runs_as_a_job_and_shows_its_outcomes() {
        let (mut state, _dir) = connected(Language::English, false);
        state.apply(Action::OpenProjectImport(host_id()));
        assert!(!state.can_import(), "the list is not read yet");
        state.apply(Action::ImportProjects(vec![
            Provider::Claude,
            Provider::Codex,
        ]));
        assert_eq!(sent(&mut state), []);
        deliver(&mut state, projects_key(), projects(&["/w/a"], 9));
        assert!(state.can_import());
        state.apply(Action::ImportProjects(vec![
            Provider::Claude,
            Provider::Codex,
        ]));
        let import = one(&mut state);
        assert_eq!(
            import.operation,
            ClientOperation::Projects(ProjectOperation::Import {
                sources: vec![Provider::Claude, Provider::Codex],
                expected_revision: 9,
            })
        );
        assert_eq!(import.basis, Some(epoch()));
        assert!(matches!(state.importing(), Importing::Running));
        answer(
            &mut state,
            import.ticket,
            import_job(ManagementJobState::Running, vec![]),
        );
        // The list is told changed when the import ends (even with nothing added).
        deliver(&mut state, projects_key(), projects(&["/w/a"], 9));
        let read = one(&mut state);
        assert_eq!(
            read.operation,
            ClientOperation::Projects(ProjectOperation::ReadImport {
                job_id: "import-1".into()
            })
        );
        let outcomes = vec![ProjectImportOutcome {
            provider: Provider::Claude,
            result: Ok(ProjectImportCounts {
                added: 0,
                already_listed: 2,
                unavailable: 0,
            }),
        }];
        answer(
            &mut state,
            read.ticket,
            import_job(ManagementJobState::Succeeded, outcomes),
        );
        let Importing::Done(done) = state.importing() else {
            panic!("not done");
        };
        assert_eq!(done.state, ManagementJobState::Succeeded);
        // Closing forgets the desktop's side only: nothing goes to the Host.
        state.apply(Action::CloseProjectImport);
        assert!(matches!(state.importing(), Importing::Idle(None)));
        assert_eq!(sent(&mut state), []);
    }

    #[test]
    fn an_import_that_was_refused_or_lost_says_so_and_is_not_sent_again() {
        let (mut state, _dir) = connected(Language::English, false);
        state.apply(Action::OpenProjectImport(host_id()));
        deliver(&mut state, projects_key(), projects(&[], 9));
        state.apply(Action::ImportProjects(vec![Provider::Codex]));
        let import = one(&mut state);
        fail(&mut state, import.ticket, "revision_conflict");
        assert!(matches!(
            state.importing(),
            Importing::Idle(Some(Asked::Failed(failure))) if failure.code == "revision_conflict"
        ));
        state.apply(Action::ImportProjects(vec![Provider::Codex]));
        let import = one(&mut state);
        lose(&mut state, import.ticket);
        assert!(matches!(
            state.importing(),
            Importing::Idle(Some(Asked::Unknown))
        ));
        assert_eq!(sent(&mut state), []);
        disconnect(&mut state);
        assert!(!state.can_import());
        state.apply(Action::ImportProjects(vec![Provider::Codex]));
        assert_eq!(sent(&mut state), []);
    }

    #[test]
    fn a_removal_closes_its_confirmation_once_the_host_took_it() {
        let (mut state, _dir) = connected(Language::English, false);
        state.apply(Action::AskRemoveProject(
            host_id(),
            "/w/a".into(),
            "a".into(),
        ));
        deliver(&mut state, projects_key(), projects(&["/w/a"], 4));
        state.apply(Action::RemoveProject("/w/a".into()));
        let remove = one(&mut state);
        assert_eq!(
            remove.operation,
            ClientOperation::Projects(ProjectOperation::Remove {
                project_id: "/w/a".into(),
                expected_revision: 4,
            })
        );
        assert!(!state.can_remove_project(), "one at a time");
        fail(&mut state, remove.ticket, "revision_conflict");
        assert!(state.project_removal.is_some(), "kept, to try again");
        assert!(state.can_remove_project());
        state.apply(Action::RemoveProject("/w/a".into()));
        let remove = one(&mut state);
        answer(&mut state, remove.ticket, projects(&[], 5));
        assert!(state.project_removal.is_none());
        // Lost: not offered again.
        state.apply(Action::AskRemoveProject(
            host_id(),
            "/w/b".into(),
            "b".into(),
        ));
        deliver(&mut state, projects_key(), projects(&["/w/b"], 5));
        state.apply(Action::RemoveProject("/w/b".into()));
        let remove = one(&mut state);
        lose(&mut state, remove.ticket);
        assert!(!state.can_remove_project());
        assert!(matches!(state.project_removing(), Some(Asked::Unknown)));
    }

    #[test]
    fn a_folder_is_added_once_the_list_is_read() {
        let (mut state, _dir) = connected(Language::English, false);
        state.apply(Action::AddProject {
            host: host_id(),
            path: "/w/new".into(),
            name: Some("Release tools".into()),
        });
        assert_eq!(
            watches(&state.take_worker_commands()),
            [(true, vec![projects_key()])]
        );
        deliver(&mut state, projects_key(), projects(&[], 2));
        let add = one(&mut state);
        assert_eq!(
            add.operation,
            ClientOperation::Projects(ProjectOperation::Add {
                path: "/w/new".into(),
                name: Some("Release tools".into()),
                expected_revision: 2,
            })
        );
        fail(&mut state, add.ticket, "project_home");
        assert!(matches!(
            state.project_add_problem(),
            Some(Asked::Failed(failure)) if failure.code == "project_home"
        ));
        // Answered: the list is let go.
        assert_eq!(
            watches(&state.take_worker_commands()),
            [(false, vec![projects_key()])]
        );
    }

    pub(crate) fn projects(paths: &[&str], revision: u64) -> ClientReplyPayload {
        ClientReplyPayload::Projects(Box::new(ProjectPage {
            identity: identity(),
            revision,
            projects: paths.iter().map(|path| project(path)).collect(),
            next_cursor: None,
            error: None,
        }))
    }

    pub(crate) fn import_job(
        state: ManagementJobState,
        outcomes: Vec<ProjectImportOutcome>,
    ) -> ClientReplyPayload {
        ClientReplyPayload::ProjectImport(Box::new(ProjectImportJob {
            identity: identity(),
            id: "import-1".into(),
            revision: 9,
            state,
            sources: vec![Provider::Claude, Provider::Codex],
            outcomes,
            error: None,
            persistence_error: None,
        }))
    }
}
