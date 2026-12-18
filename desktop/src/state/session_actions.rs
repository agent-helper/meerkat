//! What the user does to the sessions of the conversation window, as protocol requests:
//! each write names the revision of what it was composed from, and is bound to the Host
//! run that data came from (`Hosts::submit`).

use super::State;
use super::sessions::{Origin, Selection};
use crate::drafts::{Notice, Prompt};
use meerkat_protocol::view::{
    ClientOperation, HostId, HostSettingsPatch, NoticeLocation, ObservationOperation, Provider,
    QuestionAnswer, SessionAddress, SessionLocation, SessionOperation, SessionOriginKind,
};

impl State {
    /// What was shown before the selection changed is let go: a Fork's draft not sent yet
    /// is dropped, as a Fork left before its first message always was.
    pub(super) fn left(&mut self, before: Option<Selection>) {
        let Some(Selection::Draft(id)) = before else {
            return;
        };
        // One kept as a tab or a pane, or still the preview tab, stays.
        if self.tab_of(&Selection::Draft(id)).is_some() {
            return;
        }
        let unsent_fork = self.chat.drafts.get(&id).is_some_and(|draft| {
            draft.sent.is_none() && matches!(draft.origin, Origin::Fork { .. })
        });
        if unsent_fork {
            self.chat.drafts.remove(&id);
            self.chat.composers.remove(&Selection::Draft(id));
        }
    }

    /// The session the window shows messages of: the one selected, or a Fork draft's
    /// original.
    pub(super) fn shown_source(&self) -> Option<(HostId, SessionAddress)> {
        let shown = self.shown()?;
        let address = shown
            .address
            .or(shown.draft.and_then(|draft| draft.origin.source()))?;
        Some((shown.host_id.clone(), address.clone()))
    }

    /// Changes the draft of a new session shown with `change`; false when none is shown.
    pub(super) fn set_draft(&mut self, change: impl FnOnce(&mut super::NewSession)) -> bool {
        let Some(Selection::Draft(id)) = &self.chat.selection else {
            return false;
        };
        if let Some(draft) = self.chat.drafts.get_mut(id)
            && draft.sent.is_none()
            && matches!(draft.origin, Origin::New { .. })
        {
            change(draft);
        }
        true
    }

    /// Where the new session's draft runs: a listed project, none (a folder of its own the
    /// Host makes), the folder of the session it was started from, or a folder chosen from
    /// disk, which is added as a project first.
    pub(super) fn set_draft_folder(&mut self, cwd: String) {
        let Some(Selection::Draft(id)) = self.chat.selection.clone() else {
            return;
        };
        let Some(draft) = self.chat.drafts.get(&id) else {
            return;
        };
        let host = draft.host_id.clone();
        let listed = self
            .listed_projects(&host)
            .iter()
            .find(|project| meerkat_presentation::paths::same_dir(&project.path, &cwd))
            .map(|project| project.id.clone());
        let source = match &draft.origin {
            Origin::New { source, .. } => source.clone(),
            _ => return,
        };
        let own = source.as_ref().and_then(|source| {
            let summary = self.summary(&draft.host_id, source)?;
            meerkat_presentation::paths::same_dir(&summary.cwd, &cwd).then_some(source.clone())
        });
        let location = match (cwd.is_empty(), listed, own) {
            (true, _, _) => SessionLocation::Default,
            (false, Some(project), _) => SessionLocation::Project(project),
            (false, None, Some(_)) => SessionLocation::Directory(cwd.clone()),
            (false, None, None) => {
                // A project's ID is the path the Host keeps it under.
                self.add_project(host.clone(), cwd.clone(), None);
                SessionLocation::Project(cwd.clone())
            }
        };
        let source = matches!(location, SessionLocation::Directory(_))
            .then_some(source)
            .flatten();
        if let Some(draft) = self.chat.drafts.get_mut(&id) {
            draft.origin = Origin::New { location, source };
            draft.worktree = false;
        }
    }

    /// The Agent of the new session's draft, which new sessions use from now on.
    pub(super) fn set_draft_agent(&mut self, provider: Provider) {
        let Some(Selection::Draft(id)) = &self.chat.selection else {
            return;
        };
        let Some(draft) = self.chat.drafts.get_mut(id) else {
            return;
        };
        if draft.sent.is_some() || !matches!(draft.origin, Origin::New { .. }) {
            return;
        }
        if draft.provider != provider {
            draft.provider = provider;
            draft.permission = None;
            draft.model = None;
            draft.effort = None;
        }
        let host = draft.host_id.clone();
        self.follow_selection();
        let patch = HostSettingsPatch {
            default_provider: Some(provider),
            ..Default::default()
        };
        let _ = self.hosts.update_settings(&host, patch);
    }

    /// Shows `selection`. A thread on Codex's shared daemon is joined there, and shown as
    /// the Host's session once it is.
    pub(super) fn open_selection(&mut self, selection: Selection) {
        self.open(selection, true);
    }

    /// Shows `selection` as [`open_selection`](Self::open_selection) does, leaving the
    /// sidebar's Host as it is: a tab chosen.
    pub(super) fn open_in_place(&mut self, selection: Selection) {
        self.open(selection, false);
    }

