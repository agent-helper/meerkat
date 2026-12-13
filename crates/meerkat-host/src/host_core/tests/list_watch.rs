use super::fixtures;
use super::*;
use crate::{
    agent_history::{Job, Listing, Loaded, Origin, RELIST_INTERVAL, Session},
    runtime::Provider,
};

fn closed_state(dir: &std::path::Path) -> HostCore {
    fixtures::core(dir)
}

/// When these tests start the startup listings: far enough ahead that the real
/// time `apply` schedules with never reaches its throttle, however slow the run.
fn startup() -> std::time::Instant {
    std::time::Instant::now() + std::time::Duration::from_secs(3_600)
}

/// Answers the listings queued so far, started at `at`, with `sessions` for each
/// Agent's own.
fn answer_listings(core: &mut HostCore, at: std::time::Instant, sessions: &[Session]) {
    core.schedule_history_at(at);
    for job in core.agent_history.take_jobs() {
        if let Job::List(provider, generation) = job {
            let sessions = sessions
                .iter()
                .filter(|session| session.provider == provider)
                .cloned()
                .collect();
            core.input(Input::AgentHistoryLoaded(Loaded::List(
                provider,
                generation,
                Ok(Listing {
                    sessions,
                    ..Default::default()
                }),
            )));
        }
    }
}

/// Both Agents' history changed on disk.
fn changed() -> Input {
    Input::HistoryChanged(
        crate::remote::updates::history::HistoryChange {
            agy: false,
            claude: true,
            codex: true,
            republish: false,
        },
        std::time::Instant::now(),
    )
}

fn list_jobs(core: &mut HostCore) -> Vec<Job> {
    core.agent_history
        .take_jobs()
        .into_iter()
        .filter(|job| matches!(job, Job::List(..)))
        .collect()
}

fn session(dir: &std::path::Path, id: &str) -> Session {
    Session {
        provider: Provider::Claude,
        id: id.into(),
        title: id.into(),
        cwd: String::new(),
        source: None,
        source_raw: None,
        origin: Origin::File(dir.join(format!("{id}.jsonl"))),
        updated: std::time::SystemTime::now(),
    }
}

#[test]
fn history_changes_wait_until_someone_watches() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = closed_state(dir.path());
    let started = startup();
    answer_listings(&mut core, started, &[]);
    core.input(changed());
    assert!(list_jobs(&mut core).is_empty());
    assert_eq!(core.schedule_history(), None, "nobody watching: no wake");
    fixtures::desktop(&mut core);
    core.schedule_history();
    assert!(
        list_jobs(&mut core).is_empty(),
        "within RELIST_INTERVAL of the startup listing"
    );
    let second = std::time::Duration::from_secs(1);
    assert_eq!(
        core.schedule_history_at(started + second),
        Some(RELIST_INTERVAL - second)
    );
}

#[test]
fn agy_status_changes_do_not_wait_for_the_history_throttle() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = closed_state(dir.path());
    let started = startup();
    core.agent_history.load_antigravity();
    answer_listings(&mut core, started, &[]);
    fixtures::desktop(&mut core);
    for tick in 1..=2 {
        let at = started + std::time::Duration::from_millis(250 * tick);
        core.agent_history
            .invalidate_before(Provider::Antigravity, at);
        core.schedule_history_at(at);
        let jobs = list_jobs(&mut core);
        let [Job::List(Provider::Antigravity, generation)] = jobs.as_slice() else {
            panic!("expected an agy listing after each change");
        };
        core.input(Input::AgentHistoryLoaded(Loaded::List(
            Provider::Antigravity,
            *generation,
            Ok(Listing {
                agy_running: Some(if tick == 1 {
                    ["session".to_owned()].into()
                } else {
                    Default::default()
                }),
                ..Default::default()
            }),
        )));
        assert_eq!(core.live.agy_running.contains("session"), tick == 1);
    }
}

#[test]
fn a_phone_online_counts_as_watching() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = closed_state(dir.path());
    answer_listings(&mut core, startup(), &[]);
    core.input(Input::RemoteOnline(true));
    core.input(changed());
    assert!(core.schedule_history().is_some());
    core.input(Input::RemoteOnline(false));
    assert_eq!(core.schedule_history(), None);
}

