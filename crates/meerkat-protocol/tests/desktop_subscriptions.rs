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
fn session() -> SessionAddress {
    SessionAddress::new(Provider::Codex, "session-1").unwrap()
}
fn keys() -> Vec<ResourceKey> {
    vec![
        ResourceKey::Global(GlobalResource::History),
        ResourceKey::Session {
            session: session(),
            resource: SessionResource::Conversation,
        },
        ResourceKey::Models(Provider::Claude),
        ResourceKey::DeferredFork("intent-1".into()),
    ]
}
#[test]
fn subscriptions_roundtrip_scopes_and_resume_cursor_without_execution_epoch() {
    let request = ClientRequest {
        id: "request-1".into(),
        epoch: None,
        operation: ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
            source_filter: Default::default(),
            subscription_id: "view-1".into(),
            resources: keys(),
            after: Some(PublicationCursor {
                epoch: Epoch::new("run-1").unwrap(),
                revision: 21,
            }),
        }),
    };
    assert!(!request.operation.requires_epoch());
    assert_eq!(request.operation.required_role(), DeviceRole::Controller);
    let bytes = pb::DesktopRequest::from(request.clone()).encode_to_vec();
    assert_eq!(
        ClientRequest::try_from(pb::DesktopRequest::decode(bytes.as_slice()).unwrap()).unwrap(),
        request
    );
    let request = ClientRequest {
        id: "leave-1".into(),
        epoch: None,
        operation: ClientOperation::Subscriptions(SubscriptionOperation::Unsubscribe {
            subscription_id: "view-1".into(),
        }),
    };
    assert_eq!(
        ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
        request
    );
}
#[test]
fn management_subscriptions_require_owner_and_never_elevate_via_profile() {
    for key in [
        ResourceKey::Global(GlobalResource::Runtimes),
        ResourceKey::Global(GlobalResource::Integrations),
        ResourceKey::Global(GlobalResource::Remote),
        ResourceKey::Global(GlobalResource::Devices),
        ResourceKey::Pairing("pair-1".into()),
    ] {
        let operation = ClientOperation::Subscriptions(SubscriptionOperation::Subscribe {
            source_filter: Default::default(),
            subscription_id: "management-1".into(),
            resources: vec![key],
            after: None,
        });
        assert_eq!(operation.required_role(), DeviceRole::Owner);
    }
}
#[test]
fn subscriptions_reject_unbounded_duplicate_and_unknown_resource_requests() {
    for resources in [
        vec![],
        vec![keys()[0].clone(); 2],
        (0..65)
            .map(|i| ResourceKey::DeferredFork(format!("intent-{i}")))
            .collect(),
    ] {
        let value = SubscriptionOperation::Subscribe {
            source_filter: Default::default(),
            subscription_id: "view-1".into(),
            resources,
            after: None,
        };
        assert!(
            SubscriptionOperation::try_from(pb::DesktopSubscriptionRequest::from(value)).is_err()
        );
    }
    assert!(
        ResourceKey::try_from(pb::DesktopResourceKey {
            kind: Some(pb::desktop_resource_key::Kind::Global(999))
        })
        .is_err()
    );
}
#[test]
fn change_sets_preserve_stream_chain_and_independent_resource_revisions() {
    let value = ResourceChanges {
        identity: identity(),
        subscription_id: "view-1".into(),
        from_revision: 21,
        to_revision: 28,
        changes: vec![
            ResourceChange {
                key: keys()[0].clone(),
                revision: 4,
            },
            ResourceChange {
                key: keys()[1].clone(),
                revision: 100,
            },
        ],
    };
    let bytes = pb::DesktopResourceChanges::from(value.clone()).encode_to_vec();
    assert_eq!(
        ResourceChanges::try_from(pb::DesktopResourceChanges::decode(bytes.as_slice()).unwrap())
            .unwrap(),
        value
    );
    for (from, to) in [(21, 21), (22, 21)] {
        let mut wire = pb::DesktopResourceChanges::from(value.clone());
        wire.from_revision = from;
        wire.to_revision = to;
        assert!(ResourceChanges::try_from(wire).is_err());
    }
    let mut wire = pb::DesktopResourceChanges::from(value.clone());
    wire.changes.clear();
    assert!(ResourceChanges::try_from(wire).is_err());
    let mut wire = pb::DesktopResourceChanges::from(value);
    wire.changes.push(wire.changes[0].clone());
    assert!(ResourceChanges::try_from(wire).is_err());
}
#[test]
fn resync_is_explicit_and_retains_epoch_and_reason_after_gap_or_slow_reader() {
    let value = SubscriptionInvalidated {
        identity: identity(),
        subscription_id: "view-1".into(),
        revision: 99,
        reason: "slow_consumer".into(),
    };
    assert_eq!(
        SubscriptionInvalidated::try_from(pb::DesktopSubscriptionInvalidated::from(value.clone()))
            .unwrap(),
        value
    );
    let value = SubscriptionReady {
        identity: identity(),
        subscription_id: "view-1".into(),
        revision: 21,
    };
    assert_eq!(
        SubscriptionReady::try_from(pb::DesktopSubscriptionReady::from(value.clone())).unwrap(),
        value
    );
}

#[test]
fn change_sets_enforce_byte_budget_and_resource_count_before_claiming_sync() {
    let value = ResourceChanges {
        identity: identity(),
        subscription_id: "view-1".into(),
        from_revision: 0,
        to_revision: 1,
        changes: (0..65)
            .map(|i| ResourceChange {
                key: ResourceKey::DeferredFork(format!("intent-{i}")),
                revision: 1,
            })
            .collect(),
    };
    assert!(ResourceChanges::try_from(pb::DesktopResourceChanges::from(value)).is_err());
    let mut wire = pb::DesktopResourceChanges {
        identity: Some(identity().into()),
        subscription_id: "view-1".into(),
        from_revision: 0,
        to_revision: 1,
        changes: vec![pb::DesktopResourceChange {
            key: Some(pb::DesktopResourceKey {
                kind: Some(pb::desktop_resource_key::Kind::DeferredFork(
                    "x".repeat(65536),
                )),
            }),
            revision: 1,
        }],
    };
    assert!(ResourceChanges::try_from(wire.clone()).is_err());
    wire.changes[0].key = None;
    assert!(ResourceChanges::try_from(wire).is_err());
}

#[test]
fn resumed_subscription_cannot_omit_the_epoch_of_its_publication_cursor() {
    let wire = pb::DesktopSubscriptionRequest {
        operation: Some(pb::desktop_subscription_request::Operation::Subscribe(
            pb::DesktopSubscribe {
                source_filter: None,
                subscription_id: "view-1".into(),
                resources: keys().into_iter().map(Into::into).collect(),
                after: Some(pb::DesktopPublicationCursor {
                    epoch: "".into(),
                    revision: 21,
                }),
            },
        )),
    };
    assert!(SubscriptionOperation::try_from(wire).is_err());
}