    fn open(&mut self, selection: Selection, follow_host: bool) {
        // Opened from over Settings (a notification card, a worktree's session), it shows
        // in their place.
        if self.settings_open {
            self.close_settings();
        }
        // Going to a session leaves Mission Control.
        self.mission = None;
        if follow_host {
            self.select(selection.clone());
        } else {
            self.select_in_place(selection.clone());
        }
        let Selection::Session { host_id, address } = &selection else {
            return;
        };
        let joins = self.summary(host_id, address).is_some_and(|summary| {
            summary.capabilities.join
                && summary.presentation.as_ref().map(|p| p.kind) == Some(SessionOriginKind::Shared)
        });
        if joins {
            let join = ClientOperation::Sessions(SessionOperation::Join(address.clone()));
            if let Ok(ticket) = self.hosts.submit(host_id, join) {
                self.chat.opening = Some((host_id.clone(), ticket, selection));
            }
        }
    }

    /// Sends `operation` for the session selected.
    pub(super) fn session_write(
        &mut self,
        operation: impl FnOnce(&SessionAddress, &HostId) -> ClientOperation,
    ) {
        let Some(Selection::Session { host_id, address }) = self.chat.selection.clone() else {
            return;
        };
        let operation = operation(&address, &host_id);
        let _ = self.hosts.submit(&host_id, operation);
    }

    /// Changes the queue of the session selected, from the revision it was read at.
    pub(super) fn queue_write(
        &mut self,
        operation: impl FnOnce(SessionAddress, u64) -> ClientOperation,
    ) {
        let Some(shown) = self.shown() else {
            return;
        };
        let (Some(address), Some(queue)) = (shown.address, shown.queue) else {
            return;
        };
        let (host, address, revision) = (shown.host_id.clone(), address.clone(), queue.revision);
        let _ = self.hosts.submit(&host, operation(address, revision));
    }

    /// Changes how the session selected runs, from the revision its settings were read at.
    pub(super) fn configuration_write(
        &mut self,
        operation: impl FnOnce(SessionAddress, u64) -> ClientOperation,
    ) {
        let Some(shown) = self.shown() else {
            return;
        };
        let (Some(address), Some(configuration)) = (shown.address, shown.configuration) else {
            return;
        };
        let (host, address, revision) = (
            shown.host_id.clone(),
            address.clone(),
            configuration.revision,
        );
        let _ = self.hosts.submit(&host, operation(address, revision));
    }

    /// Takes queued message `queue_id` into the draft to edit: sending the draft then
    /// changes it where it waits.
    pub(super) fn edit_queued(&mut self, queue_id: String) {
        let Some(text) = self.shown().and_then(|shown| {
            let item = shown.queue?.items.iter().find(|item| item.id == queue_id)?;
            Some(item.text.clone())
        }) else {
            return;
        };
        if let Some(composer) = self.shown_composer_mut() {
            composer.put_back(Prompt {
                text,
                images: Vec::new(),
                references: Vec::new(),
            });
            composer.editing = Some(queue_id);
            composer.notice = None;
        }
    }

    /// Answers pending request `pending_id` of the session selected with `choice_id`: a
    /// choice that requires its request reviewed names the version read whole.
    pub(super) fn respond(
        &mut self,
        pending_id: String,
        choice_id: String,
        feedback: Option<String>,
    ) {
        let Some(shown) = self.shown() else {
            return;
        };
        let (Some(address), Some(detail)) = (shown.address, shown.detail) else {
            return;
        };
        let Some(pending) = detail.pending.iter().find(|p| p.id == pending_id) else {
            return;
        };
        let Some(choice) = pending.choices.iter().find(|c| c.id == choice_id) else {
            return;
        };
        let review_token = match self.pending_text(&pending_id) {
            Some(text) if text.complete => text.review_token.clone(),
            _ => pending.review_token.clone(),
        };
        if choice.requires_review && review_token.is_none() {
            return;
        }
        let operation = ClientOperation::RespondChoice {
            session: address.clone(),
            pending_id,
            choice_id,
            review_token,
            feedback: feedback.filter(|feedback| !feedback.trim().is_empty()),
        };
        let host = shown.host_id.clone();
        let _ = self.hosts.submit(&host, operation);
    }

    /// Answers the questions of the session shown's pending request `pending_id`, one
    /// answer each: what they say stays picked and typed until the Host drops the request,
    /// and while one is on its way no other goes.
    pub(super) fn answer_question(&mut self, pending_id: String, answers: Vec<QuestionAnswer>) {
        let Some((key, request)) = self.question_asked(&pending_id) else {
            return;
        };
        let questions = request.questions.clone();
        if self
            .chat
            .answers
            .get(&key)
            .is_some_and(|draft| draft.sending.is_some())
        {
            return;
        }
        let operation = ClientOperation::RespondAnswers {
            session: key.1.clone(),
            pending_id,
            answers: answers.clone(),
        };
        let sent = self.hosts.submit(&key.0, operation);
        let draft = self.chat.answers.entry(key).or_default();
        draft.hold(&questions, &answers);
        match sent {
            Ok(ticket) => {
                draft.sending = Some(ticket);
                draft.problem = None;
            }
            Err(_) => draft.problem = Some(Notice::Offline),
        }
    }

    /// Open and acknowledge a notification from a Meerkat session.
    pub(super) fn jump_to(&mut self, host: HostId, id: String) {
        let Some(notice) = self.notice(&host, &id).cloned() else {
            return;
        };
        if notice.location != NoticeLocation::Meerkat {
            return;
        }
        self.show_conversations();
        let selection = Selection::session(&host, &notice.session);
        self.reveal_tab(&selection);
        self.open_selection(selection);
        if notice.handled {
            return;
        }
        let Some(revision) = self.attention(&host).map(|page| page.revision) else {
            return;
        };
        let operation = ClientOperation::Observe(ObservationOperation::AcknowledgeAttention {
            source_filter: self.config.external_sessions.source_filter(),
            expected_revision: revision,
            ids: vec![id],
        });
        let _ = self.hosts.submit(&host, operation);
    }
}
