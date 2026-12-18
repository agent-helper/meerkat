//! The work the Host's thread starts after each batch (see [`crate::host`]): what
//! [`HostCore`] asks for through its `take_*` calls, run off the Host's thread where it is
//! slow (Agents' workers, reads, detection, plugin installs) and watched where it reports
//! later (sessions running elsewhere, Codex's daemon and titles, history, the transcripts
//! followed for clients, hook reports on `link.sock`, phones). Each reports back to the
//! Host's inbox as an [`Input`]. Owns what must stop when the Host does.

use crate::host::Inbox;
use crate::host_core::{HostCore, Input, LinkStart};
use crate::live::LiveWatcher;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

/// How long reading the login shell's environment may take.
const LOGIN_ENV_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether this pass publishes the remote catalog (`Some(true)`), owes the phones that
/// publish instead (`Some(false)`, none online), or has nothing new (`None`).
fn catalog_due(online: bool, published: Option<u64>, revision: u64) -> Option<bool> {
    (published != Some(revision)).then_some(online)
}

pub(crate) struct Effects {
    inbox: Inbox,
    capture_login_env: bool,
    /// Claude Code's `~/.claude.json`, whose project list the history watch follows; `None`
    /// when a test keeps the Agents' files in its own folder.
    claude_json: Option<PathBuf>,
    /// What phones are told of the sessions, shared with the remote thread and the history
    /// watch.
    catalog: crate::remote::catalog::Catalog,
    /// The Host's catalog revision last published.
    catalog_revision: Option<u64>,
    attention_revision: Option<(u64, u64)>,
    workers: Vec<crate::agent_chat::Worker>,
    antigravity_save: Option<std::thread::JoinHandle<Result<(), String>>>,
    /// Watches for sessions running elsewhere, once started; dropping it stops the watch.
    live_watcher: Arc<Mutex<Option<LiveWatcher>>>,
    /// Follows Codex's shared daemon; dropping it stops the watch.
    daemon_watcher: Option<LiveWatcher>,
    title_watcher: Option<LiveWatcher>,
    history_watcher: Option<crate::remote::updates::history::HistoryWatch>,
    /// The transcript files watched (see [`HostCore::watched_transcripts`]), each with its
    /// watcher; `None` where a file could not be watched (not retried while it stays one).
    transcript_watches: BTreeMap<PathBuf, Option<LiveWatcher>>,
    /// Receives hook reports on `link.sock` until the Host stops; dropping it removes the
    /// socket.
    link: Option<crate::link::LinkServer>,
    /// The thread serving phones; dropping it says bye to them and stops listening.
    remote: Option<crate::remote::RemoteHandle>,
}

impl Effects {
    pub(crate) fn new(inbox: Inbox, capture_login_env: bool, claude_json: Option<PathBuf>) -> Self {
        let catalog = crate::remote::catalog::Catalog::default();
        // No subscription promise until the background history watch is armed.
        catalog.updates_failed();
        {
            let inbox = inbox.clone();
            // A phone online watches the session list.
            catalog.on_online(move |online| {
                inbox.input(Input::RemoteOnline(online));
            });
        }
        Self {
            inbox,
            capture_login_env,
            claude_json,
            catalog,
            catalog_revision: None,
            attention_revision: None,
            workers: Vec::new(),
            antigravity_save: None,
            live_watcher: Arc::default(),
            daemon_watcher: None,
            title_watcher: None,
            history_watcher: None,
            transcript_watches: BTreeMap::new(),
            link: None,
            remote: None,
        }
    }

