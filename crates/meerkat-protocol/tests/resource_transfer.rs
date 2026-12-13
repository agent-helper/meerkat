use meerkat_protocol::{v1 as pb, view::AttachmentOperation};
use prost::Message;

#[test]
fn explicit_begin_is_supported_without_accepting_empty_put() {
    // DesktopAttachmentRequest.begin=4; metadata uses the stable Put metadata tags.
    let metadata = pb::attachment_request::Put {
        upload_id: "upload".into(),
        media_type: "image/png".into(),
        bytes: 123,
        sha256: "a".repeat(64),
        offset: 0,
        chunk: vec![],
    };
    let body = metadata.encode_to_vec();
    assert!(body.len() < 128);
    let mut wire = vec![0x22, body.len() as u8];
    wire.extend(body);
    let begin = pb::DesktopAttachmentRequest::decode(wire.as_slice()).unwrap();
    assert!(
        AttachmentOperation::try_from(begin).is_ok(),
        "explicit Begin metadata must initialize staging"
    );
    let put = pb::DesktopAttachmentRequest {
        operation: Some(pb::desktop_attachment_request::Operation::Put(metadata)),
    };
    assert!(
        AttachmentOperation::try_from(put).is_err(),
        "empty Put remains invalid"
    );
}

#[test]
fn borrowed_frame_body_is_inside_the_original_allocation() {
    let message = pb::ClientMessage {
        kind: Some(pb::client_message::Kind::ServiceHello(pb::ServiceHello {
            request_id: "hello".into(),
            protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
            profile: 1,
        })),
    };
    let bytes = meerkat_protocol::encode_frame(&message);
    let body = meerkat_protocol::decode_frame_ref(&bytes).unwrap();
    assert!(body.as_ptr() >= bytes.as_ptr());
    assert!(body.as_ptr_range().end <= bytes.as_ptr_range().end);
    assert_eq!(pb::ClientMessage::decode(body).unwrap(), message);
    let canonical = pb::Frame {
        compression: 0,
        body: message.encode_to_vec(),
    }
    .encode_to_vec();
    assert_eq!(bytes, canonical);
}

#[test]
fn fresh_begin_result_round_trips_but_completed_photo_must_match() {
    use meerkat_protocol::view::AttachmentUploadResult;
    let fresh = pb::DesktopAttachmentUploadResult {
        attachment_id: "fresh".into(),
        next_offset: 0,
        photo: None,
    };
    let result =
        AttachmentUploadResult::try_from(fresh.clone()).expect("fresh Begin succeeds at zero");
    assert_eq!(pb::DesktopAttachmentUploadResult::from(result), fresh);
    let photo = pb::Photo {
        id: "fresh".into(),
        media_type: "image/png".into(),
        bytes: 1,
        sha256: "a".repeat(64),
        width: 1,
        height: 1,
    };
    assert!(
        AttachmentUploadResult::try_from(pb::DesktopAttachmentUploadResult {
            attachment_id: "fresh".into(),
            next_offset: 0,
            photo: Some(photo.clone())
        })
        .is_err()
    );
    assert!(
        AttachmentUploadResult::try_from(pb::DesktopAttachmentUploadResult {
            attachment_id: "different".into(),
            next_offset: 1,
            photo: Some(photo)
        })
        .is_err()
    );
}
