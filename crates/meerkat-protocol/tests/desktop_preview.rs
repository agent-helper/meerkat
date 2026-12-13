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
fn preview(content: FilePreviewContent) -> FilePreview {
    FilePreview {
        context: ResourceContext {
            identity: identity(),
            session: address(),
        },
        path: "/Host 用户/工程/README.md".into(),
        lines: Some(PreviewLines { start: 3, end: 7 }),
        content,
    }
}
fn text() -> PreviewText {
    PreviewText {
        text: "# 全文\n\nhello\n".into(),
        language: "markdown".into(),
        format: PreviewTextFormat::Markdown,
        truncated: false,
        large_markdown: false,
    }
}
#[test]
fn file_preview_is_a_session_scoped_read_with_host_resolved_path() {
    let request = ClientRequest {
        id: "preview-1".into(),
        epoch: None,
        operation: ClientOperation::ReadFilePreview {
            session: address(),
            target: "../README.md:3-7".into(),
        },
    };
    assert!(!request.operation.requires_epoch());
    assert_eq!(request.operation.required_role(), DeviceRole::Controller);
    assert_eq!(
        ClientRequest::try_from(pb::DesktopRequest::from(request.clone())).unwrap(),
        request
    );
}
#[test]
fn preview_preserves_text_format_line_range_and_nontext_states() {
    for content in [
        FilePreviewContent::Text(text()),
        FilePreviewContent::Unavailable(PreviewUnavailable::Directory),
        FilePreviewContent::Unavailable(PreviewUnavailable::Binary),
        FilePreviewContent::Unavailable(PreviewUnavailable::Missing),
        FilePreviewContent::Unavailable(PreviewUnavailable::Unknown(999)),
        FilePreviewContent::Failed(OperationFailure {
            code: "file_read_failed".into(),
            message: "权限不足".into(),
        }),
        FilePreviewContent::Image(ImageReference {
            id: "host-image-1".into(),
            metadata: Some(ImageMetadata {
                media_type: "image/png".into(),
                bytes: 2,
                width: 1,
                height: 1,
            }),
        }),
    ] {
        let value = preview(content);
        let bytes = pb::DesktopFilePreview::from(value.clone()).encode_to_vec();
        assert_eq!(
            FilePreview::try_from(pb::DesktopFilePreview::decode(bytes.as_slice()).unwrap())
                .unwrap(),
            value
        );
    }
}
#[test]
fn large_markdown_and_truncated_source_are_not_rendered_as_complete_markdown() {
    for (truncated, large_markdown) in [(true, false), (false, true)] {
        let mut source = text();
        source.format = PreviewTextFormat::Source;
        source.truncated = truncated;
        source.large_markdown = large_markdown;
        let value = preview(FilePreviewContent::Text(source.clone()));
        assert_eq!(
            FilePreview::try_from(pb::DesktopFilePreview::from(value.clone())).unwrap(),
            value
        );
        source.format = PreviewTextFormat::Markdown;
        assert!(
            FilePreview::try_from(pb::DesktopFilePreview::from(preview(
                FilePreviewContent::Text(source)
            )))
            .is_err()
        );
    }
}
#[test]
fn preview_rejects_unbounded_text_invalid_ranges_and_missing_content_or_context() {
    let mut source = text();
    source.text = "x".repeat(MAX_PREVIEW_TEXT_BYTES + 1);
    assert!(
        FilePreview::try_from(pb::DesktopFilePreview::from(preview(
            FilePreviewContent::Text(source)
        )))
        .is_err()
    );
    for (start, end) in [(0, 1), (4, 3)] {
        let mut wire = pb::DesktopFilePreview::from(preview(FilePreviewContent::Text(text())));
        wire.lines = Some(pb::DesktopPreviewLines { start, end });
        assert!(FilePreview::try_from(wire).is_err());
    }
    let mut wire = pb::DesktopFilePreview::from(preview(FilePreviewContent::Text(text())));
    wire.content = None;
    assert!(FilePreview::try_from(wire).is_err());
    let mut wire = pb::DesktopFilePreview::from(preview(FilePreviewContent::Text(text())));
    wire.identity = None;
    assert!(FilePreview::try_from(wire).is_err());
}
#[test]
fn empty_text_is_valid_but_empty_preview_target_is_not() {
    let mut source = text();
    source.text.clear();
    let value = preview(FilePreviewContent::Text(source));
    assert_eq!(
        FilePreview::try_from(pb::DesktopFilePreview::from(value.clone())).unwrap(),
        value
    );
    let request = ClientRequest {
        id: "read-1".into(),
        epoch: None,
        operation: ClientOperation::ReadFilePreview {
            session: address(),
            target: "".into(),
        },
    };
    assert!(ClientRequest::try_from(pb::DesktopRequest::from(request)).is_err());
}

#[test]
fn markdown_rendering_remains_bounded_even_when_source_preview_fits() {
    let mut source = text();
    source.text = "x".repeat(128 * 1024 + 1);
    assert!(
        FilePreview::try_from(pb::DesktopFilePreview::from(preview(
            FilePreviewContent::Text(source.clone())
        )))
        .is_err()
    );
    source.format = PreviewTextFormat::Source;
    source.large_markdown = true;
    let value = preview(FilePreviewContent::Text(source));
    assert_eq!(
        FilePreview::try_from(pb::DesktopFilePreview::from(value.clone())).unwrap(),
        value
    );
}

#[test]
fn source_preview_preserves_maximum_lossy_utf8_expansion_without_silent_clipping() {
    let mut source = text();
    source.format = PreviewTextFormat::Source;
    source.language.clear();
    source.text = "�".repeat(1024 * 1024);
    let value = preview(FilePreviewContent::Text(source));
    assert_eq!(
        FilePreview::try_from(pb::DesktopFilePreview::from(value.clone())).unwrap(),
        value
    );
    assert_eq!(i32::from(PreviewTextFormat::Unknown(2)), 0);
    assert_eq!(i32::from(PreviewUnavailable::Unknown(3)), 0);
}