    /// Starts what `core` asks for now. Returns how long until a throttled history listing
    /// is due, if one waits.
    pub(crate) fn run(&mut self, core: &mut HostCore) -> Option<Duration> {
        if !core.antigravity_writing
            && let Some(index) = core.antigravity_dirty.pop_first()
        {
            let chat = &core.agent_chat.sessions[index];
            if let Some(id) = chat.native_id.clone() {
                let root = core.config_dir.clone();
                let session = chat.session.clone();
                let transcript = chat.transcript.clone();
                core.antigravity_writing = true;
                let inbox = self.inbox.clone();
                self.antigravity_save = Some(std::thread::spawn(move || {
                    let result =
                        crate::agent_history::antigravity::save(&root, &id, &session, &transcript)
                            .map_err(|e| format!("Cannot save Antigravity conversation: {e}"));
                    if let Err(error) = &result {
                        log::warn!("{error}");
                    }
                    let status = result.as_ref().map(|_| ()).map_err(Clone::clone);
                    inbox.input(Input::AntigravitySaved(index, result));
                    status
                }));
            }
        }
        self.workers.retain(|worker| !worker.finished());
        if core.take_login_env_capture() {
            if self.capture_login_env {
                let inbox = self.inbox.clone();
                std::thread::spawn(move || {
                    let shell = crate::runtime::login_env::login_shell();
                    let result = crate::runtime::login_env::capture(&shell, LOGIN_ENV_TIMEOUT)
                        .map(crate::runtime::login_env::install);
                    inbox.input(Input::LoginEnvCaptured(result));
                });
            } else {
                // The process environment is the intended one here, not a fallback.
                core.input(Input::LoginEnvCaptured(Ok(())));
            }
        }
        if let Some((generation, paths)) = core.take_project_check() {
            let inbox = self.inbox.clone();
            std::thread::spawn(move || {
                let gone = paths
                    .into_iter()
                    .filter(|path| !std::path::Path::new(path).is_dir())
                    .collect();
                inbox.input(Input::ProjectsChecked(generation, gone));
            });
        }
        if let Some(job) = core
            .workspace_request
            .as_mut()
            .and_then(|request| request.job.take())
        {
            let inbox = self.inbox.clone();
            let spawned = std::thread::Builder::new()
                .name("workspace-git".into())
                .spawn(move || inbox.input(Input::WorkspaceGit(Box::new(job.run()))));
            if let Err(error) = spawned {
                core.finish_workspace_request(Err(error.to_string()));
            }
        }
        if let Some(job) = core.take_project_import() {
            let inbox = self.inbox.clone();
            let claude_json = self.claude_json.clone();
            std::thread::spawn(move || inbox.input(job.run(claude_json.as_deref())));
        }
        // git creates or removes a worktree, or its folders are checked, off this thread.
        for job in core.take_worktree_jobs() {
            let inbox = self.inbox.clone();
            std::thread::spawn(move || inbox.input(job.run()));
        }
        for job in core.take_agent_chat_jobs() {
            let inbox = self.inbox.clone();
            self.workers.push(job.spawn(move |update| {
                inbox.input(match update {
                    crate::agent_chat::Update::Event(event) => Input::AgentEvent(event),
                    update => Input::AgentUpdate(update),
                });
            }));
        }
        if let Some((claude, codex)) = core.take_live_watch() {
            self.watch_history(claude.clone(), codex.clone(), core.agy_cli_root());
            self.watch_titles(codex.clone());
            self.daemon_watcher = self.watch_daemon(codex.clone());
            self.watch_live(claude, codex, core.agy_cli_root());
        }
        if let Some(start) = core.take_link_start() {
            self.link = self.serve_link(start);
        }
        if let Some(mut options) = core.take_remote_start() {
            options.catalog = self.catalog.clone();
            options.dispatcher = Some(self.inbox.handle());
            // A phone's request reaches the Host's inbox directly; the remote thread waits
            // for the answer (at most `control::Handler`'s timeout).
            let control = self.inbox.clone();
            options.control = Some(crate::remote::control::Handler::new(move |job| {
                control.input(Input::RemoteControl(job));
            }));
            let inbox = self.inbox.clone();
            match crate::remote::spawn(options, move |event| {
                inbox.input(Input::Remote(event));
            }) {
                Ok(remote) => self.remote = Some(remote),
                Err(error) => {
                    let message = format!("Couldn't start the remote control thread: {error}");
                    log::error!("{message}");
                    self.inbox
                        .input(Input::Remote(crate::remote::peer_worker_failed(message)));
                }
            }
        }
        self.forward_remote_commands(core);
        // One sleeping thread per Codex approval: it is due then, without polling.
        for arm in core.take_attention_timers() {
            let inbox = self.inbox.clone();
            std::thread::spawn(move || {
                std::thread::sleep(crate::attention::CODEX_APPROVAL_DELAY);
                inbox.input(Input::AttentionDue(arm.key, arm.seq));
            });
        }
        // The CLI of an Agent installs or removes its plugin; slow, so off the Host's thread.
        for job in core.take_integration_jobs() {
            let inbox = self.inbox.clone();
            std::thread::spawn(move || {
                let result = job.run(&crate::integrations::Process);
                let health = crate::integrations::HookHealth::read(&job.user_dir, job.agent);
                inbox.input(Input::HookHealth(job.agent, health));
                inbox.input(result);
            });
        }
        // The transcripts clients follow: a watch per file, started and stopped as the set
        // changes.
        let watched = core.watched_transcripts();
        self.transcript_watches
            .retain(|path, _| watched.contains(path));
        for path in watched {
            if !self.transcript_watches.contains_key(&path) {
                let boundary = core.watch_boundary(&path);
                let watcher = self.watch_transcript(path.clone(), boundary);
                self.transcript_watches.insert(path, watcher);
            }
        }
        let wake = core.schedule_history();
        for job in core.take_agent_history_jobs() {
            let inbox = self.inbox.clone();
            let custom = core.settings.runtime_paths.clone();
            let cached = core.settings.runtime_cache.clone();
            let host = core.config_dir.clone();
            let cli = core.agy_cli_root();
            let root = core.provider_root_override.clone();
            std::thread::spawn(move || {
                use crate::{
                    agent_history::{Job, Loaded, antigravity_cli},
                    runtime::Provider,
                };
                let loaded = match job {
                    Job::List(Provider::Antigravity, generation) => Loaded::List(
                        Provider::Antigravity,
                        generation,
                        antigravity_cli::list(&host, cli.as_deref()),
                    ),
                    job => job.run_in(&custom, &cached, root.as_deref()),
                };
                inbox.input(Input::AgentHistoryLoaded(loaded));
            });
        }
        // An Agent's models, read without a session: Claude's CLI starts for it.
        for provider in core.take_model_reads() {
            let inbox = self.inbox.clone();
            let custom = core.settings.runtime_paths.clone();
            let cached = core.settings.runtime_cache.clone();
            let root = core.provider_root_override.clone();
            std::thread::spawn(move || {
                let read =
                    crate::adapters::read_models(provider, &custom, &cached, root.as_deref());
                inbox.input(Input::ModelsRead(provider, read));
            });
        }
        // An Agent's account usage: a Claude process Meerkat runs answers it; else a
        // process of its own reads it, as models are read.
        for provider in core.take_account_usage_reads() {
            if provider == crate::runtime::Provider::Claude
                && core.agent_chat.read_claude_usage(None)
            {
                continue;
            }
            core.account_usage.probing(provider);
            let inbox = self.inbox.clone();
            let custom = core.settings.runtime_paths.clone();
            let cached = core.settings.runtime_cache.clone();
            let root = core.provider_root_override.clone();
            std::thread::spawn(move || {
                let read = crate::adapters::read_account_usage(
                    provider,
                    &custom,
                    &cached,
                    root.as_deref(),
                );
                inbox.input(Input::AccountUsageRead(provider, read));
            });
        }
        // A file a link in a message points to, as read for a protocol client, which parses it
        // itself.
        for read in core.take_file_reads() {
            let inbox = self.inbox.clone();
            std::thread::spawn(move || {
                let (target, base, home) = (&read.target, &read.base, read.home.as_deref());
                use crate::host_core::FileReadKind;
                inbox.input(match read.kind {
                    FileReadKind::Preview => {
                        let raw = crate::preview::read_raw(target, base, home);
                        Input::FilePreviewRead(read.id, Box::new(raw))
                    }
                    FileReadKind::Image => {
                        let image = crate::preview::read_image(target, base, home);
                        Input::FilePreviewImageRead(read.id, Box::new(image))
                    }
                });
            });
        }
        if let Some((generation, paths, cache)) = core.take_runtime_detection() {
            let inbox = self.inbox.clone();
            std::thread::spawn(move || detect_runtimes(&inbox, generation, paths, cache));
        }
        wake
    }

