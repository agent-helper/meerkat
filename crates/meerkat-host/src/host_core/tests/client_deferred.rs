//! Reads a protocol client asks for that would block the Host's thread: a listed history
//! session's transcript, read by the history worker, and a file preview, read off the
//! thread. The request waits with its reply channel; the Host answers it when the work
//! reports back, under the original request ID, without opening anything or changing what
//! any client sees.

use super::fixtures::{checked, request_of};
use super::fixtures::{connect, failure, submit};
use super::*;
use crate::agent_history::Job;
use crate::application::{ConnectionId, MAX_DEFERRED, MAX_DEFERRED_PER_CONNECTION, MAX_READS_OUT};
use meerkat_protocol::view::{
    ClientOperation as O, ClientReply, ClientReplyPayload as R, ConversationDetail,
    FilePreviewContent, Provider as WireProvider, SessionAddress, SessionOperation,
};
use serde_json::json;
use tokio::sync::oneshot::{Receiver, error::TryRecvError};

type Pending = Receiver<ClientReply>;

fn send(core: &mut HostCore, c: ConnectionId, id: &str, operation: O) -> Pending {
    let request = request_of(core, c, id, operation);
    submit(core, request)
}

/// Not answered yet, and still to be.
fn waits(pending: &mut Pending) -> bool {
    matches!(pending.try_recv(), Err(TryRecvError::Empty))
}

fn replied(pending: &mut Pending, id: &str) -> R {
    checked(pending.try_recv().expect("answered"), id)
}

/// The history worker's reads for protocol clients; the browser's own listings are left
/// out, and no conversation reads its session (none was opened, joined or resumed).
fn detail_reads(core: &mut HostCore) -> Vec<Job> {
    let jobs = core.take_agent_history_jobs();
    assert!(
        !jobs.iter().any(|job| matches!(job, Job::Conversation(..))),
        "{jobs:?}"
    );
    jobs.into_iter()
        .filter(|job| matches!(job, Job::Detail(..)))
        .collect()
}

/// Runs `jobs` as the history worker does and reports back to the Host.
fn run(core: &mut HostCore, jobs: Vec<Job>) {
    let root = core.provider_root_override.clone();
    for job in jobs {
        let loaded = job.run_in(&Default::default(), &Default::default(), root.as_deref());
        core.input(Input::AgentHistoryLoaded(loaded));
    }
}

/// Runs the protocol clients' file reads as the Host's effects do; returns how many ran.
fn run_file_reads(core: &mut HostCore) -> usize {
    use crate::host_core::FileReadKind;
    let reads = core.take_file_reads();
    let count = reads.len();
    for read in reads {
        let (target, base, home) = (&read.target, &read.base, read.home.as_deref());
        match read.kind {
            FileReadKind::Preview => {
                let raw = crate::preview::read_raw(target, base, home);
                core.input(Input::FilePreviewRead(read.id, Box::new(raw)));
            }
            FileReadKind::Image => {
                let image = crate::preview::read_image(target, base, home);
                core.input(Input::FilePreviewImageRead(read.id, Box::new(image)));
            }
        }
    }
    count
}

#[test]
fn image_files_a_preview_links_to_are_read_off_the_host_thread() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let a = connect(&mut core);
    let project = dir.path().join("project");
    let png = meerkat_presentation::images::encode_png(&image::RgbaImage::new(2, 3));
    std::fs::write(project.join("shot.png"), &png).unwrap();
    std::fs::write(project.join("main.rs"), "fn main() {}\n").unwrap();
    let mut gif = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
        for shade in [0, 255] {
            encoder
                .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    2,
                    3,
                    image::Rgba([shade, 0, 0, 255]),
                )))
                .unwrap();
        }
    }
    std::fs::write(project.join("anim.gif"), &gif).unwrap();
    std::fs::write(project.join("broken.gif"), b"GIF89a....").unwrap();
    let large = vec![0u8; crate::preview::MAX_BYTES + 1];
    std::fs::write(project.join("huge.png"), large).unwrap();
    let mut image = |target: &str| {
        let read = O::ReadFilePreviewImage {
            session: listed(),
            target: target.into(),
        };
        let mut pending = send(&mut core, a, "i", read);
        assert!(waits(&mut pending), "no file is read on the Host's thread");
        assert_eq!(run_file_reads(&mut core), 1);
        replied(&mut pending, "i")
    };
    match image("shot.png") {
        R::Image(payload) => {
            assert_eq!(payload.context.session, listed());
            assert_eq!(payload.data, png);
            let metadata = payload.image.metadata.expect("shown");
            assert_eq!((metadata.width, metadata.height), (2, 3));
        }
        other => panic!("not an image: {other:?}"),
    }
    assert_eq!(failure(&image("main.rs")), "not_an_image");
    let R::Image(payload) = image("anim.gif") else {
        panic!("expected GIF preview")
    };
    assert_eq!(payload.data, gif);
    let metadata = payload.image.metadata.unwrap();
    assert_eq!(metadata.media_type, "image/gif");
    assert_eq!((metadata.width, metadata.height), (2, 3));
    assert_eq!(failure(&image("broken.gif")), "image_unavailable");
    assert_eq!(failure(&image("huge.png")), "image_too_large");
    assert_eq!(failure(&image("gone.png")), "not_found");
}

