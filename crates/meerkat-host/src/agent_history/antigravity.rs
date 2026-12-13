//! ACP session IDs and transcripts created by this Host. A separate header lets the
//! session catalog read titles without loading conversation bodies or image attachments.
use super::{
    Message, Origin, Provider, Role, Session, SessionSource, Transcript, activity, plan, usage,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use meerkat_presentation::images::Image;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

pub(crate) const DIRECTORY: &str = "antigravity-sessions";
const HEADER_LIMIT: u64 = 64 * 1024;

#[derive(Serialize, Deserialize)]
struct Header {
    id: String,
    title: String,
    cwd: String,
    updated: SystemTime,
}

#[derive(Serialize, Deserialize)]
struct StoredMessage {
    role: Role,
    text: String,
    images: Vec<StoredImage>,
}

#[derive(Serialize, Deserialize)]
struct StoredImage {
    id: String,
    base64: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Body {
    #[serde(default)]
    context_window: Option<meerkat_protocol::view::ContextWindow>,
    messages: Vec<StoredMessage>,
    activity: Vec<(usize, Vec<activity::Step>)>,
    turns: Vec<usage::Turn>,
    plan: plan::Plan,
}

fn path(root: &Path, id: &str) -> PathBuf {
    // ACP IDs are opaque, including slashes, Unicode, or platform-reserved characters.
    let digest = ring::digest::digest(&ring::digest::SHA256, id.as_bytes());
    let name = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest.as_ref());
    root.join(DIRECTORY).join(format!("{name}.jsonl"))
}

fn header(reader: &mut impl BufRead) -> io::Result<Header> {
    let mut line = Vec::new();
    reader.take(HEADER_LIMIT).read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        return Err(io::Error::other("Invalid Antigravity history header"));
    }
    Ok(serde_json::from_slice(&line)?)
}

fn session(path: &Path, meta: Header) -> Session {
    Session {
        provider: Provider::Antigravity,
        id: meta.id,
        title: meta.title,
        cwd: meta.cwd,
        origin: Origin::File(path.to_owned()),
        source: Some(SessionSource::Meerkat),
        source_raw: Some("meerkat".into()),
        updated: meta.updated,
    }
}

pub(super) fn entry(path: &Path) -> io::Result<Session> {
    let header = header(&mut BufReader::new(File::open(path)?))?;
    Ok(session(path, header))
}

pub(crate) fn saved(root: &Path, id: &str) -> Option<Session> {
    entry(&path(root, id)).ok().filter(|s| s.id == id)
}

pub(crate) fn save(
    root: &Path,
    id: &str,
    row: &Session,
    transcript: &Transcript,
) -> io::Result<Session> {
    let directory = root.join(DIRECTORY);
    std::fs::create_dir_all(&directory)?;
    let dest = path(root, id);
    let meta = Header {
        id: id.into(),
        title: row.title.clone(),
        cwd: row.cwd.clone(),
        updated: row.updated,
    };
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut out = BufWriter::new(&mut file);
        let meta_line = serde_json::to_vec(&meta)?;
        if meta_line.len() >= HEADER_LIMIT as usize {
            return Err(io::Error::other(
                "Antigravity history header exceeds size limit",
            ));
        }
        out.write_all(&meta_line)?;
        out.write_all(b"\n")?;
        let body = Body {
            context_window: transcript.context_window,
            messages: transcript
                .messages
                .iter()
                .map(|m| StoredMessage {
                    role: m.role,
                    text: m.text.clone(),
                    images: m
                        .images
                        .iter()
                        .map(|img| StoredImage {
                            id: img.id.clone(),
                            base64: img.data.as_ref().map(|data| STANDARD.encode(&data.bytes)),
                        })
                        .collect(),
                })
                .collect(),
            activity: transcript
                .activity
                .iter()
                .map(|a| (a.after, a.steps.clone()))
                .collect(),
            turns: transcript.turns.clone(),
            plan: transcript.plan.clone(),
        };
        serde_json::to_writer(&mut out, &body)?;
        out.flush()?;
    }
    if file.as_file().metadata()?.len() > super::MAX_TRANSCRIPT {
        return Err(io::Error::other("Antigravity history exceeds size limit"));
    }
    file.as_file().sync_all()?;
    file.persist(&dest)?;
    Ok(session(&dest, meta))
}

pub(super) fn read(path: &Path) -> io::Result<Transcript> {
    let file = File::open(path)?;
    if file.metadata()?.len() > super::MAX_TRANSCRIPT {
        return Err(io::Error::other("Antigravity history exceeds size limit"));
    }
    let mut reader = BufReader::new(file.take(super::MAX_TRANSCRIPT));
    header(&mut reader)?;
    let body: Body = serde_json::from_reader(reader)?;
    let mut messages = Vec::with_capacity(body.messages.len());
    let mut previous = Role::User;
    for stored in body.messages {
        let mut msg = Message::new(stored.role, stored.text);
        msg.turn_start = stored.role == Role::Assistant && previous == Role::User;
        previous = stored.role;
        msg.images = stored
            .images
            .into_iter()
            .map(|stored| match stored.base64 {
                Some(s) => STANDARD
                    .decode(s)
                    .map(|data| Image::from_bytes(data.into()))
                    .map_err(io::Error::other),
                None => Ok(Image {
                    id: stored.id,
                    data: None,
                }),
            })
            .collect::<io::Result<_>>()?;
        messages.push(Arc::new(msg));
    }
    Ok(Transcript {
        context_window: body.context_window.filter(|w| w.capacity > 0),
        messages,
        activity: body
            .activity
            .into_iter()
            .map(|(after, steps)| Arc::new(activity::Activity { after, steps }))
            .collect(),
        turns: body.turns,
        plan: body.plan,
        ..Transcript::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_and_reading_an_owned_session_after_restart_preserve_its_identity_and_turns() {
        let root = tempfile::tempdir().unwrap();
        let id = "opaque/session:三";
        let row = Session {
            provider: Provider::Antigravity,
            id: "live-0".into(),
            title: "Read project status".into(),
            cwd: root.path().to_string_lossy().into_owned(),
            updated: SystemTime::now(),
            origin: Origin::AppServer,
            source: None,
            source_raw: None,
        };
        let ask = Arc::new(Message::new(Role::User, "Read project status".into()));
        let mut transcript = Transcript {
            context_window: meerkat_protocol::view::ContextWindow::new(40, 200),
            messages: vec![ask],
            ..Default::default()
        };
        let initial = save(root.path(), id, &row, &transcript).unwrap();
        let mut reply = Message::new(Role::Assistant, "Everything is clean.".into());
        reply.turn_start = true;
        transcript.messages.push(Arc::new(reply));
        transcript.activity.push(Arc::new(activity::Activity {
            after: 1,
            steps: vec![activity::Step::Command(activity::Command {
                command: "git status".into(),
                description: None,
                failed: false,
            })],
        }));
        save(root.path(), id, &row, &transcript).unwrap();
        assert_eq!(saved(root.path(), id), Some(initial.clone()));
        assert!(saved(root.path(), "../outside").is_none());
        let listing = super::super::list(Provider::Antigravity, root.path()).unwrap();
        assert_eq!(listing.sessions, std::slice::from_ref(&initial));
        assert_eq!(
            super::super::read(Provider::Antigravity, &initial).unwrap(),
            transcript
        );
    }
}