    /// Flush prior Core effects before direct peer messages in the same Host batch.
    pub(crate) fn forward_remote_commands(&self, core: &mut HostCore) {
        let commands = core.take_remote_commands();
        if let Some(remote) = &self.remote {
            for command in commands {
                remote.send(command);
            }
        }
    }

    /// Publishes the remote catalog when it changed and a phone is online to read it.
    pub(crate) fn peer_invitation(
        &self,
        role: Option<meerkat_protocol::view::DeviceRole>,
        reply: crate::remote::InvitationReply,
    ) {
        match &self.remote {
            Some(remote) => remote.request_invitation(role, reply),
            None => {
                let _ = reply.send(Err("remote owner unavailable".into()));
            }
        }
    }
    pub(crate) fn enable_peer(
        &self,
        config: meerkat_connectivity::ConnectivityConfig,
        reply: tokio::sync::oneshot::Sender<Result<crate::remote::PeerListenerInfo, String>>,
    ) {
        match &self.remote {
            Some(remote) => remote.request_peer(config, reply),
            None => {
                let _ = reply.send(Err("remote owner unavailable".into()));
            }
        }
    }

    pub(crate) fn publish_catalog(&mut self, core: &HostCore) {
        let attention = (core.attention_revision(), core.remote_catalog_revision);
        if self.attention_revision != Some(attention) {
            self.catalog
                .publish_attention_with_sources(core.mobile_attention(), core.attention_sources());
            self.attention_revision = Some(attention);
        }
        match catalog_due(
            self.catalog.is_online(),
            self.catalog_revision,
            core.remote_catalog_revision,
        ) {
            Some(true) => {
                core.publish_remote_catalog(&self.catalog);
                self.catalog_revision = Some(core.remote_catalog_revision);
            }
            // Rebuilding it is wasted without a phone; the first one to come reads it new.
            Some(false) => self.catalog.defer(),
            None => {}
        }
    }

