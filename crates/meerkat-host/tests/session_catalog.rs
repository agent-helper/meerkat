use meerkat_host::{
    agent_history::{
        Message, Role, Transcript,
        activity::{Activity, Command, Step},
    },
    remote::{
        catalog::{Catalog, Entry, ProjectsContext, ReadRequest, Source, Summary},
        protocol::pb::{self, Provider as PbProvider, catalog_reply::Kind},
    },
    runtime::Provider,
};
use prost::Message as _;
use std::sync::Arc;

fn entry(provider: Provider, id: &str) -> Entry {
    Entry {
        summary: Summary {
            source: meerkat_protocol::view::SessionSource::Meerkat,
            source_info: None,
            provider,
            session_id: id.into(),
            title: format!("title {id}"),
            cwd: "/tmp/project".into(),
            updated: std::time::UNIX_EPOCH + std::time::Duration::from_secs(1),
            kind: "owned".into(),
            status: "done".into(),
            capabilities: Default::default(),
            states: Default::default(),
        },
        source: Source::Owned(Transcript {
            context_window: None,
            activity: Vec::new(),
            messages: vec![
                Message::new(Role::User, "hello".into()).into(),
                Message::new(Role::Assistant, "answer".into()).into(),
            ],
            warning: None,
            turns: Vec::new(),
            inflight: Default::default(),
            plan: Default::default(),
        }),
        alive: true,
    }
}
/// A list read, as the phone sends it.
fn list(catalog: &Catalog, kind: pb::catalog_request::Kind) -> Result<Kind, &'static str> {
    let request = ReadRequest::try_from(pb::CatalogRequest {
        source_filter: None,
        kind: Some(kind),
    })?;
    Ok(catalog.read(request)?.kind.expect("a reply kind"))
}
fn sessions(catalog: &Catalog, offset: u64, limit: Option<u32>) -> pb::SessionsResult {
    match list(
        catalog,
        pb::catalog_request::Kind::Sessions(pb::SessionsRequest { offset, limit }),
    ) {
        Ok(Kind::Sessions(result)) => result,
        other => panic!("not a sessions page: {other:?}"),
    }
}
fn projects(catalog: &Catalog, offset: u64, limit: Option<u32>) -> pb::ProjectsResult {
    match list(
        catalog,
        pb::catalog_request::Kind::Projects(pb::ProjectsRequest { offset, limit }),
    ) {
        Ok(Kind::Projects(result)) => result,
        other => panic!("not a projects page: {other:?}"),
    }
}
fn project_sessions(
    catalog: &Catalog,
    project: &str,
    offset: u64,
    limit: Option<u32>,
) -> Result<pb::ProjectSessionsResult, &'static str> {
    match list(
        catalog,
        pb::catalog_request::Kind::ProjectSessions(pb::ProjectSessionsRequest {
            project: project.into(),
            offset,
            limit,
        }),
    )? {
        Kind::ProjectSessions(result) => Ok(result),
        other => panic!("not a project page: {other:?}"),
    }
}
fn publish(catalog: &Catalog, entries: Vec<Entry>, loading: bool, warning: Option<String>) {
    let mut paths = entries
        .iter()
        .filter(|entry| !entry.summary.session_id.trim().is_empty())
        .map(|entry| entry.summary.cwd.clone())
        .filter(|cwd| !cwd.trim().is_empty())
        .collect::<Vec<_>>();
    paths.sort();
    paths.dedup();
    catalog.publish_with_projects(entries, loading, warning, project_context(paths));
}
fn project_context(paths: impl IntoIterator<Item = impl AsRef<str>>) -> ProjectsContext {
    let mut projects = meerkat_host::projects::ProjectList::default();
    for path in paths {
        projects.add(path.as_ref());
    }
    ProjectsContext {
        projects: Arc::new(projects),
        ..Default::default()
    }
}

