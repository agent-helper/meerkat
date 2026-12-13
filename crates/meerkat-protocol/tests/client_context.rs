use meerkat_protocol::{
    v1 as pb,
    view::{ClientLocale, ClientOperation, ClientRequest, DeviceRole},
};
use prost::Message;

#[test]
fn connection_context_roundtrips_without_execution_epoch() {
    for operation in [
        ClientOperation::SetClientLocale(ClientLocale::Chinese),
        ClientOperation::SetClientLocale(ClientLocale::English),
        ClientOperation::SetClientPresence {
            list_open: true,
            notifications_open: false,
        },
        ClientOperation::SetClientPresence {
            list_open: false,
            notifications_open: true,
        },
        ClientOperation::SetClientPresence {
            list_open: false,
            notifications_open: false,
        },
        ClientOperation::SetClientPresence {
            list_open: true,
            notifications_open: true,
        },
    ] {
        assert!(!operation.requires_epoch());
        assert_eq!(operation.required_role(), DeviceRole::Controller);
        let request = ClientRequest {
            id: "context-1".into(),
            epoch: None,
            operation,
        };
        let bytes = pb::DesktopRequest::from(request.clone()).encode_to_vec();
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::decode(bytes.as_slice()).unwrap()).unwrap(),
            request
        );
    }
}

#[test]
fn locale_rejects_unspecified_and_unknown_instead_of_changing_language() {
    for locale in [0, 3, -1, i32::MAX] {
        let request = pb::DesktopRequest {
            id: "locale-1".into(),
            epoch: None,
            operation: Some(pb::desktop_request::Operation::SetLocale(
                pb::DesktopSetLocale { locale },
            )),
        };
        assert!(ClientRequest::try_from(request).is_err());
    }
}
