//! Attachment streams belong to one authenticated connection generation.
use crate::{ClientError, PeerResources};
use meerkat_connectivity::{
    PeerStream, attachment,
    budget::{Accounted, BulkStreamPermit, ConnectionBudget, SendClass},
};
use meerkat_protocol::{
    v1::{self as pb, peer_attachment_frame::Body},
    view::{AttachmentUploadResult, ResourcePrepared},
};
use std::sync::Arc;
#[derive(Clone, Debug)]
pub enum PreparedAttachment {
    Ready {
        descriptor: Box<pb::DesktopResourcePrepared>,
        connection_id: [u8; 32],
        generation: u64,
    },
    Complete(AttachmentUploadResult),
}
pub struct AttachmentStream {
    stream: Arc<PeerStream>,
    connection: meerkat_connectivity::PeerConnection,
    grant: pb::PeerResourceGrant,
    budget: ConnectionBudget,
    _permit: BulkStreamPermit,
}
fn error(e: impl std::fmt::Display) -> ClientError {
    ClientError::Protocol(e.to_string())
}
impl PeerResources {
    pub async fn open_attachment(
        &self,
        descriptor: pb::DesktopResourcePrepared,
    ) -> Result<AttachmentStream, ClientError> {
        tokio::select! {
            _ = self.connection.closed() => Err(error("connection closed")),
            result = self.open_attachment_inner(descriptor) => result,
        }
    }
    async fn open_attachment_inner(
        &self,
        descriptor: pb::DesktopResourcePrepared,
    ) -> Result<AttachmentStream, ClientError> {
        let descriptor = ResourcePrepared::try_from(descriptor).map_err(error)?;
        let grant = descriptor.0.grant.unwrap();
        if self.connection.is_closed()
            || self
                .epoch
                .as_deref()
                .is_some_and(|epoch| epoch != grant.epoch)
        {
            return Err(error("stale resource grant"));
        }
        let permit = self.budget.acquire_bulk_stream().await.map_err(error)?;
        let stream = Arc::new(self.connection.open_bi().await.map_err(error)?);
        attachment::write(&stream, &self.budget, &attachment::preface(&grant))
            .await
            .map_err(error)?;
        Ok(AttachmentStream {
            stream,
            connection: self.connection.clone(),
            grant,
            budget: self.budget.clone(),
            _permit: permit,
        })
    }
}
impl AttachmentStream {
    pub fn cancel(&self) {
        self.stream.cancel();
    }
    pub fn grant(&self) -> &pb::PeerResourceGrant {
        &self.grant
    }
    pub async fn upload(self, bytes: &[u8]) -> Result<AttachmentUploadResult, ClientError> {
        tokio::select! { _ = self.connection.closed() => Err(error("connection closed")), result = self.upload_inner(bytes) => result }
    }
    async fn upload_inner(&self, bytes: &[u8]) -> Result<AttachmentUploadResult, ClientError> {
        if self.grant.direction != pb::PeerTransferDirection::Upload as i32
            || bytes.len() as u64 != self.grant.length
        {
            return Err(error("invalid upload range"));
        }
        let mut offset = self.grant.offset;
        for chunk in bytes.chunks(65536) {
            let permit = self
                .budget
                .acquire_send(SendClass::Bulk, chunk.len() as u32)
                .await
                .map_err(error)?;
            let frame = pb::PeerAttachmentFrame {
                body: Some(Body::Chunk(pb::PeerAttachmentChunk {
                    offset,
                    data: chunk.to_vec(),
                })),
            };
            attachment::write(&self.stream, &self.budget, &frame)
                .await
                .map_err(error)?;
            drop((frame, permit));
            offset += chunk.len() as u64;
            let frame = attachment::read::<pb::PeerAttachmentFrame>(&self.stream, &self.budget)
                .await
                .map_err(error)?;
            if !matches!(frame.value.body, Some(Body::Ack(ref ack)) if ack.next_offset == offset) {
                return Err(error("invalid upload acknowledgement"));
            }
        }
        self.stream.finish().await.map_err(error)?;
        let result = self.result().await?;
        let upload = result
            .upload
            .ok_or_else(|| error("missing upload result"))?;
        let upload = AttachmentUploadResult::try_from(upload).map_err(error)?;
        if upload.photo.is_none() || upload.next_offset != self.grant.total_bytes {
            return Err(error("incomplete upload"));
        }
        Ok(upload)
    }
    pub async fn download(self) -> Result<Accounted<Vec<u8>>, ClientError> {
        tokio::select! { _ = self.connection.closed() => Err(error("connection closed")), result = self.download_inner() => result }
    }
    async fn download_inner(&self) -> Result<Accounted<Vec<u8>>, ClientError> {
        if self.grant.direction != pb::PeerTransferDirection::Download as i32 {
            return Err(error("invalid download purpose"));
        }
        self.stream.finish().await.map_err(error)?;
        let permit = self
            .budget
            .try_snapshot(self.grant.length.try_into().map_err(error)?)
            .map_err(error)?;
        let mut bytes = Vec::with_capacity(self.grant.length as usize);
        let mut offset = self.grant.offset;
        while bytes.len() < self.grant.length as usize {
            let frame = attachment::read::<pb::PeerAttachmentFrame>(&self.stream, &self.budget)
                .await
                .map_err(error)?;
            let Some(Body::Chunk(chunk)) = frame.value.body else {
                return Err(error("truncated download"));
            };
            if chunk.offset != offset
                || chunk.data.is_empty()
                || chunk.data.len() > 65536
                || bytes.len() + chunk.data.len() > self.grant.length as usize
            {
                return Err(error("invalid download chunk"));
            }
            offset += chunk.data.len() as u64;
            bytes.extend_from_slice(&chunk.data);
        }
        self.result().await?;
        if ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref() != self.grant.sha256 {
            return Err(error("download checksum mismatch"));
        }
        Ok(Accounted::new(bytes, permit))
    }
    async fn result(&self) -> Result<pb::PeerAttachmentResult, ClientError> {
        let frame = attachment::read::<pb::PeerAttachmentFrame>(&self.stream, &self.budget)
            .await
            .map_err(error)?;
        let Some(Body::Result(result)) = frame.value.body else {
            return Err(error("missing terminal result"));
        };
        if result.total_bytes != self.grant.length || result.sha256 != self.grant.sha256 {
            return Err(error("invalid terminal result"));
        }
        if self.stream.read_some(&mut [0; 1]).await.map_err(error)? != 0 {
            return Err(error("trailing transfer data"));
        }
        Ok(result)
    }
}