fn read_detail(
    catalog: &Catalog,
    provider: Provider,
    session_id: &str,
    before: Option<usize>,
    limit: usize,
    activity: bool,
) -> Result<pb::DetailResult, &'static str> {
    match catalog.read(ReadRequest::Detail {
        provider,
        session_id: session_id.into(),
        before,
        limit,
        activity,
        since: None,
    })? {
        pb::CatalogReply {
            kind: Some(Kind::Detail(page)),
        } => Ok(page),
        other => panic!("{other:?}"),
    }
}
/// The message of `item`; panics on an activity or an append.
fn message(item: &pb::Item) -> &pb::Message {
    match &item.kind {
        Some(pb::item::Kind::Message(message)) => message,
        other => panic!("{other:?}"),
    }
}
/// The steps of `item`; panics on a message or an append.
fn steps(item: &pb::Item) -> &[pb::Step] {
    match &item.kind {
        Some(pb::item::Kind::Activity(activity)) => &activity.steps,
        other => panic!("{other:?}"),
    }
}
/// What `item` is, as `detail` named it in JSON.
fn role(item: &pb::Item) -> &'static str {
    match &item.kind {
        Some(pb::item::Kind::Activity(_)) => "activity",
        Some(pb::item::Kind::Message(m)) if m.role() == pb::Role::User => "user",
        Some(pb::item::Kind::Message(_)) => "assistant",
        other => panic!("{other:?}"),
    }
}
fn command_of(step: &pb::Step) -> &str {
    match &step.kind {
        Some(pb::step::Kind::Command(command)) => &command.command,
        other => panic!("{other:?}"),
    }
}
#[test]
fn list_paginates_both_providers_and_detail_uses_provider_plus_id() {
    let catalog = Catalog::default();
    publish(
        &catalog,
        vec![
            entry(Provider::Claude, "same"),
            entry(Provider::Codex, "same"),
        ],
        false,
        None,
    );
    let first = sessions(&catalog, 0, Some(1));
    assert_eq!(first.sessions[0].provider(), PbProvider::Claude);
    assert_eq!(first.next, Some(1));
    assert_eq!(first.total, 2);
    let second = sessions(&catalog, 1, Some(1));
    assert_eq!(second.sessions[0].provider(), PbProvider::Codex);
    assert_eq!(second.next, None);
    let detail = read_detail(&catalog, Provider::Codex, "same", None, 1, false).unwrap();
    assert_eq!(message(&detail.messages[0]).text, "answer");
    assert_eq!(detail.before, Some(1));
    assert!(read_detail(&catalog, Provider::Codex, "../../secret", None, 50, false).is_err());
}
#[test]
fn long_message_preserves_unicode_without_truncation() {
    let catalog = Catalog::default();
    let mut e = entry(Provider::Claude, "s");
    e.source = Source::Owned(Transcript {
        context_window: None,
        activity: Vec::new(),
        messages: vec![Message::new(Role::Assistant, "中文🙂".repeat(20000)).into()],
        warning: None,
        turns: Vec::new(),
        inflight: Default::default(),
        plan: Default::default(),
    });
    publish(&catalog, vec![e], false, None);
    let detail = read_detail(&catalog, Provider::Claude, "s", None, 50, false).unwrap();
    assert!(!detail.messages[0].truncated);
    assert_eq!(message(&detail.messages[0]).text, "中文🙂".repeat(20000));
    assert_eq!(detail.before, None);
}

/// A page always holds the newest item it reaches; one too large to send alone is refused.
/// `framed_item_len_is_what_an_item_adds_to_a_page` in `remote/catalog.rs` checks the size
/// this relies on cheaply.
#[test]
#[ignore = "builds and encodes a ~384 MiB transcript; run with --ignored"]
fn detail_page_over_capacity_is_refused() {
    let catalog = Catalog::default();
    let mut e = entry(Provider::Claude, "s");
    let huge = "x".repeat(meerkat_host::remote::protocol::MAX_CONTENT_BYTES);
    e.source = Source::Owned(Transcript {
        context_window: None,
        activity: Vec::new(),
        messages: vec![Message::new(Role::Assistant, huge).into()],
        warning: None,
        turns: Vec::new(),
        inflight: Default::default(),
        plan: Default::default(),
    });
    publish(&catalog, vec![e], false, None);
    assert_eq!(
        read_detail(&catalog, Provider::Claude, "s", None, 50, false).unwrap_err(),
        "capacity"
    );
}

#[cfg(unix)]
#[test]
fn app_server_read_has_one_absolute_deadline() {
    use std::{
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant, SystemTime},
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("silent-codex");
    std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let session = meerkat_host::agent_history::Session {
        provider: Provider::Codex,
        id: "s".into(),
        title: String::new(),
        cwd: dir.path().display().to_string(),
        source: None,
        source_raw: None,
        origin: meerkat_host::agent_history::Origin::AppServer,
        updated: SystemTime::now(),
    };
    let start = Instant::now();
    assert!(
        meerkat_host::agent_history::read_codex_bounded(
            dir.path(),
            Some(&script),
            &session,
            Duration::from_millis(100)
        )
        .is_err()
    );
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn native_claude_and_codex_history_use_registered_sources() {
    use meerkat_host::agent_history::{Origin, Session};
    use std::time::SystemTime;
    let dir = tempfile::tempdir().unwrap();
    for (provider, id, wire) in [
        (
            Provider::Claude,
            "claude",
            r#"{"type":"user","uuid":"u","sessionId":"claude","message":{"content":"Claude saved prompt"}}"#,
        ),
        (
            Provider::Codex,
            "codex",
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"Codex saved prompt"}}"#,
        ),
    ] {
        let file = dir.path().join(format!("{id}.jsonl"));
        std::fs::write(&file, format!("{wire}\n")).unwrap();
        let mut e = entry(provider, id);
        e.source = Source::Native {
            session: Session {
                provider,
                id: id.into(),
                title: String::new(),
                cwd: "/tmp".into(),
                source: None,
                source_raw: None,
                origin: Origin::File(file),
                updated: SystemTime::now(),
            },
            root: dir.path().into(),
            executable: None,
        };
        let catalog = Catalog::default();
        publish(&catalog, vec![e], false, None);
        let detail = read_detail(&catalog, provider, id, None, 50, false).unwrap();
        assert_eq!(
            message(&detail.messages[0]).text,
            format!("{} saved prompt", provider.label())
        );
    }
}