    /// Wait for the ordered writer before committing queued and in-progress turns at shutdown.
    pub(crate) fn flush_antigravity(&mut self, core: &mut HostCore) -> Result<(), String> {
        let mut status = self.antigravity_save.take().map_or(Ok(()), |save| {
            save.join()
                .unwrap_or_else(|_| Err("Antigravity history writer stopped".into()))
        });
        for index in 0..core.agent_chat.sessions.len() {
            let chat = &core.agent_chat.sessions[index];
            if chat.busy {
                core.queue_antigravity_save(index);
            }
        }
        for index in std::mem::take(&mut core.antigravity_dirty) {
            let chat = &core.agent_chat.sessions[index];
            if let Some(id) = &chat.native_id {
                let saved = crate::agent_history::antigravity::save(
                    &core.config_dir,
                    id,
                    &chat.session,
                    &chat.transcript,
                )
                .map(|_| ())
                .map_err(|e| format!("Cannot save Antigravity conversation: {e}"));
                status = status.and(saved);
            }
        }
        status
    }

    /// Stops and joins the workers, closes the watches, and disconnects remote clients.
    pub(crate) fn shut_down(mut self) -> usize {
        self.workers.retain(|worker| !worker.finished());
        let workers = self.workers.len();
        for worker in &mut self.workers {
            worker.stop();
        }
        // Each is waited for as it is dropped: its Agent's process ends per the adapter.
        self.workers.clear();
        drop(
            self.live_watcher
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take(),
        );
        self.daemon_watcher = None;
        self.title_watcher = None;
        self.history_watcher = None;
        self.transcript_watches.clear();
        self.link = None;
        self.remote = None;
        workers
    }

    /// Watches the Agents' history for the phones' updates, from a background thread.
    fn watch_history(&mut self, claude: PathBuf, codex: PathBuf, agy: Option<PathBuf>) {
        let inbox = self.inbox.clone();
        let roots = crate::remote::updates::history::HistoryRoots {
            agy,
            claude,
            codex,
            claude_json: self.claude_json.clone(),
        };
        self.history_watcher = crate::remote::updates::history::HistoryWatch::start(
            roots,
            self.catalog.clone(),
            move |change, at| {
                inbox.input(Input::HistoryChanged(change, at));
            },
        )
        .inspect_err(|error| {
            log::warn!("Cannot watch history updates: {error}");
            self.catalog.updates_failed();
        })
        .ok();
    }

