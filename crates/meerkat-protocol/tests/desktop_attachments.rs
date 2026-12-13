use meerkat_protocol::{v1 as pb, view::*};
fn upload() -> AttachmentOperation {
    AttachmentOperation::Put {
        upload_id: "upload-1".into(),
        media_type: "image/png".into(),
        bytes: 6,
        sha256: "a".repeat(64),
        offset: 3,
        chunk: vec![0, 1, 255],
    }
}
#[test]
fn attachment_operations_use_outer_epoch_and_preserve_raw_chunks() {
    for operation in [
        upload(),
        AttachmentOperation::Delete {
            attachment_id: "attachment-1".into(),
        },
        AttachmentOperation::ReadCapabilities,
    ] {
        let request = ClientRequest {
            id: "attachment-request-1".into(),
            epoch: if operation.requires_epoch() {
                Some(Epoch::new("run-1").unwrap())
            } else {
                None
            },
            operation: ClientOperation::Attachments(operation),
        };
        assert_eq!(request.operation.required_role(), DeviceRole::Controller);
        assert_eq!(
            ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
            request
        );
    }
}
#[test]
fn upload_rejects_malformed_digest_offset_overflow_and_oversized_chunks() {
    let wire = pb::DesktopAttachmentRequest::from(upload());
    for invalid in 0..6 {
        let mut wire = wire.clone();
        let Some(pb::desktop_attachment_request::Operation::Put(put)) = &mut wire.operation else {
            panic!()
        };
        match invalid {
            0 => put.sha256 = "A".repeat(64),
            1 => put.offset = u64::MAX,
            2 => put.chunk.clear(),
            3 => put.chunk = vec![0; 256 * 1024 + 1],
            4 => put.media_type = "image/svg+xml".into(),
            5 => put.bytes = 0,
            _ => unreachable!(),
        }
        assert!(AttachmentOperation::try_from(wire).is_err());
    }
}
#[test]
fn upload_reply_cannot_claim_complete_without_matching_photo_and_full_offset() {
    let value = AttachmentUploadResult {
        attachment_id: "photo-1".into(),
        next_offset: 6,
        photo: Some(UploadedPhoto {
            id: "photo-1".into(),
            media_type: "image/png".into(),
            bytes: 6,
            sha256: "a".repeat(64),
            width: 2,
            height: 3,
        }),
    };
    assert_eq!(
        AttachmentUploadResult::try_from(pb::DesktopAttachmentUploadResult::from(value.clone()))
            .unwrap(),
        value
    );
    let mut wire = pb::DesktopAttachmentUploadResult::from(value.clone());
    wire.next_offset = 5;
    assert!(AttachmentUploadResult::try_from(wire).is_err());
    let mut wire = pb::DesktopAttachmentUploadResult::from(value);
    wire.photo.as_mut().unwrap().id = "different".into();
    assert!(AttachmentUploadResult::try_from(wire).is_err());
}
#[test]
fn capabilities_preserve_every_host_limit_and_reject_unsafe_zero_bounds() {
    let value = AttachmentLimits {
        version: 1,
        media_types: vec!["image/png".into(), "image/jpeg".into()],
        max_image_bytes: 5 * 1024 * 1024,
        max_message_bytes: 5 * 1024 * 1024,
        max_count: 4,
        chunk_bytes: 256 * 1024,
        expires_after_seconds: 86400,
        max_dimension: 8192,
        max_pixels: 16000000,
    };
    assert_eq!(
        AttachmentLimits::try_from(pb::AttachmentCapabilities::from(value.clone())).unwrap(),
        value
    );
    let mut wire = pb::AttachmentCapabilities::from(value);
    wire.chunk_bytes = 0;
    assert!(AttachmentLimits::try_from(wire).is_err());
}