#[test]
fn projects_page_all_valid_groups_and_each_sessions_independently() {
    let catalog = Catalog::default();
    let mut entries = Vec::new();
    for project in 0..23 {
        for session in 0..7 {
            let mut e = entry(Provider::Codex, &format!("{project}-{session}"));
            e.summary.cwd = format!("/projects/p{project:02}");
            entries.push(e);
        }
    }
    let mut invalid = entry(Provider::Codex, "  ");
    invalid.summary.cwd = "/invalid".into();
    entries.push(invalid);
    publish(&catalog, entries, true, Some("loading history".into()));
    let first = projects(&catalog, 0, None);
    assert_eq!(first.projects.len(), 20);
    assert_eq!(first.next, Some(20));
    assert!(first.loading);
    assert_eq!(first.warning.as_deref(), Some("loading history"));
    let group = &first.projects[0];
    assert_eq!(group.id, "/projects/p00");
    assert_eq!(group.total, 7);
    assert_eq!(group.sessions.len(), 5);
    assert_eq!(group.next, Some(5));
    assert_eq!(group.agents().collect::<Vec<_>>(), [PbProvider::Codex]);
    let second = projects(&catalog, 20, None);
    assert_eq!(second.projects.len(), 3);
    assert_eq!(second.next, None);
    let page = project_sessions(&catalog, "/projects/p00", 5, None).unwrap();
    assert_eq!(page.sessions.len(), 2);
    assert_eq!(page.total, 7);
    assert_eq!(page.next, None);
    assert_eq!(
        project_sessions(&catalog, "/etc/passwd", 0, None),
        Err("not_found")
    );
    // Limits are 1–100.
    for limit in [0, 101] {
        assert_eq!(
            list(
                &catalog,
                pb::catalog_request::Kind::Sessions(pb::SessionsRequest {
                    offset: 0,
                    limit: Some(limit),
                })
            ),
            Err("invalid")
        );
    }
    assert_eq!(
        ReadRequest::try_from(pb::CatalogRequest {
            source_filter: None,
            kind: None
        }),
        Err("unsupported")
    );
}

#[test]
fn project_pages_bound_bytes_without_losing_initial_five() {
    let catalog = Catalog::default();
    let entries = (0..20)
        .flat_map(|p| {
            (0..7).map(move |s| {
                let mut e = entry(Provider::Claude, &format!("{p}-{s}"));
                e.summary.cwd = format!("/p{p:02}");
                e.summary.title = "🙂\\\"".repeat(4000);
                e
            })
        })
        .collect();
    publish(&catalog, entries, false, None);
    let page = projects(&catalog, 0, None);
    let groups = &page.projects;
    assert!(!groups.is_empty());
    assert!(groups.len() < 20);
    assert_eq!(page.next, Some(groups.len() as u64));
    assert!(groups.iter().all(|p| p.sessions.len() == 5));
    assert!(page.encoded_len() <= 48 * 1024);
}

/// A page holds as many sessions as fit in 48 KiB of protobuf, the size the phone receives.
#[test]
fn sessions_page_respects_capacity_by_encoded_len() {
    let catalog = Catalog::default();
    let entries = (0..100)
        .map(|i| {
            let mut e = entry(Provider::Claude, &format!("s{i:03}"));
            e.summary.title = "t".repeat(2000);
            e
        })
        .collect();
    publish(&catalog, entries, false, None);
    let page = sessions(&catalog, 0, Some(100));
    let rows = page.sessions.len();
    assert!(rows > 0 && rows < 100, "{rows}");
    assert_eq!(page.next, Some(rows as u64));
    assert_eq!(page.total, 100);
    // Each row as it is framed inside the page: tag, length, body.
    let framed =
        |s: &pb::Session| 1 + prost::length_delimiter_len(s.encoded_len()) + s.encoded_len();
    let used: usize = page.sessions.iter().map(framed).sum();
    assert!(used <= 48 * 1024, "{used}");
    let following = sessions(&catalog, rows as u64, Some(1));
    assert!(
        used + framed(&following.sessions[0]) > 48 * 1024,
        "another row would have fit"
    );
}

#[test]
fn project_catalog_uses_desktop_worktree_group_keys() {
    let catalog = Catalog::default();
    let entries = ["/u/.codex/worktrees/2a20/app", "/projects/app/", "   "]
        .into_iter()
        .enumerate()
        .map(|(i, cwd)| {
            let mut e = entry(Provider::Codex, &i.to_string());
            e.summary.cwd = cwd.into();
            e
        })
        .collect();
    // Only the project itself is listed; the worktree folds into it by name.
    catalog.publish_with_projects(entries, false, None, project_context(["/projects/app"]));
    let page = projects(&catalog, 0, None);
    assert_eq!(page.projects.len(), 1);
    assert_eq!(page.projects[0].id, "/projects/app");
    assert_eq!(page.projects[0].total, 2);
    assert_eq!(page.projects[0].name, "app");
    let sessions = project_sessions(&catalog, "/projects/app", 0, Some(1)).unwrap();
    assert_eq!(sessions.sessions[0].session_id, "0");
    assert_eq!(sessions.next, Some(1));
    // Blank working directories are excluded from the mobile catalog.
}