fn conversation(payload: R) -> ConversationDetail {
    match payload {
        R::Conversation(detail) => *detail,
        other => panic!("not a conversation: {other:?}"),
    }
}

fn texts(detail: &ConversationDetail) -> Vec<&str> {
    detail
        .transcript
        .messages
        .iter()
        .map(|m| m.text.as_str())
        .collect()
}

/// History session `s`, listed and not opened: see [`super::control::two_turn_state`].
fn listed() -> SessionAddress {
    SessionAddress::new(WireProvider::Claude, "s").unwrap()
}

fn page(session: SessionAddress, before: Option<u64>, limit: u32) -> O {
    O::ReadConversation {
        session,
        before,
        limit,
    }
}

#[test]
fn a_listed_history_session_is_read_off_the_host_thread_without_opening_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let a = connect(&mut core);
    let b = connect(&mut core);
    let mut pending = send(&mut core, a, "c1", page(listed(), None, 3));
    assert!(
        waits(&mut pending),
        "no transcript is read on the Host's thread"
    );
    let reads = detail_reads(&mut core);
    assert_eq!(
        reads.len(),
        1,
        "one read of the listed transcript: {reads:?}"
    );
    run(&mut core, reads);
    let detail = conversation(replied(&mut pending, "c1"));
    assert_eq!(detail.session, listed());
    assert_eq!(detail.identity, core.identity());
    assert_eq!(texts(&detail), ["one", "second", "two"]);
    assert_eq!(detail.transcript.start, 1);
    assert_eq!(detail.transcript.previous_before, Some(1));
    assert!(detail.pending.is_empty());
    // Read, not opened: no conversation, no client's view moved.
    assert!(core.agent_chat.sessions.is_empty(), "nothing was opened");
    for c in [a, b] {
        assert_eq!(core.client(c).unwrap().view, None);
    }

    // The page is the one the Host gives of the same session once it holds it.
    let resume = O::Sessions(SessionOperation::Resume {
        session: listed(),
        input: None,
    });
    drop(send(&mut core, b, "resume", resume));
    fixtures::run_conversation_reads(&mut core);
    let session = super::fixtures::owned(&core, 0);
    let held = conversation(super::fixtures::ask(
        &mut core,
        b,
        "c2",
        page(session, None, 3),
    ));
    assert_eq!(held.transcript, detail.transcript, "the same conversion");
}

