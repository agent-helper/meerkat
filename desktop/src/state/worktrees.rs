//! The Worktrees page in [`State`], over the local Host's protocol client: what it is in the
//! middle of. The records, whether their folders exist and what a removal left are the
//! Host's (the `Worktrees` resource Settings watch, and the removal's job).

use super::State;
use super::settings::{Asked, Job, payload};
use crate::hosts::Ticket;
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, GlobalResource, HostId, ManagementJobState,
    WorktreeAvailability, WorktreeJob, WorktreeOperation, WorktreePage as Records, WorktreeRecord,
    WorktreeRecordState,
};

/// What the Worktrees page is in the middle of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WorktreePage {
    /// Whether the folders were checked since the page was opened; the page checks once on
    /// its first draw (and again on 「刷新」), never by polling.
    pub checked: bool,
    /// The worktree whose deletion waits for its confirmation, and whether it is forced
    /// (asked after git found uncommitted changes).
    pub confirming: Option<(String, bool)>,
    /// The check last asked, while its outcome shows.
    pub check: Option<Ticket>,
    /// The removal last asked: its worktree, and its job.
    pub removal: Option<(String, Job)>,
}

/// How a worktree's removal stands, as the page tells it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Removing<'a> {
    /// Asked, or running on the Host.
    Running,
    /// The request itself did not go through (it changed meanwhile, the Host is gone…).
    Refused(Asked<'a>),
}

impl State {
    /// The worktrees the Host keeps, as last read.
    pub(crate) fn worktrees(&self) -> Option<&Records> {
        payload!(self.settings_read(GlobalResource::Worktrees)?, Worktrees)
    }