#[test]
fn configured_projects_merge_across_agents_and_unregistered_sessions_stay_temporary() {
    let catalog = Catalog::default();
    let mut entries = Vec::new();
    for (provider, id, cwd) in [
        (Provider::Claude, "claude-project", "/work/app"),
        (Provider::Codex, "codex-project", "/work/app"),
        (Provider::Claude, "claude-scratch", "/tmp/scratch"),
        (Provider::Codex, "codex-scratch", "/tmp/scratch"),
    ] {
        let mut session = entry(provider, id);
        session.summary.cwd = cwd.into();
        entries.push(session);
    }
    catalog.publish_with_projects(entries, false, None, project_context(["/work/app"]));
    let page = projects(&catalog, 0, Some(20));
    let configured = page
        .projects
        .iter()
        .find(|project| project.id == "/work/app")
        .unwrap();
    assert_eq!(configured.total, 2);
    assert_eq!(
        configured.agents().collect::<Vec<_>>(),
        [PbProvider::Claude, PbProvider::Codex]
    );
    assert_eq!(configured.sessions[0].project_name.as_deref(), Some("app"));
    let temporary = page
        .projects
        .iter()
        .find(|project| project.id == "meerkat:temporary")
        .unwrap();
    assert_eq!(temporary.total, 2);
    assert_eq!(temporary.workspace, "");
    assert!(temporary.temporary);
    assert!(
        temporary
            .sessions
            .iter()
            .all(|session| session.project_id.is_none() && session.temporary)
    );
    let flat = sessions(&catalog, 0, Some(20));
    assert_eq!(
        flat.sessions[0].project_id.as_deref(),
        Some("/work/app"),
        "flat rows carry the Host's configured project identity"
    );
    assert_eq!(flat.sessions[2].project_id, None);
    assert!(flat.sessions[2].temporary);
}

#[test]
fn project_names_reuse_desktop_disambiguation() {
    let catalog = Catalog::default();
    let paths = if cfg!(windows) {
        vec![r"D:\Projects\app", r"D:\Other\app"]
    } else {
        vec!["/projects/app", "/other/app"]
    };
    let entries: Vec<_> = paths
        .iter()
        .enumerate()
        .map(|(index, cwd)| {
            let mut e = entry(Provider::Codex, &index.to_string());
            e.summary.cwd = (*cwd).into();
            e
        })
        .collect();
    let expected =
        meerkat_host::agent_history::group(paths.iter().map(|path| (*path, std::time::UNIX_EPOCH)));
    publish(&catalog, entries, false, None);
    let page = projects(&catalog, 0, Some(20));
    for group in expected {
        let row = page
            .projects
            .iter()
            .find(|row| row.id == group.cwd)
            .unwrap();
        assert_eq!(row.name, group.name);
        assert_eq!(row.workspace, group.cwd);
    }
    assert_ne!(page.projects[0].name, page.projects[1].name);
}

#[test]
fn project_page_order_stays_stable_when_activity_changes() {
    let catalog = Catalog::default();
    let entries: Vec<_> = (0..3)
        .map(|p| {
            let mut e = entry(Provider::Codex, &p.to_string());
            e.summary.cwd = format!("/p{p}");
            e.summary.updated = std::time::UNIX_EPOCH + std::time::Duration::from_secs(3 - p);
            e
        })
        .collect();
    publish(&catalog, entries.clone(), false, None);
    let first = projects(&catalog, 0, Some(1));
    assert_eq!(first.projects[0].id, "/p0");
    // Unix milliseconds.
    assert_eq!(first.projects[0].updated_ms, 3000);
    assert_eq!(first.projects[0].sessions[0].updated_ms, 3000);
    let mut changed = entries;
    changed[2].summary.updated = std::time::UNIX_EPOCH + std::time::Duration::from_secs(100);
    publish(&catalog, changed, false, None);
    let second = projects(&catalog, first.next.unwrap(), Some(2));
    assert_eq!(second.projects[0].id, "/p1");
    assert_eq!(second.projects[1].id, "/p2");
    assert_eq!(second.next, None);
}

#[test]
fn sessions_belong_to_the_deepest_listed_project_containing_their_directory() {
    let catalog = Catalog::default();
    let entries = [
        ("new", "/work/app"),
        ("live", "/work/app/nested/src"),
        ("deep", "/work/app/src"),
        ("sibling", "/work/application"),
    ]
    .into_iter()
    .map(|(id, cwd)| {
        let mut e = entry(Provider::Codex, id);
        e.summary.cwd = cwd.into();
        e
    })
    .collect();
    catalog.publish_with_projects(
        entries,
        false,
        None,
        project_context(["/work/app", "/work/app/nested"]),
    );
    let page = sessions(&catalog, 0, Some(20));
    for (id, expected) in [
        ("new", Some("/work/app")),
        ("live", Some("/work/app/nested")),
        ("deep", Some("/work/app")),
        ("sibling", None),
    ] {
        let row = page
            .sessions
            .iter()
            .find(|row| row.session_id == id)
            .unwrap();
        assert_eq!(row.project_id.as_deref(), expected, "{id}");
        assert_eq!(row.temporary, expected.is_none(), "{id}");
    }
    let page = projects(&catalog, 0, Some(20));
    let total = |id: &str| page.projects.iter().find(|g| g.id == id).unwrap().total;
    assert_eq!(total("/work/app"), 2);
    assert_eq!(total("/work/app/nested"), 1);
    assert_eq!(total("meerkat:temporary"), 1);
}