/// History session `s` whose first message carries a 4×2 PNG; its image ID.
fn with_image(dir: &Path) -> (HostCore, String) {
    use base64::Engine as _;
    let mut core = super::control::two_turn_state(dir);
    let png = meerkat_presentation::images::encode_png(&image::RgbaImage::new(4, 2));
    let data = base64::engine::general_purpose::STANDARD.encode(&png);
    let block =
        json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":data}});
    let rows = [
        json!({"type":"user","uuid":"u1","parentUuid":null,"sessionId":"s","message":{"content":[{"type":"text","text":"look"},block]}}),
        json!({"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"s","message":{"content":[{"type":"text","text":"seen"}]}}),
    ];
    let rows: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(dir.join("agent-home/projects/project/s.jsonl"), rows).unwrap();
    let a = connect(&mut core);
    let mut pending = send(&mut core, a, "first", page(listed(), None, 10));
    let reads = detail_reads(&mut core);
    run(&mut core, reads);
    let detail = conversation(replied(&mut pending, "first"));
    let id = detail.transcript.messages[0].images[0].id.clone();
    (core, id)
}

#[test]
fn older_pages_and_images_reuse_the_transcript_read() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, image) = with_image(dir.path());
    let a = connect(&mut core);
    // Read once: what follows of the same listing is answered from that read, at once.
    let mut older = send(&mut core, a, "older", page(listed(), Some(1), 10));
    assert_eq!(texts(&conversation(replied(&mut older, "older"))), ["look"]);
    let read = O::ReadImage {
        session: listed(),
        image_id: image,
    };
    let mut pending = send(&mut core, a, "image", read);
    match replied(&mut pending, "image") {
        R::Image(payload) => {
            assert_eq!(payload.image.metadata.unwrap().width, 4);
            assert!(!payload.data.is_empty());
        }
        other => panic!("not an image: {other:?}"),
    }
    let mut missing = send(
        &mut core,
        a,
        "none",
        O::ReadImage {
            session: listed(),
            image_id: "none".into(),
        },
    );
    assert_eq!(failure(&replied(&mut missing, "none")), "not_found");
    assert!(detail_reads(&mut core).is_empty(), "no second read");

    // The listing says the session moved on: it is read again.
    let mut moved = core.agent_history.sessions[0].clone();
    moved.updated += std::time::Duration::from_secs(1);
    core.agent_history.sessions = vec![moved].into();
    let mut again = send(&mut core, a, "again", page(listed(), None, 10));
    assert!(waits(&mut again));
    assert_eq!(detail_reads(&mut core).len(), 1);
}

#[test]
fn a_session_running_elsewhere_is_read_anew_each_time() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = with_image(dir.path());
    let a = connect(&mut core);
    let terminal = fixtures::terminal("s", dir.path().join("project"), true);
    core.input(fixtures::live(vec![terminal], Vec::new()));
    // Its process writes the transcript: what was read before is not current.
    for id in ["r1", "r2"] {
        let mut pending = send(&mut core, a, id, page(listed(), None, 10));
        assert!(waits(&mut pending), "{id} reads the transcript again");
        let reads = detail_reads(&mut core);
        assert_eq!(reads.len(), 1);
        run(&mut core, reads);
        let detail = conversation(replied(&mut pending, id));
        assert_eq!(texts(&detail), ["look", "seen"]);
    }
}

#[test]
fn concurrent_reads_of_one_session_share_one_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let (a, b) = (connect(&mut core), connect(&mut core));
    let mut first = send(&mut core, a, "a", page(listed(), None, 1));
    let mut second = send(&mut core, b, "b", page(listed(), None, 2));
    let reads = detail_reads(&mut core);
    assert_eq!(reads.len(), 1, "one read serves both");
    assert!(waits(&mut first) && waits(&mut second));
    run(&mut core, reads);
    assert_eq!(texts(&conversation(replied(&mut first, "a"))), ["two"]);
    assert_eq!(
        texts(&conversation(replied(&mut second, "b"))),
        ["second", "two"]
    );
}

#[test]
fn a_session_opened_meanwhile_is_answered_as_the_host_holds_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let a = connect(&mut core);
    let mut pending = send(&mut core, a, "c", page(listed(), None, 10));
    let reads = detail_reads(&mut core);
    let resume = O::Sessions(SessionOperation::Resume {
        session: listed(),
        input: None,
    });
    drop(send(&mut core, a, "resume", resume));
    fixtures::run_conversation_reads(&mut core);
    // What the Host holds now is newer than the history read still out.
    let added = crate::agent_history::Message::new(crate::agent_history::Role::User, "held".into());
    core.agent_chat.sessions[0]
        .transcript
        .messages
        .push(std::sync::Arc::new(added));
    run(&mut core, reads);
    let detail = conversation(replied(&mut pending, "c"));
    assert_eq!(texts(&detail).last(), Some(&"held"));
}