#[test]
fn a_phone_coming_online_lists_what_changed_while_away() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = closed_state(dir.path());
    let started = startup();
    answer_listings(&mut core, started, &[]);
    core.input(changed());
    assert!(
        list_jobs(&mut core).is_empty(),
        "nobody watching: only dirty"
    );
    core.input(Input::RemoteOnline(true));
    assert_eq!(core.schedule_history_at(started + RELIST_INTERVAL), None);
    assert_eq!(list_jobs(&mut core).len(), 2, "both Agents changed");
}

#[test]
#[ignore = "timing; run with --release -- --ignored --nocapture"]
fn catalog_publish_cost() {
    use crate::agent_history::{Message, Role};
    let dir = tempfile::tempdir().unwrap();
    let mut core = closed_state(dir.path());
    let text = "x".repeat(1_000);
    for index in 0..3 {
        core.agent_chat
            .new_session(Provider::Claude, dir.path().to_string_lossy().into());
        core.agent_chat.sessions[index].transcript.messages = (0..2_000)
            .map(|_| Message::new(Role::User, text.clone()).into())
            .collect();
    }
    let catalog = crate::remote::catalog::Catalog::default();
    let started = std::time::Instant::now();
    for _ in 0..100 {
        core.publish_remote_catalog(&catalog);
    }
    println!(
        "publish: {:.2} ms",
        started.elapsed().as_secs_f64() * 1_000. / 100.
    );
}

#[test]
fn going_offline_mid_listing_still_accepts_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = closed_state(dir.path());
    answer_listings(&mut core, startup(), &[]);
    core.input(Input::RemoteOnline(true));
    core.agent_history.refresh();
    core.input(Input::RemoteOnline(false));
    answer_listings(&mut core, startup(), &[session(dir.path(), "kept")]);
    assert!(
        core.agent_history
            .sessions
            .iter()
            .any(|session| session.id == "kept")
    );
}

#[test]
fn a_client_with_its_list_open_counts_as_watching() {
    use super::fixtures::{connect, set_presence};
    let dir = tempfile::tempdir().unwrap();
    let mut core = closed_state(dir.path());
    answer_listings(&mut core, startup(), &[]);
    let client = connect(&mut core);
    set_presence(&mut core, client, true, false);
    core.input(changed());
    assert!(core.schedule_history().is_some());
    set_presence(&mut core, client, false, false);
    assert_eq!(core.schedule_history(), None);
    // Gone, it watches nothing either.
    set_presence(&mut core, client, true, false);
    core.disconnect(client);
    assert_eq!(core.schedule_history(), None);
}

/// Nobody but a phone online or a client with its list open watches the session list.
#[test]
fn the_list_is_watched_only_for_a_phone_or_a_client_with_its_list_open() {
    use super::fixtures::{connect, set_presence};
    let dir = tempfile::tempdir().unwrap();
    let mut core = closed_state(dir.path());
    assert!(!core.list_watched(), "no client, no phone");
    let client = connect(&mut core);
    assert!(!core.list_watched(), "a client that said nothing yet");
    set_presence(&mut core, client, true, false);
    assert!(core.list_watched());
    set_presence(&mut core, client, false, false);
    assert!(!core.list_watched());
    core.input(Input::RemoteOnline(true));
    assert!(core.list_watched());
    core.input(Input::RemoteOnline(false));
    assert!(!core.list_watched());
}

#[test]
fn a_client_opening_its_list_lists_what_changed_while_away() {
    use super::fixtures::{connect, set_presence};
    let dir = tempfile::tempdir().unwrap();
    let mut core = closed_state(dir.path());
    let started = startup();
    answer_listings(&mut core, started, &[]);
    core.input(changed());
    let client = connect(&mut core);
    set_presence(&mut core, client, true, false);
    assert_eq!(core.schedule_history_at(started + RELIST_INTERVAL), None);
    assert_eq!(list_jobs(&mut core).len(), 2, "both Agents changed");
}