fn command(text: &str) -> Step {
    Step::Command(Command {
        command: text.into(),
        description: None,
        failed: false,
    })
}
fn activity_catalog() -> Catalog {
    let catalog = Catalog::default();
    let mut e = entry(Provider::Claude, "s");
    e.source = Source::Owned(Transcript {
        context_window: None,
        activity: vec![
            Activity {
                after: 1,
                steps: vec![command("ls")],
            }
            .into(),
            Activity {
                after: 2,
                steps: vec![command("pwd")],
            }
            .into(),
        ],
        messages: vec![
            Message::new(Role::User, "go".into()).into(),
            Message::new(Role::Assistant, "done".into()).into(),
        ],
        warning: None,
        turns: Vec::new(),
        inflight: Default::default(),
        plan: Default::default(),
    });
    publish(&catalog, vec![e], false, None);
    catalog
}
fn detail(
    catalog: &Catalog,
    before: Option<usize>,
    limit: usize,
    activity: bool,
) -> pb::DetailResult {
    read_detail(catalog, Provider::Claude, "s", before, limit, activity).unwrap()
}
#[test]
fn detail_interleaves_activity_only_when_asked() {
    let catalog = activity_catalog();
    let with = detail(&catalog, None, 50, true);
    let rows = &with.messages;
    let roles: Vec<_> = rows.iter().map(role).collect();
    assert_eq!(roles, ["user", "activity", "assistant", "activity"]);
    let indices: Vec<_> = rows.iter().map(|m| m.index).collect();
    assert_eq!(indices, [0, 1, 2, 3]);
    assert_eq!(with.total, 4);
    assert_eq!(command_of(&steps(&rows[1])[0]), "ls");
    assert_eq!(steps(&rows[1])[0].summary, "ls");
    assert!(!rows[1].truncated);
    let without = detail(&catalog, None, 50, false);
    let roles: Vec<_> = without.messages.iter().map(role).collect();
    assert_eq!(roles, ["user", "assistant"]);
    assert_eq!(without.total, 2);
}
#[test]
fn detail_gives_questions_with_the_id_their_answers_name() {
    use meerkat_host::agent_history::{Body, Question};
    let catalog = Catalog::default();
    let mut e = entry(Provider::Claude, "s");
    e.source = Source::Owned(Transcript {
        context_window: None,
        activity: Vec::new(),
        messages: vec![
            Message::new(Role::User, "ask me".into()).into(),
            Message {
                role: Role::Assistant,
                text: "Cats or dogs?\n- Cats\n- Dogs".into(),
                body: Body::Questions {
                    id: "call_1".into(),
                    questions: vec![Question {
                        title: "Cats or dogs?".into(),
                        options: vec!["Cats".into(), "Dogs".into()],
                    }],
                },
                turn_start: true,
                anchor: None,
                images: Vec::new(),
                annotations: Vec::new(),
            }
            .into(),
        ],
        warning: None,
        turns: Vec::new(),
        inflight: Default::default(),
        plan: Default::default(),
    });
    publish(&catalog, vec![e], false, None);
    let rows = detail(&catalog, None, 50, false).messages;
    assert_eq!(message(&rows[0]).body, None);
    assert_eq!(message(&rows[1]).text, "Cats or dogs?\n- Cats\n- Dogs");
    assert_eq!(
        message(&rows[1]).body,
        Some(pb::message::Body::Questions(pb::Questions {
            id: "call_1".into(),
            items: vec![pb::questions::Item {
                title: "Cats or dogs?".into(),
                options: vec!["Cats".into(), "Dogs".into()],
            }],
        }))
    );
}
#[test]
fn detail_gives_an_auto_review_beside_its_english_text() {
    use meerkat_host::agent_history::{Body, Notice, Review, ReviewStatus};
    let catalog = Catalog::default();
    // `detail` reads Claude's session `s`; the field does not depend on the Agent.
    let mut e = entry(Provider::Claude, "s");
    let review = Review {
        status: ReviewStatus::Denied,
        risk: Some("high".into()),
        rationale: Some("Deletes the build".into()),
        kind: "command".into(),
        action: "rm -rf build".into(),
    };
    e.source = Source::Owned(Transcript {
        context_window: None,
        activity: Vec::new(),
        messages: vec![
            Message::new(Role::User, "clean up".into()).into(),
            Message {
                role: Role::Assistant,
                text: review.text(),
                body: Body::Notice(Notice::Review(review)),
                turn_start: false,
                anchor: None,
                images: Vec::new(),
                annotations: Vec::new(),
            }
            .into(),
        ],
        warning: None,
        turns: Vec::new(),
        inflight: Default::default(),
        plan: Default::default(),
    });
    publish(&catalog, vec![e], false, None);
    let rows = detail(&catalog, None, 50, false).messages;
    assert_eq!(message(&rows[0]).body, None);
    assert_eq!(
        message(&rows[1]).text,
        "Auto-review denied (high risk): rm -rf build — Deletes the build"
    );
    assert_eq!(
        message(&rows[1]).body,
        Some(pb::message::Body::Review(pb::Review {
            status: pb::ReviewStatus::Denied.into(),
            risk: pb::ReviewRisk::High.into(),
            rationale: Some("Deletes the build".into()),
            kind: pb::ReviewKind::Command.into(),
            action: "rm -rf build".into(),
        }))
    );
}
#[test]
fn detail_names_where_each_ended_turn_forks() {
    let reply = |text: &str, turn: &str| Message {
        anchor: Some(turn.into()),
        ..Message::new(Role::Assistant, text.into())
    };
    for (status, forks) in [
        ("done", [Some("t1"), Some("t2")]),
        // The last turn is no place to fork until it has ended.
        ("running", [Some("t1"), None]),
        ("needs_input", [Some("t1"), None]),
    ] {
        let catalog = Catalog::default();
        let mut e = entry(Provider::Claude, "s");
        e.summary.status = status.into();
        e.source = Source::Owned(Transcript {
            context_window: None,
            activity: vec![
                Activity {
                    after: 2,
                    steps: vec![command("ls")],
                }
                .into(),
            ],
            messages: vec![
                Message::new(Role::User, "q1".into()).into(),
                reply("r1", "t1").into(),
                Message::new(Role::User, "q2".into()).into(),
                reply("r2", "t2").into(),
            ],
            warning: None,
            turns: Vec::new(),
            inflight: Default::default(),
            plan: Default::default(),
        });
        publish(&catalog, vec![e], false, None);
        let rows = detail(&catalog, None, 50, true).messages;
        let fork_ids: Vec<_> = rows
            .iter()
            .map(|row| match &row.kind {
                Some(pb::item::Kind::Message(m)) => m.fork_id.as_deref(),
                _ => None,
            })
            .collect();
        assert_eq!(fork_ids, [None, forks[0], None, None, forks[1]], "{status}");
        assert_eq!(role(&rows[2]), "activity");
    }
}
#[test]
fn trailing_activity_comes_last() {
    let catalog = activity_catalog();
    let last = detail(&catalog, None, 1, true);
    let rows = &last.messages;
    assert_eq!(rows.len(), 1);
    assert_eq!(role(&rows[0]), "activity");
    assert_eq!(rows[0].index, 3);
    assert_eq!(command_of(&steps(&rows[0])[0]), "pwd");
    assert_eq!(last.before, Some(3));
    let prev = detail(&catalog, Some(3), 1, true);
    assert_eq!(role(&prev.messages[0]), "assistant");
    assert_eq!(message(&prev.messages[0]).text, "done");
}
#[test]
fn detail_request_parses_the_activity_flag() {
    let parse = |detail: pb::DetailRequest| {
        ReadRequest::try_from(pb::CatalogRequest {
            source_filter: None,
            kind: Some(pb::catalog_request::Kind::Detail(detail)),
        })
    };
    let request = |activity| pb::DetailRequest {
        provider: PbProvider::Claude as i32,
        session_id: "s".into(),
        activity,
        ..Default::default()
    };
    let on = parse(request(true)).unwrap();
    assert!(matches!(on, ReadRequest::Detail { activity: true, .. }));
    let off = parse(request(false)).unwrap();
    assert!(matches!(
        off,
        ReadRequest::Detail {
            activity: false,
            limit: 50,
            before: None,
            since: None,
            ..
        }
    ));
    // An unset provider is invalid; one this Host doesn't know, unsupported.
    let mut unset = request(true);
    unset.provider = 0;
    assert_eq!(parse(unset).unwrap_err(), "invalid");
    let mut newer = request(true);
    newer.provider = 99;
    assert_eq!(parse(newer).unwrap_err(), "unsupported");
}
#[test]
fn image_metadata_keeps_tags_stable() {
    use meerkat_presentation::images::Image;
    let catalog = Catalog::default();
    let mut e = entry(Provider::Claude, "s");
    let mut with = Message::new(Role::User, "look".into());
    with.images = vec![Image::unavailable(b"one"), Image::unavailable(b"two")];
    e.source = Source::Owned(Transcript {
        context_window: None,
        activity: Vec::new(),
        messages: vec![
            with.into(),
            Message::new(Role::Assistant, "ok".into()).into(),
        ],
        warning: None,
        turns: Vec::new(),
        inflight: Default::default(),
        plan: Default::default(),
    });
    publish(&catalog, vec![e], false, None);
    let first = detail(&catalog, None, 50, false).messages;
    let second = detail(&catalog, None, 50, false).messages;
    assert_eq!(message(&first[0]).images.len(), 2);
    assert!(message(&first[0]).images[0].unavailable);
    assert!(message(&first[1]).images.is_empty());
    for (a, b) in first.iter().zip(&second) {
        assert!(!a.v.is_empty());
        assert_eq!(a.v, b.v);
    }
}