    /// Watches Codex's thread titles (`session_index.jsonl` in `codex`, its home) and
    /// reads them once now.
    fn watch_titles(&mut self, codex: PathBuf) {
        let inbox = self.inbox.clone();
        let root = codex.clone();
        let reading = Arc::new(Mutex::new(()));
        let report = move || {
            let _reading = reading.lock().unwrap_or_else(|e| e.into_inner());
            let titles = crate::agent_history::codex_titles(&root);
            inbox.input(Input::CodexTitlesChanged(titles));
        };
        self.title_watcher =
            crate::live::watch_file(codex.join("session_index.jsonl"), codex, report.clone())
                .map_err(|error| log::warn!("Cannot watch Codex titles: {error}"))
                .ok();
        // Armed before reading, so a name written during startup cannot be missed.
        let _ = std::thread::Builder::new()
            .name("meerkat-title-start".into())
            .spawn(report)
            .inspect_err(|error| log::warn!("Cannot read initial Codex titles: {error}"));
    }

    /// Starts watching for sessions running in other processes, off the Host's thread, and
    /// reports the current ones: the watcher reports changes only.
    fn watch_live(&self, claude: PathBuf, codex: PathBuf, agy: Option<PathBuf>) {
        use crate::live;
        let inbox = self.inbox.clone();
        let slot = self.live_watcher.clone();
        // Whether the watcher has reported; its report is newer than the first scan.
        let reported = Arc::new(Mutex::new(false));
        let report = move |snapshot| {
            // The watcher may report once more after the Host stopped.
            inbox.input(Input::LiveChanged(snapshot));
        };
        let spawned = std::thread::Builder::new()
            .name("meerkat-live-start".into())
            .spawn(move || {
                let on_change = {
                    let (report, reported) = (report.clone(), reported.clone());
                    move |snapshot| {
                        let mut reported = reported.lock().unwrap_or_else(|e| e.into_inner());
                        *reported = true;
                        report(snapshot);
                    }
                };
                match live::watch_with_agy(claude.clone(), codex.clone(), agy.clone(), on_change) {
                    Ok(watcher) => {
                        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(watcher);
                    }
                    // Without the watch, a one-off scan would never be corrected: a session
                    // that finished would stay running. The list goes without live info.
                    Err(error) => {
                        log::warn!("Cannot watch sessions running elsewhere: {error}");
                        return;
                    }
                }
                let snapshot = live::scan_with_agy(&claude, &codex, agy.as_deref());
                let reported = reported.lock().unwrap_or_else(|e| e.into_inner());
                if !*reported {
                    report(snapshot);
                }
            });
        if let Err(error) = spawned {
            log::warn!("Cannot watch sessions running elsewhere: {error}");
        }
    }

    /// Follows Codex's shared daemon at `codex` (`CODEX_HOME`) from a background thread,
    /// which reports its first connection and every change after; it never starts one.
    /// Off Unix and Windows there is no daemon to reach.
    fn watch_daemon(&self, codex: PathBuf) -> Option<LiveWatcher> {
        if cfg!(not(any(unix, windows))) {
            return None;
        }
        let inbox = self.inbox.clone();
        crate::daemon::watch_daemon(codex, move |snapshot| {
            // The watcher may report once more after the Host stopped.
            inbox.input(Input::DaemonChanged(snapshot));
        })
        .inspect_err(|error| log::warn!("Cannot follow the Codex daemon: {error}"))
        .ok()
    }