#[test]
fn what_the_host_cannot_read_or_holds_no_pending_for_is_answered_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let a = connect(&mut core);
    let unlisted = SessionAddress::new(WireProvider::Claude, "elsewhere").unwrap();
    let ask = |core: &mut HostCore, id: &str, operation| {
        let mut pending = send(core, a, id, operation);
        failure(&replied(&mut pending, id)).to_owned()
    };
    assert_eq!(
        ask(&mut core, "c", page(unlisted.clone(), None, 3)),
        "not_found"
    );
    let image = O::ReadImage {
        session: unlisted.clone(),
        image_id: "i".into(),
    };
    assert_eq!(ask(&mut core, "i", image), "not_found");
    let preview = O::ReadFilePreview {
        session: unlisted,
        target: "README.md".into(),
    };
    assert_eq!(ask(&mut core, "p", preview), "not_found");
    // A listed session the Host has not opened has no pending request it holds.
    let detail = O::ReadPendingDetail {
        session: listed(),
        pending_id: "p".into(),
        cursor: None,
        max_bytes: 1024,
    };
    assert_eq!(ask(&mut core, "d", detail), "stale_pending");
    let answers = O::RespondAnswers {
        session: listed(),
        pending_id: "p".into(),
        answers: Vec::new(),
    };
    assert_eq!(ask(&mut core, "r", answers), "stale_pending");
    let output = O::ReadToolOutput {
        session: listed(),
        tool_id: "t".into(),
        cursor: None,
        max_bytes: 1024,
    };
    assert_eq!(ask(&mut core, "t", output), "not_found");
    assert!(detail_reads(&mut core).is_empty());
    assert!(core.take_file_reads().is_empty());
}

#[test]
fn deferred_reads_are_bounded_per_connection_and_per_host() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let a = connect(&mut core);
    let mut held: Vec<_> = (0..MAX_DEFERRED_PER_CONNECTION)
        .map(|n| send(&mut core, a, &format!("a{n}"), page(listed(), None, 3)))
        .collect();
    let mut over = send(&mut core, a, "over", page(listed(), None, 3));
    assert_eq!(failure(&replied(&mut over, "over")), "read_capacity");
    // Other connections still wait, up to the Host's bound.
    let mut connections = vec![a];
    while held.len() < MAX_DEFERRED {
        let c = connect(&mut core);
        connections.push(c);
        for _ in 0..MAX_DEFERRED_PER_CONNECTION.min(MAX_DEFERRED - held.len()) {
            let id = format!("r{}", held.len());
            held.push(send(&mut core, c, &id, page(listed(), None, 3)));
        }
    }
    let late = connect(&mut core);
    let mut refused = send(&mut core, late, "late", page(listed(), None, 3));
    assert_eq!(failure(&replied(&mut refused, "late")), "read_capacity");
    assert!(held.iter_mut().all(waits));
    // Answered, they make room again.
    let reads = detail_reads(&mut core);
    assert_eq!(reads.len(), 1);
    run(&mut core, reads);
    assert!(held.iter_mut().all(|p| p.try_recv().is_ok()));

    // Each file read is work of its own: at most MAX_READS_OUT are out at once.
    let session = listed();
    let mut previews = Vec::new();
    for (n, c) in connections.iter().cycle().take(MAX_READS_OUT).enumerate() {
        let read = O::ReadFilePreview {
            session: session.clone(),
            target: format!("file{n}.txt"),
        };
        previews.push(send(&mut core, *c, &format!("p{n}"), read));
    }
    let mut one_more = send(
        &mut core,
        late,
        "more",
        O::ReadFilePreview {
            session,
            target: "more.txt".into(),
        },
    );
    assert_eq!(failure(&replied(&mut one_more, "more")), "read_capacity");
    assert_eq!(run_file_reads(&mut core), MAX_READS_OUT);
    assert!(previews.iter_mut().all(|p| p.try_recv().is_ok()));
}

#[test]
fn a_closed_connection_is_not_answered_and_frees_its_slots() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let a = connect(&mut core);
    let mut held: Vec<_> = (0..MAX_DEFERRED_PER_CONNECTION)
        .map(|n| send(&mut core, a, &format!("a{n}"), page(listed(), None, 3)))
        .collect();
    let reads = detail_reads(&mut core);
    core.disconnect(a);
    assert!(
        held.iter_mut()
            .all(|p| matches!(p.try_recv(), Err(TryRecvError::Closed))),
        "its replies are dropped with it"
    );
    // The read still comes back; nobody is answered, and another client is served from it.
    run(&mut core, reads);
    let b = connect(&mut core);
    let mut pending = send(&mut core, b, "b", page(listed(), None, 3));
    assert_eq!(texts(&conversation(replied(&mut pending, "b"))).len(), 3);
}

#[test]
fn a_stopping_host_answers_what_waits() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let a = connect(&mut core);
    let mut pending = send(&mut core, a, "c", page(listed(), None, 3));
    core.stop_deferred();
    assert_eq!(failure(&replied(&mut pending, "c")), "shutting_down");
    // What comes back after is answered to nobody.
    let reads = detail_reads(&mut core);
    run(&mut core, reads);
}