mod images {
    use super::*;
    use base64::Engine as _;
    use meerkat_presentation::images::Image;
    use serde_json::{Value, json};
    use std::str::FromStr as _;

    #[derive(Clone, Copy)]
    struct Variant(pb::ImageVariant);
    impl std::str::FromStr for Variant {
        type Err = ();
        fn from_str(s: &str) -> Result<Self, ()> {
            Ok(Self(match s {
                "thumbnail" => pb::ImageVariant::Thumbnail,
                "original" => pb::ImageVariant::Original,
                _ => return Err(()),
            }))
        }
    }

    fn noise_png(w: u32, h: u32) -> Vec<u8> {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let img = image::RgbImage::from_fn(w, h, |_, _| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            image::Rgb([state as u8, (state >> 8) as u8, (state >> 16) as u8])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    /// A Claude session file holding one user message with `png`, then an answer.
    fn claude_catalog(dir: &std::path::Path, png: &[u8]) -> (Catalog, std::path::PathBuf, String) {
        let (catalog, file, mut ids) = claude_catalog_of(dir, &[png]);
        (catalog, file, ids.remove(0))
    }

    /// A Claude session file holding a user message for each of `pngs`, oldest first.
    fn claude_catalog_of(
        dir: &std::path::Path,
        pngs: &[&[u8]],
    ) -> (Catalog, std::path::PathBuf, Vec<String>) {
        use meerkat_host::agent_history::{Origin, Session};
        let ids = pngs
            .iter()
            .map(|png| Image::from_bytes(png.to_vec().into()).id)
            .collect();
        let mut lines = String::new();
        let mut parent = Value::Null;
        for (n, png) in pngs.iter().enumerate() {
            let line = json!({"type":"user","uuid":format!("u{n}"),"parentUuid":parent,"sessionId":"s",
                "message":{"content":[
                {"type":"text","text":"look"},
                {"type":"image","source":{"type":"base64","media_type":"image/png",
                    "data":base64::engine::general_purpose::STANDARD.encode(png)}}]}});
            lines.push_str(&format!("{line}\n"));
            parent = json!(format!("u{n}"));
        }
        let file = dir.join("s.jsonl");
        std::fs::write(&file, lines).unwrap();
        let mut e = entry(Provider::Claude, "s");
        e.source = Source::Native {
            session: Session {
                provider: Provider::Claude,
                id: "s".into(),
                title: String::new(),
                cwd: "/tmp".into(),
                source: None,
                source_raw: None,
                origin: Origin::File(file.clone()),
                updated: std::time::SystemTime::now(),
            },
            root: dir.into(),
            executable: None,
        };
        let catalog = Catalog::default();
        publish(&catalog, vec![e], false, None);
        (catalog, file, ids)
    }

    fn read_image(
        catalog: &Catalog,
        provider: PbProvider,
        index: u64,
        id: &str,
        variant: &str,
        offset: usize,
    ) -> Result<pb::ImageResult, &'static str> {
        let request = pb::CatalogRequest {
            source_filter: None,
            kind: Some(pb::catalog_request::Kind::Image(pb::ImageRequest {
                provider: provider as i32,
                session_id: "s".into(),
                index,
                image_id: id.into(),
                variant: Variant::from_str(variant).unwrap().0 as i32,
                offset: offset as u64,
            })),
        };
        match catalog.read(ReadRequest::try_from(request)?)?.kind {
            Some(Kind::Image(chunk)) => Ok(chunk),
            other => panic!("{other:?}"),
        }
    }

    fn request(
        catalog: &Catalog,
        index: u64,
        id: &str,
        variant: &str,
        offset: usize,
    ) -> Result<pb::ImageResult, &'static str> {
        read_image(catalog, PbProvider::Claude, index, id, variant, offset)
    }