    /// Watches `path`, the transcript of a session followed for clients, so the Host hears
    /// when the process running that session writes it. No directory above `boundary` is
    /// watched.
    fn watch_transcript(&self, path: PathBuf, boundary: PathBuf) -> Option<LiveWatcher> {
        let inbox = self.inbox.clone();
        let changed = path.clone();
        let report = move || {
            // A watcher just replaced may report once more; the Host ignores that.
            inbox.input(Input::TranscriptChanged(changed.clone()));
        };
        if path.extension().is_some_and(|ext| ext == "db") {
            crate::live::watch_database(path, report)
        } else {
            crate::live::watch_file(path, boundary, report)
        }
        .inspect_err(|error| log::warn!("Cannot watch a session's transcript: {error}"))
        .ok()
    }

    /// Listens on `link.sock` for hook reports. The link's dispatch thread, after the
    /// client has its reply, takes the reports one at a time in the order they arrived,
    /// classifies its source when the event may list a notification (asking `ps`
    /// for Codex, so never on the Host's thread) and hands the event over; a
    /// non-interactive session or one without an id is dropped.
    fn serve_link(&self, start: LinkStart) -> Option<crate::link::LinkServer> {
        use crate::{attention::HookEvent, link, locate};
        let inbox = self.inbox.clone();
        let health = start.socket.with_file_name("hook-health");
        link::serve(&start.socket, move |request| {
            let Some(id) = request.hook["session_id"]
                .as_str()
                .filter(|id| !id.is_empty())
            else {
                return;
            };
            let key = (request.provider, id.to_owned());
            let Some(location) = locate::hook_location(&request, &locate::RealSystem) else {
                return;
            };
            // Only keep a timestamp. No transcript, tool input or session identifier.
            if std::fs::create_dir_all(&health).is_ok() {
                let marker = health.join(crate::integrations::health_name(request.provider));
                if let Ok(file) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(marker)
                {
                    let _ = file.set_modified(std::time::SystemTime::now());
                }
            }
            let hook = request.hook;
            inbox.input(Input::Hook(HookEvent {
                key,
                hook,
                location,
            }));
        })
        .inspect_err(|error| {
            let socket = start.socket.display();
            log::warn!("Cannot receive session reports on {socket}: {error}");
        })
        .ok()
    }
}

/// Finds the Agents' runtimes (the user's paths first, then the cached ones) and the
/// Host's basic CLI tools (`git`, `gh`, `ssh`), reporting each, then that detection finished.
fn detect_runtimes(
    inbox: &Inbox,
    generation: u64,
    paths: crate::runtime::RuntimePaths,
    cache: crate::runtime::RuntimePaths,
) {
    use crate::runtime::{
        Provider, RuntimeResolver,
        host_tools::{HostTool, HostToolError, log_startup_report, probe_system},
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    match runtime {
        Ok(runtime) => runtime.block_on(async {
            let resolver = RuntimeResolver::default();
            let agents = async {
                for provider in [Provider::Codex, Provider::Claude, Provider::Antigravity] {
                    let result = resolver
                        .resolve_cached(provider, paths.get(provider), cache.get(provider))
                        .await;
                    inbox.input(Input::RuntimeDetected(provider, generation, result));
                }
            };
            let tools = async {
                let results = probe_system().await;
                log_startup_report(&results);
                for (tool, result) in results {
                    inbox.input(Input::HostToolDetected(tool, generation, result));
                }
            };
            tokio::join!(agents, tools);
        }),
        Err(error) => {
            let message = format!("Cannot start runtime detection: {error}");
            for provider in [Provider::Codex, Provider::Claude, Provider::Antigravity] {
                inbox.input(Input::RuntimeDetected(
                    provider,
                    generation,
                    Err(message.clone()),
                ));
            }
            for tool in HostTool::ALL {
                inbox.input(Input::HostToolDetected(
                    tool,
                    generation,
                    Err(HostToolError::probe_failed(message.clone())),
                ));
            }
        }
    }
    inbox.input(Input::RuntimeDetectionFinished);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_is_published_only_with_a_phone_online() {
        assert_eq!(catalog_due(false, Some(1), 2), Some(false), "owed instead");
        assert_eq!(catalog_due(true, Some(1), 2), Some(true));
        assert_eq!(catalog_due(true, None, 0), Some(true), "never published");
        assert_eq!(catalog_due(true, Some(2), 2), None);
        assert_eq!(catalog_due(false, Some(2), 2), None, "nothing owed");
    }
}
