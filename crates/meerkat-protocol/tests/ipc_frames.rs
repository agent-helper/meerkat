#![cfg(feature = "ipc")]

use meerkat_protocol::ipc::{IpcError, read_frame, write_frame};
use tokio::io::AsyncWriteExt;

#[tokio::test]
async fn reads_exactly_one_frame_from_coalesced_stream() {
    // Hand-encoded Frame(body="x"), followed by Frame(body="yz").
    let mut stream = &[0, 0, 0, 3, 0x12, 1, b'x', 0, 0, 0, 4, 0x12, 2, b'y', b'z'][..];
    assert_eq!(read_frame(&mut stream).await.unwrap(), [0x12, 1, b'x']);
    assert_eq!(
        read_frame(&mut stream).await.unwrap(),
        [0x12, 2, b'y', b'z']
    );
    assert!(stream.is_empty());
}

#[tokio::test]
async fn accepts_headers_and_payloads_split_into_individual_bytes() {
    let (mut writer, mut reader) = tokio::io::duplex(1);
    let sending = tokio::spawn(async move {
        for byte in [0, 0, 0, 3, 0x12, 1, b'x'] {
            writer.write_all(&[byte]).await.unwrap();
        }
    });
    assert_eq!(read_frame(&mut reader).await.unwrap(), [0x12, 1, b'x']);
    sending.await.unwrap();
}

#[tokio::test]
async fn refuses_empty_and_oversized_lengths_before_reading_body() {
    for header in [[0, 0, 0, 0], [8, 0, 0, 1], [255, 255, 255, 255]] {
        let mut stream = header.as_slice();
        assert!(matches!(
            read_frame(&mut stream).await,
            Err(IpcError::InvalidLength(_))
        ));
    }
}

#[tokio::test]
async fn maximum_legal_length_is_accepted_without_waiting_for_a_complete_body() {
    // 128 MiB is legal. With no body this must be truncation, not an invalid length.
    // Only the header is supplied, so the test never allocates a huge payload.
    let mut stream = &[8, 0, 0, 0][..];
    let Err(IpcError::Io(error)) = read_frame(&mut stream).await else {
        panic!("legal maximum must reach body reading");
    };
    assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
}

#[tokio::test]
async fn reports_truncated_header_and_body_as_unexpected_eof() {
    for bytes in [&[0, 0][..], &[0, 0, 0, 3, 0x12][..]] {
        let mut stream = bytes;
        let Err(IpcError::Io(error)) = read_frame(&mut stream).await else {
            panic!("truncated frame must fail with an I/O error");
        };
        assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
    }
}

#[tokio::test]
async fn writes_big_endian_length_without_altering_protobuf_bytes() {
    let mut stream = Vec::new();
    write_frame(&mut stream, &[0x12, 1, b'x']).await.unwrap();
    assert_eq!(stream, [0, 0, 0, 3, 0x12, 1, b'x']);
}

#[tokio::test]
async fn refuses_empty_output_without_writing_a_header() {
    let mut stream = Vec::new();
    assert!(matches!(
        write_frame(&mut stream, &[]).await,
        Err(IpcError::InvalidLength(0))
    ));
    assert!(stream.is_empty());
}

#[tokio::test]
async fn framing_does_not_bypass_common_compression_validation() {
    // Frame(compression=DEFLATE), encoded without body.
    let mut stream = &[0, 0, 0, 2, 8, 1][..];
    let frame = read_frame(&mut stream).await.unwrap();
    assert!(matches!(
        meerkat_protocol::decode_frame(&frame),
        Err(meerkat_protocol::FrameError::Compression)
    ));
}