    fn read_all(catalog: &Catalog, id: &str, variant: &str) -> (pb::ImageResult, Vec<u8>) {
        let (mut offset, mut bytes, mut first) = (0, Vec::new(), None);
        loop {
            let reply = request(catalog, 0, id, variant, offset).unwrap();
            assert!(reply.data.len() <= meerkat_host::remote::attachments::CHUNK);
            assert_eq!(reply.offset, offset as u64);
            assert_eq!(reply.variant(), Variant::from_str(variant).unwrap().0);
            bytes.extend(&reply.data);
            offset = reply.next_offset as usize;
            first.get_or_insert_with(|| reply.clone());
            if offset == bytes.len() && bytes.len() as u64 == reply.bytes {
                assert!(reply.complete);
                return (first.unwrap(), bytes);
            }
            assert!(!reply.complete);
        }
    }

    /// A chunk is the image's bytes as they are, a full chunk long, not their base64.
    #[test]
    fn image_chunk_is_raw_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let png = noise_png(400, 300);
        assert!(png.len() > meerkat_host::remote::attachments::CHUNK);
        let (catalog, _file, id) = claude_catalog(dir.path(), &png);
        let chunk = request(&catalog, 0, &id, "original", 0).unwrap();
        assert_eq!(chunk.data.len(), meerkat_host::remote::attachments::CHUNK);
        assert_eq!(chunk.data, png[..meerkat_host::remote::attachments::CHUNK]);
    }

    #[test]
    fn image_reads_thumbnail_in_chunks_and_caches_it() {
        let dir = tempfile::tempdir().unwrap();
        let (catalog, file, id) = claude_catalog(dir.path(), &noise_png(3000, 1500));
        let first = request(&catalog, 0, &id, "thumbnail", 0).unwrap();
        assert_eq!(first.media_type, "image/jpeg");
        let total = first.bytes as usize;
        assert!(total > meerkat_host::remote::attachments::CHUNK);
        std::fs::remove_file(&file).unwrap();
        let mut bytes = Vec::new();
        let mut offset = 0;
        loop {
            let reply = request(&catalog, 0, &id, "thumbnail", offset).unwrap();
            bytes.extend(&reply.data);
            offset = reply.next_offset as usize;
            if reply.complete {
                break;
            }
        }
        assert_eq!(bytes.len(), total);
        let decoded =
            image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1024, 512));
        assert_eq!((first.width, first.height), (1024, 512));
    }

    #[test]
    fn reading_one_image_caches_the_sessions_other_originals() {
        let dir = tempfile::tempdir().unwrap();
        let pngs = [
            noise_png(200, 150),
            noise_png(120, 90),
            noise_png(1600, 1200),
        ];
        let (catalog, file, ids) = claude_catalog_of(
            dir.path(),
            &pngs.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        );
        request(&catalog, 0, &ids[0], "thumbnail", 0).unwrap();
        // The rest come from what that one read cached: the session is not read again.
        std::fs::remove_file(&file).unwrap();
        for (id, png) in ids.iter().zip(&pngs).skip(1) {
            assert_eq!(&read_all(&catalog, id, "original").1, png);
        }
        let (thumbnail, _) = read_all(&catalog, &ids[2], "thumbnail");
        assert_eq!((thumbnail.width, thumbnail.height), (1024, 768));
    }

    #[test]
    fn small_image_thumbnail_is_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let png = noise_png(90, 60);
        let (catalog, _file, id) = claude_catalog(dir.path(), &png);
        let (first, bytes) = read_all(&catalog, &id, "thumbnail");
        assert_eq!(first.media_type, "image/png");
        assert_eq!(bytes, png);
    }

    #[test]
    fn original_variant_returns_exact_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let png = noise_png(400, 300);
        assert!(png.len() > meerkat_host::remote::attachments::CHUNK);
        let (catalog, _file, id) = claude_catalog(dir.path(), &png);
        let (first, bytes) = read_all(&catalog, &id, "original");
        assert_eq!(first.bytes, png.len() as u64);
        assert_eq!((first.width, first.height), (400, 300));
        assert_eq!(bytes, png);
        assert_eq!(
            request(&catalog, 0, &id, "original", png.len() + 1),
            Err("invalid")
        );
    }

    #[test]
    fn image_found_by_id_when_index_moved() {
        let dir = tempfile::tempdir().unwrap();
        let png = noise_png(20, 10);
        let (catalog, _file, id) = claude_catalog(dir.path(), &png);
        for index in [0, 5, 1000] {
            let reply = request(&catalog, index, &id, "original", 0).unwrap();
            assert_eq!(reply.image_id, id);
        }
    }

    #[test]
    fn missing_and_unavailable_images_have_their_codes() {
        let mut e = entry(Provider::Claude, "s");
        let mut message = Message::new(Role::User, "look".into());
        message.images = vec![Image::unavailable(b"broken")];
        let broken = message.images[0].id.clone();
        e.source = Source::Owned(Transcript {
            context_window: None,
            activity: Vec::new(),
            messages: vec![message.into()],
            warning: None,
            turns: Vec::new(),
            inflight: Default::default(),
            plan: Default::default(),
        });
        let catalog = Catalog::default();
        publish(&catalog, vec![e], false, None);
        assert_eq!(
            request(&catalog, 0, "nope", "original", 0),
            Err("image_not_found")
        );
        assert_eq!(
            request(&catalog, 0, &broken, "thumbnail", 0),
            Err("image_unavailable")
        );
        assert_eq!(
            request(&catalog, 0, &"x".repeat(17), "original", 0),
            Err("invalid")
        );
        let other = read_image(&catalog, PbProvider::Codex, 0, "a", "original", 0);
        assert_eq!(other, Err("not_found"));
        // A variant unset is invalid.
        let unset = pb::CatalogRequest {
            source_filter: None,
            kind: Some(pb::catalog_request::Kind::Image(pb::ImageRequest {
                provider: PbProvider::Claude as i32,
                session_id: "s".into(),
                image_id: broken.clone(),
                ..Default::default()
            })),
        };
        assert_eq!(ReadRequest::try_from(unset), Err("invalid"));
    }
}

#[test]
fn assistant_markdown_local_image_is_served_as_attachment() {
    use meerkat_host::agent_history::{Message, Role};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preview.png");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([20, 40, 60, 255]))
        .save(&path)
        .unwrap();
    let destination = path.display().to_string().replace('\\', "/");
    let message = Message::new(
        Role::Assistant,
        format!("效果\n\n![原型效果](<{destination}>)"),
    );
    assert_eq!(message.images.len(), 1);
    assert!(message.images[0].data.is_some());
    let item = meerkat_host::agent_history::codex_item_message(&serde_json::json!({
        "type": "agentMessage", "id": "reply", "text": message.text,
    }))
    .unwrap();
    assert_eq!(item.images.len(), 1);

    let code = Message::new(Role::Assistant, format!("`![示例](<{destination}>)`"));
    assert!(code.images.is_empty());
}
