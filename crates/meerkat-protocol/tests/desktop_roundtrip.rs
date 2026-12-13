use meerkat_protocol::{
    v1 as pb,
    view::{DesktopSnapshot, Epoch, HostId, HostIdentity, ProtocolRevision},
};
use prost::Message;

fn fixture() -> pb::DesktopSnapshot {
    pb::DesktopSnapshot {
        identity: Some(pb::HostIdentity::from(HostIdentity {
            host_id: HostId::new("host-a").unwrap(),
            epoch: Epoch::new("boot-1").unwrap(),
            protocol_revision: ProtocolRevision::CURRENT,
            service_version: "0.1.0".into(),
            process_id: None,
            os_name: None,
            os_version: None,
            config_dir: None,
        })),
        revision: 42,
        projects: vec![pb::DesktopProject {
            id: "project-1".into(),
            name: "项目".into(),
            path: "/srv/project".into(),
            git: true,
            availability: pb::ProjectAvailability::Missing as i32,
            error: None,
        }],
        sessions: vec![pb::DesktopSessionSummary {
            presentation: None,
            source: Some(pb::SessionSourceInfo {
                category: pb::SessionSourceCategory::Official as i32,
                raw_value: "Codex Desktop".into(),
                display_name: "Codex Desktop".into(),
            }),
            address: Some(pb::SessionAddress {
                provider: pb::Provider::Codex as i32,
                session_id: "host-session-1".into(),
            }),
            native_id: Some("native-turn-session".into()),
            title: "当前会话".into(),
            cwd: "/srv/project".into(),
            project_id: Some("project-1".into()),
            updated_ms: 1234,
            state: Some(pb::DesktopSessionState {
                running: true,
                waiting_approval: true,
                waiting_input: false,
                read_only: false,
                closing: false,
                archived: false,
                unread: true,
                running_since_ms: Some(1000),
                waiting_since_ms: Some(1200),
                background: true,
            }),
            capabilities: Some(pb::DesktopSessionCapabilities {
                send: false,
                steer: true,
                enqueue: true,
                interrupt: true,
                approve: true,
                answer: false,
                fork: false,
                join: false,
                resume: false,
            }),
            error: Some(pb::Failure {
                code: "provider_pending".into(),
                message: "wait\nfor approval".into(),
            }),
        }],
        attention: vec![pb::DesktopAttention {
            id: "attention-1".into(),
            session: Some(pb::SessionAddress {
                provider: pb::Provider::Codex as i32,
                session_id: "host-session-1".into(),
            }),
            kind: pb::DesktopAttentionKind::Approval as i32,
            message: "需要批准".into(),
        }],
        settings: Some(pb::HostSettingsSnapshot {
            revision: 7,
            effective: Some(pb::HostSettings {
                default_provider: pb::Provider::Claude as i32,
                ..Default::default()
            }),
            pending: None,
            error: Some(pb::Failure {
                code: "save_failed".into(),
                message: "disk full".into(),
            }),
        }),
        next_cursor: Some("page-2".into()),
        history_groups: Vec::new(),
        history_has_more: false,
    }
}

#[test]
fn desktop_snapshot_preserves_session_identity_state_errors_and_pagination() {
    let original = fixture();
    let body = meerkat_protocol::decode_frame(&meerkat_protocol::encode_frame(&original)).unwrap();
    let snapshot =
        DesktopSnapshot::try_from(pb::DesktopSnapshot::decode(body.as_slice()).unwrap()).unwrap();
    assert_eq!(snapshot.identity.host_id.as_str(), "host-a");
    assert_eq!(snapshot.revision, 42);
    assert_eq!(
        snapshot.sessions[0].native_id.as_deref(),
        Some("native-turn-session")
    );
    assert!(snapshot.sessions[0].state.waiting_approval);
    assert_eq!(
        snapshot.sessions[0].error.as_ref().unwrap().message,
        "wait\nfor approval"
    );
    assert_eq!(snapshot.next_cursor.as_deref(), Some("page-2"));
    assert_eq!(pb::DesktopSnapshot::from(snapshot), original);
}

#[test]
fn duplicate_session_addresses_do_not_overwrite_client_state() {
    let mut snapshot = fixture();
    snapshot.sessions.push(snapshot.sessions[0].clone());
    assert!(DesktopSnapshot::try_from(snapshot).is_err());
}

#[test]
fn missing_session_state_or_capabilities_are_not_inferred_as_idle_or_allowed() {
    for missing in ["state", "capabilities", "address"] {
        let mut snapshot = fixture();
        match missing {
            "state" => snapshot.sessions[0].state = None,
            "capabilities" => snapshot.sessions[0].capabilities = None,
            _ => snapshot.sessions[0].address = None,
        }
        assert!(DesktopSnapshot::try_from(snapshot).is_err());
    }
}

#[test]
fn oversized_session_page_is_refused() {
    let mut oversized = fixture();
    oversized.sessions = (0..201)
        .map(|index| {
            let mut session = oversized.sessions[0].clone();
            session.address.as_mut().unwrap().session_id = format!("s-{index}");
            session
        })
        .collect();
    assert!(DesktopSnapshot::try_from(oversized).is_err());
}

#[test]
fn read_only_write_capabilities_are_refused() {
    let enable: [fn(&mut pb::DesktopSessionCapabilities); 6] = [
        |c| c.send = true,
        |c| c.steer = true,
        |c| c.enqueue = true,
        |c| c.interrupt = true,
        |c| c.approve = true,
        |c| c.answer = true,
    ];
    for enable in enable {
        let mut snapshot = fixture();
        snapshot.sessions[0].state.as_mut().unwrap().read_only = true;
        let capabilities = snapshot.sessions[0].capabilities.as_mut().unwrap();
        *capabilities = pb::DesktopSessionCapabilities::default();
        enable(capabilities);
        assert!(DesktopSnapshot::try_from(snapshot).is_err());
    }
    let mut snapshot = fixture();
    snapshot.sessions[0].state.as_mut().unwrap().read_only = true;
    snapshot.sessions[0].capabilities = Some(pb::DesktopSessionCapabilities {
        fork: true,
        join: false,
        resume: false,
        ..Default::default()
    });
    assert!(
        DesktopSnapshot::try_from(snapshot).unwrap().sessions[0]
            .capabilities
            .fork
    );
}

#[test]
fn unknown_attention_kind_stays_generic_without_becoming_approval() {
    let mut snapshot = fixture();
    snapshot.attention[0].kind = 999;
    let decoded = DesktopSnapshot::try_from(snapshot).unwrap();
    assert!(matches!(
        decoded.attention[0].kind,
        meerkat_protocol::view::AttentionKind::Other(999)
    ));
}

#[test]
fn duplicate_projects_and_attention_ids_are_refused() {
    let mut snapshot = fixture();
    snapshot.projects.push(snapshot.projects[0].clone());
    assert!(DesktopSnapshot::try_from(snapshot).is_err());
    let mut snapshot = fixture();
    snapshot.attention.push(snapshot.attention[0].clone());
    assert!(DesktopSnapshot::try_from(snapshot).is_err());
}