#[test]
fn reads_are_served_while_a_maintenance_lease_drains_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let a = connect(&mut core);
    core.prepare_shutdown(a, true).expect("idle: a lease");
    let mut pending = send(&mut core, a, "c", page(listed(), None, 3));
    let reads = detail_reads(&mut core);
    run(&mut core, reads);
    assert_eq!(texts(&conversation(replied(&mut pending, "c"))).len(), 3);
    let project = dir.path().join("project");
    std::fs::write(project.join("notes.md"), "# Notes\n").unwrap();
    let preview = O::ReadFilePreview {
        session: listed(),
        target: "notes.md".into(),
    };
    let mut pending = send(&mut core, a, "p", preview);
    assert!(waits(&mut pending));
    run_file_reads(&mut core);
    assert!(matches!(replied(&mut pending, "p"), R::FilePreview(_)));
}

#[test]
fn file_previews_are_read_off_the_host_thread() {
    use meerkat_protocol::view::{PreviewTextFormat, PreviewUnavailable};
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let a = connect(&mut core);
    let project = dir.path().join("project");
    std::fs::write(project.join("main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(project.join("notes.md"), "# Notes\n").unwrap();
    let large = "word\n".repeat(crate::preview::MARKDOWN_RENDER_LIMIT / 5 + 2);
    std::fs::write(project.join("large.md"), &large).unwrap();
    // From a listed session's folder, not opened, and from a conversation the Host holds.
    let resume = O::Sessions(SessionOperation::Resume {
        session: listed(),
        input: None,
    });
    drop(send(&mut core, a, "resume", resume));
    fixtures::run_conversation_reads(&mut core);
    let held = super::fixtures::owned(&core, 0);
    for session in [listed(), held] {
        let mut preview = |target: &str| {
            let read = O::ReadFilePreview {
                session: session.clone(),
                target: target.into(),
            };
            let mut pending = send(&mut core, a, "p", read);
            assert!(waits(&mut pending), "no file is read on the Host's thread");
            assert_eq!(run_file_reads(&mut core), 1);
            match replied(&mut pending, "p") {
                R::FilePreview(preview) => {
                    assert_eq!(preview.context.session, session);
                    *preview
                }
                other => panic!("not a preview: {other:?}"),
            }
        };
        let source = preview("main.rs:1");
        assert_eq!(
            source.path,
            project.join("main.rs").to_string_lossy().as_ref()
        );
        assert_eq!(source.lines.map(|l| l.start), Some(1));
        match source.content {
            FilePreviewContent::Text(text) => {
                assert_eq!(text.text, "fn main() {}\n");
                assert_eq!(text.language, "rs");
                assert_eq!(text.format, PreviewTextFormat::Source);
            }
            other => panic!("not text: {other:?}"),
        }
        match preview("notes.md").content {
            FilePreviewContent::Text(text) => {
                assert_eq!(text.format, PreviewTextFormat::Markdown);
                assert!(!text.large_markdown);
            }
            other => panic!("not text: {other:?}"),
        }
        // Too large to render, Markdown read whole shows as source.
        match preview("large.md").content {
            FilePreviewContent::Text(text) => {
                assert_eq!(text.text, large);
                assert_eq!(text.format, PreviewTextFormat::Source);
                assert!(text.large_markdown && !text.truncated);
            }
            other => panic!("not text: {other:?}"),
        }
        assert_eq!(
            preview("absent.txt").content,
            FilePreviewContent::Unavailable(PreviewUnavailable::Missing)
        );
    }
}

#[test]
fn revocation_drops_an_in_flight_preview_before_it_can_reply() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = super::control::two_turn_state(dir.path());
    let phone = super::fixtures::phone_device(&mut core, "phone-1");
    let project = dir.path().join("project");
    std::fs::write(project.join("secret.txt"), "private fixture").unwrap();
    let mut pending = send(
        &mut core,
        phone,
        "read",
        O::ReadFilePreview {
            session: listed(),
            target: "secret.txt".into(),
        },
    );
    assert!(waits(&mut pending));
    core.input(Input::Remote(crate::remote::RemoteEvent::Devices(Ok(
        vec![],
    ))));
    run_file_reads(&mut core);
    assert!(
        pending.try_recv().is_err(),
        "a revoked connection must receive no content"
    );
    assert!(
        core.client(phone).is_none(),
        "subscriptions/presence leave with the device"
    );
}
