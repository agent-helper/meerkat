use meerkat_protocol::{v1 as pb, view::*};
use prost::Message;
fn identity() -> HostIdentity {
    HostIdentity {
        host_id: HostId::new("host-1").unwrap(),
        epoch: Epoch::new("run-1").unwrap(),
        protocol_revision: ProtocolRevision::CURRENT,
        service_version: "0.1.0".into(),
        process_id: None,
        os_name: None,
        os_version: None,
        config_dir: None,
    }
}
fn address() -> SessionAddress {
    SessionAddress::new(Provider::Claude, "service-1").unwrap()
}
fn context() -> ResourceContext {
    ResourceContext {
        identity: identity(),
        session: address(),
    }
}
fn failure() -> OperationFailure {
    OperationFailure {
        code: "source_unavailable".into(),
        message: "源会话已不可访问".into(),
    }
}
fn intent() -> DeferredForkIntent {
    DeferredForkIntent {
        context: context(),
        id: "intent-1".into(),
        revision: 11,
        through: Some("native-reply-3".into()),
        state: DeferredForkState::Waiting,
        result_session: None,
        error: None,
    }
}
#[test]
fn deferred_fork_is_readiness_only_and_roundtrips_without_a_draft() {
    for state in [
        DeferredForkState::Waiting,
        DeferredForkState::Ready,
        DeferredForkState::Cancelled,
    ] {
        let mut value = intent();
        value.state = state;
        let bytes = pb::DesktopDeferredForkIntent::from(value.clone()).encode_to_vec();
        assert_eq!(
            DeferredForkIntent::try_from(
                pb::DesktopDeferredForkIntent::decode(bytes.as_slice()).unwrap()
            )
            .unwrap(),
            value
        );
    }
    let mut value = intent();
    value.state = DeferredForkState::Consumed;
    value.result_session = Some(SessionAddress::new(Provider::Claude, "fork-2").unwrap());
    assert_eq!(
        DeferredForkIntent::try_from(pb::DesktopDeferredForkIntent::from(value.clone())).unwrap(),
        value
    );
}
#[test]
fn deferred_fork_rejects_false_consumption_and_failure_without_reason() {
    for state in [DeferredForkState::Consumed, DeferredForkState::Failed] {
        let mut value = intent();
        value.state = state;
        assert!(DeferredForkIntent::try_from(pb::DesktopDeferredForkIntent::from(value)).is_err());
    }
    let mut value = intent();
    value.state = DeferredForkState::Failed;
    value.error = Some(failure());
    assert_eq!(
        DeferredForkIntent::try_from(pb::DesktopDeferredForkIntent::from(value.clone())).unwrap(),
        value
    );
    let mut value = intent();
    value.result_session = Some(address());
    assert!(DeferredForkIntent::try_from(pb::DesktopDeferredForkIntent::from(value)).is_err());
}
#[test]
fn deferred_and_attention_writes_require_epoch_and_revision() {
    for operation in [
        ObservationOperation::DeferFork {
            session: address(),
            through: None,
        },
        ObservationOperation::CancelDeferredFork {
            intent_id: "intent-1".into(),
            expected_revision: 11,
        },
        ObservationOperation::CommitDeferredFork {
            intent_id: "intent-1".into(),
            expected_revision: 11,
            input: SubmittedPrompt {
                text: "用户确认后才发送".into(),
                attachments: vec![],
            },
        },
        ObservationOperation::AcknowledgeAttention {
            source_filter: Default::default(),
            expected_revision: 32,
            ids: vec!["notice-1".into(), "notice-2".into()],
        },
    ] {
        let request = ClientRequest {
            id: "op-1".into(),
            epoch: Some(Epoch::new("run-1").unwrap()),
            operation: ClientOperation::Observe(operation),
        };
        assert!(request.operation.requires_epoch());
        assert_eq!(request.operation.required_role(), DeviceRole::Controller);
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
        let mut wire = pb::DesktopRequest::from(request);
        wire.epoch = None;
        assert!(ClientRequest::try_from(wire).is_err());
    }
}
#[test]
fn observation_reads_keep_request_ids_without_execution_epoch() {
    for operation in [
        ObservationOperation::ReadDeferredFork {
            intent_id: "intent-1".into(),
        },
        ObservationOperation::ReadHistoryStatus,
        ObservationOperation::RefreshHistory,
        ObservationOperation::ReadHistoryJob {
            job_id: "refresh-1".into(),
        },
        ObservationOperation::ReadAttention {
            source_filter: Default::default(),
            cursor: Some("page-2".into()),
            limit: 17,
            include_handled: true,
        },
    ] {
        let request = ClientRequest {
            id: "read-1".into(),
            epoch: None,
            operation: ClientOperation::Observe(operation),
        };
        assert!(!request.operation.requires_epoch());
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
    }
}
#[test]
fn attention_ack_requires_explicit_nonempty_unique_ids() {
    for ids in [
        vec![],
        vec!["".into()],
        vec!["same".into(), "same".into()],
        (0..201).map(|i| format!("id-{i}")).collect(),
    ] {
        let request = ClientRequest {
            id: "ack-1".into(),
            epoch: Some(Epoch::new("run-1").unwrap()),
            operation: ClientOperation::Observe(ObservationOperation::AcknowledgeAttention {
                source_filter: Default::default(),
                expected_revision: 1,
                ids,
            }),
        };
        assert!(ClientRequest::try_from(pb::DesktopRequest::from(request)).is_err());
    }
}
fn notice() -> AttentionNotice {
    AttentionNotice {
        id: "notice-1".into(),
        session: address(),
        kind: NoticeKind::Approval,
        agent: Some("claude-subagent-3".into()),
        summary: "需要批准".into(),
        cwd: "/Host 用户/项目".into(),
        location: NoticeLocation::WezTerm {
            pane: 42,
            window: Some(1),
            tab: Some(3),
        },
        at_ms: 1730000000123,
        handled: false,
    }
}
#[test]
fn attention_page_preserves_subagent_location_time_and_handled_state() {
    let value = AttentionPage {
        identity: identity(),
        revision: 32,
        notices: vec![notice()],
        next_cursor: Some("next-1".into()),
    };
    let bytes = pb::DesktopAttentionPage::from(value.clone()).encode_to_vec();
    assert_eq!(
        AttentionPage::try_from(pb::DesktopAttentionPage::decode(bytes.as_slice()).unwrap())
            .unwrap(),
        value
    );
    for location in [
        NoticeLocation::CodexApp,
        NoticeLocation::Meerkat,
        NoticeLocation::Terminal,
        NoticeLocation::Unknown(999),
        NoticeLocation::WezTerm {
            pane: 0,
            window: None,
            tab: None,
        },
    ] {
        let mut value = value.clone();
        value.notices[0].location = location;
        value.notices[0].handled = true;
        assert_eq!(
            AttentionPage::try_from(pb::DesktopAttentionPage::from(value.clone())).unwrap(),
            value
        );
    }
}
#[test]
fn attention_pagination_rejects_duplicate_empty_and_oversize_continuations() {
    for notices in [vec![], vec![notice(), notice()], vec![notice(); 201]] {
        let value = AttentionPage {
            identity: identity(),
            revision: 1,
            notices,
            next_cursor: Some("next".into()),
        };
        assert!(AttentionPage::try_from(pb::DesktopAttentionPage::from(value)).is_err());
    }
    for limit in [0, 201] {
        let request = ClientRequest {
            id: "read-1".into(),
            epoch: None,
            operation: ClientOperation::Observe(ObservationOperation::ReadAttention {
                source_filter: Default::default(),
                cursor: None,
                limit,
                include_handled: false,
            }),
        };
        assert!(ClientRequest::try_from(pb::DesktopRequest::from(request)).is_err());
    }
}
#[test]
fn history_status_distinguishes_loading_empty_refreshing_truncated_and_failed() {
    let value = HistoryStatus {
        marks_error: Some(failure()),
        identity: identity(),
        revision: 3,
        first_loading: true,
        refreshing: true,
        truncated: true,
        error: Some(failure()),
    };
    assert_eq!(
        HistoryStatus::try_from(pb::DesktopHistoryStatus::from(value.clone())).unwrap(),
        value
    );
    let value = HistoryRefreshJob {
        identity: identity(),
        id: "refresh-1".into(),
        revision: 4,
        state: ManagementJobState::Failed,
        error: Some(failure()),
    };
    assert_eq!(
        HistoryRefreshJob::try_from(pb::DesktopHistoryRefreshJob::from(value.clone())).unwrap(),
        value
    );
    let mut wire = pb::DesktopHistoryRefreshJob::from(value);
    wire.error = None;
    assert!(HistoryRefreshJob::try_from(wire).is_err());
}

#[test]
fn consumed_fork_cannot_reuse_source_identity_or_change_provider() {
    for target in [
        address(),
        SessionAddress::new(Provider::Codex, "fork-2").unwrap(),
    ] {
        let mut value = intent();
        value.state = DeferredForkState::Consumed;
        value.result_session = Some(target);
        assert!(DeferredForkIntent::try_from(pb::DesktopDeferredForkIntent::from(value)).is_err());
    }
    assert_eq!(i32::from(DeferredForkState::Unknown(4)), 0);
    assert_eq!(i32::from(NoticeKind::Unknown(1)), 0);
}