    /// The worktrees the page lists, newest first: every one being created, and the others
    /// whose folder is there or not checked yet.
    pub(crate) fn listed_worktrees(&self) -> Vec<WorktreeRecord> {
        let mut records: Vec<WorktreeRecord> = self
            .worktrees()
            .map(|page| page.records.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|record| match record.state {
                WorktreeRecordState::Creating => true,
                WorktreeRecordState::Removed => false,
                _ => !matches!(
                    record.availability,
                    WorktreeAvailability::Missing | WorktreeAvailability::Inaccessible
                ),
            })
            .collect();
        records.sort_by(|a, b| {
            b.created_ms
                .cmp(&a.created_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        records
    }

    /// Asks the Host to check which worktree folders exist.
    pub(super) fn check_worktrees(&mut self) {
        let check = ClientOperation::Worktrees(WorktreeOperation::Check);
        self.worktree_page.check = self.ask_local(check, None);
    }

    /// Removes worktree `id` (with `force`, despite uncommitted changes), against the
    /// records as last read.
    pub(super) fn remove_worktree(&mut self, id: String, force: bool) {
        let Some(cached) = self.settings_read(GlobalResource::Worktrees).cloned() else {
            return;
        };
        let Some(revision) = payload!(cached, Worktrees).map(|page| page.revision) else {
            return;
        };
        let remove = ClientOperation::Worktrees(WorktreeOperation::Remove {
            worktree_id: id.clone(),
            expected_revision: revision,
            force,
        });
        if let Some(ticket) = self.ask_local(remove, Some(cached.identity.epoch.clone())) {
            self.worktree_page.removal = Some((id, Job::new(ticket, Some(&cached))));
        }
    }

    /// How the removal of worktree `id` asked last stands, while it runs or when it did
    /// not go through; its record says why git refused it.
    pub(crate) fn worktree_removing(&self, id: &str) -> Option<Removing<'_>> {
        let (removed, job) = self.worktree_page.removal.as_ref()?;
        if removed != id {
            return None;
        }
        if job.running(&self.hosts) {
            return Some(Removing::Running);
        }
        match job.started(&self.hosts)? {
            Asked::Waiting | Asked::Answered(_) => None,
            refused => Some(Removing::Refused(refused)),
        }
    }

    /// What the removal asked last came to, once it ended.
    pub(crate) fn worktree_removed(&self) -> Option<&WorktreeJob> {
        let (_, job) = self.worktree_page.removal.as_ref()?;
        match job.latest(&self.hosts)? {
            ClientReplyPayload::WorktreeJob(removal)
                if removal.state == ManagementJobState::Succeeded =>
            {
                Some(removal)
            }
            _ => None,
        }
    }

    /// The Worktrees page is no longer shown: the next visit checks again.
    pub(crate) fn left_worktree_page(&mut self) {
        self.worktree_page = WorktreePage::default();
    }

    /// The removal's job, read again when the records change.
    pub(super) fn sync_worktrees(&mut self, host_id: &HostId) {
        let records = self.settings_read(GlobalResource::Worktrees).cloned();
        if let Some((_, job)) = &mut self.worktree_page.removal {
            job.follow(&mut self.hosts, host_id, records.as_ref(), |job_id| {
                ClientOperation::Worktrees(WorktreeOperation::ReadJob { job_id })
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::settings_fixtures::*;
    use super::*;
    use crate::tray::Action;
    use meerkat_presentation::language::Language;
    use meerkat_protocol::view::{WorktreeJobKind, WorktreeOwner};

    pub(crate) fn record(
        id: &str,
        state: WorktreeRecordState,
        availability: WorktreeAvailability,
    ) -> WorktreeRecord {
        WorktreeRecord {
            id: id.into(),
            path: format!("/w/{id}/repo"),
            main: "/home/me/repo".into(),
            sub: String::new(),
            branch: format!("meerkat/{id}"),
            created_ms: 1_700_000_000_000,
            state,
            availability,
            busy: false,
            owner: None::<WorktreeOwner>,
            error: None,
        }
    }

    pub(crate) fn records(records: Vec<WorktreeRecord>, revision: u64) -> ClientReplyPayload {
        ClientReplyPayload::Worktrees(Box::new(Records {
            identity: identity(),
            revision,
            records,
            next_cursor: None,
            error: None,
        }))
    }

    pub(crate) fn removal(
        id: &str,
        state: ManagementJobState,
        branch_kept: Option<bool>,
    ) -> ClientReplyPayload {
        ClientReplyPayload::WorktreeJob(Box::new(WorktreeJob {
            identity: identity(),
            id: "job-1".into(),
            revision: 1,
            kind: WorktreeJobKind::Remove,
            state,
            worktree_id: Some(id.into()),
            branch_kept,
            error: None,
            persistence_error: None,
        }))
    }

    #[test]
    fn the_list_is_what_exists_newest_first() {
        use WorktreeAvailability as A;
        use WorktreeRecordState as S;
        let (mut state, _dir) = connected(Language::English, true);
        let mut older = record("old", S::Ready, A::Available);
        older.created_ms -= 1;
        deliver(
            &mut state,
            global(GlobalResource::Worktrees),
            records(
                vec![
                    older,
                    record("new", S::Ready, A::Checking),
                    record("gone", S::Ready, A::Missing),
                    record("half", S::Creating, A::Missing),
                    record("used", S::Removed, A::Missing),
                ],
                1,
            ),
        );
        let ids: Vec<_> = state
            .listed_worktrees()
            .into_iter()
            .map(|record| record.id)
            .collect();
        assert_eq!(ids, ["half", "new", "old"]);
    }

    #[test]
    fn a_removal_is_asked_at_the_records_revision_and_its_job_read_as_they_change() {
        use WorktreeAvailability as A;
        use WorktreeRecordState as S;
        let (mut state, _dir) = connected(Language::English, true);
        let key = global(GlobalResource::Worktrees);
        deliver(
            &mut state,
            key.clone(),
            records(vec![record("ab12", S::Ready, A::Available)], 4),
        );
        state.take_worker_commands();
        state.apply(Action::RemoveWorktree {
            id: "ab12".into(),
            force: false,
        });
        let remove = one(&mut state);
        assert_eq!(
            remove.operation,
            ClientOperation::Worktrees(WorktreeOperation::Remove {
                worktree_id: "ab12".into(),
                expected_revision: 4,
                force: false,
            })
        );
        assert_eq!(remove.basis, Some(epoch()));
        assert!(matches!(
            state.worktree_removing("ab12"),
            Some(Removing::Running)
        ));
        answer(
            &mut state,
            remove.ticket,
            removal("ab12", ManagementJobState::Running, None),
        );
        // Removed on the Host: the job is read for what it left.
        deliver(&mut state, key.clone(), records(vec![], 5));
        let read = one(&mut state);
        assert_eq!(
            read.operation,
            ClientOperation::Worktrees(WorktreeOperation::ReadJob {
                job_id: "job-1".into()
            })
        );
        answer(
            &mut state,
            read.ticket,
            removal("ab12", ManagementJobState::Succeeded, Some(true)),
        );
        assert!(state.worktree_removing("ab12").is_none());
        assert_eq!(state.worktree_removed().unwrap().branch_kept, Some(true));
        deliver(&mut state, key, records(vec![], 6));
        assert_eq!(sent(&mut state), [], "an ended job is not read again");
        // Leaving the page forgets it.
        state.left_worktree_page();
        assert!(state.worktree_removed().is_none());
    }

    #[test]
    fn a_removal_that_did_not_go_through_says_so_and_is_not_sent_again() {
        use WorktreeAvailability as A;
        use WorktreeRecordState as S;
        let (mut state, _dir) = connected(Language::English, true);
        deliver(
            &mut state,
            global(GlobalResource::Worktrees),
            records(vec![record("ab12", S::Ready, A::Available)], 4),
        );
        state.take_worker_commands();
        state.apply(Action::RemoveWorktree {
            id: "ab12".into(),
            force: true,
        });
        let remove = one(&mut state);
        fail(&mut state, remove.ticket, "revision_conflict");
        assert!(matches!(
            state.worktree_removing("ab12"),
            Some(Removing::Refused(Asked::Failed(failure))) if failure.code == "revision_conflict"
        ));
        state.apply(Action::RemoveWorktree {
            id: "ab12".into(),
            force: true,
        });
        let remove = one(&mut state);
        lose(&mut state, remove.ticket);
        assert!(matches!(
            state.worktree_removing("ab12"),
            Some(Removing::Refused(Asked::Unknown))
        ));
        assert_eq!(sent(&mut state), []);
        // Offline: nothing is asked.
        disconnect(&mut state);
        state.apply(Action::CheckWorktrees);
        state.apply(Action::RemoveWorktree {
            id: "ab12".into(),
            force: false,
        });
        assert_eq!(sent(&mut state), []);
    }
}
