//! Attachment preparation and stream operations run on the existing Host owner.
use super::{ConnectionId, failure};
use crate::{host_core::HostCore, remote::peer::attachments::*};
use meerkat_connectivity::CancellationToken;
use meerkat_connectivity::budget::Accounted;
use meerkat_protocol::{
    v1 as pb,
    view::{
        AttachmentOperation, ClientOperation, ClientReplyPayload, Epoch, OperationAcknowledged,
        ResourcePrepared, ResourceTransfer,
    },
};
use ring::rand::{SecureRandom, SystemRandom};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn error(code: &'static str) -> ClientReplyPayload {
    failure(code, code)
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn digest(bytes: &[u8]) -> Vec<u8> {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .to_vec()
}
impl HostCore {
    fn cancel_pending_resources(&mut self, connection: ConnectionId) {
        let Some(state) = self.peer_resources.connections.get_mut(&connection) else {
            return;
        };
        let ids: Vec<_> = state
            .pending
            .iter()
            .filter(|(_, p)| p.cancelled || p.created.elapsed() >= GRANT_TTL)
            .map(|(id, p)| (id.clone(), p.created.elapsed() >= GRANT_TTL))
            .collect();
        for (id, _) in &ids {
            state.pending.remove(id);
        }
        for (id, expired) in ids {
            if let Some(reply) = self.deferred_reads.cancel_resource(connection, &id) {
                let _ = reply.send(self.reply(
                    id,
                    error(if expired {
                        "grant_expired"
                    } else {
                        "transfer_cancelled"
                    }),
                ));
            }
        }
    }
    pub(super) fn resource_image_limit(&self, connection: ConnectionId, id: &str) -> Option<usize> {
        self.peer_resources
            .connections
            .get(&connection)?
            .pending
            .get(id)
            .map(|p| p.reservation.bytes() as usize)
    }
    /// Success means continue through the existing authorized ReadImage handler. Other
    /// preparations are answered here, including memo hits and staging completion.
    pub(super) fn prepare_resource(
        &mut self,
        connection: ConnectionId,
        id: &str,
        epoch: Option<&Epoch>,
        operation: ResourceTransfer,
    ) -> Result<ClientOperation, ClientReplyPayload> {
        let scope = self.admitted(
            connection,
            epoch,
            &ClientOperation::ResourceTransfer(operation.clone()),
        )?;
        let principal = self.client(connection).unwrap().context.principal.clone();
        let state = self
            .peer_resources
            .connections
            .get_mut(&connection)
            .ok_or_else(|| error("unsupported"))?;
        state.principal = principal;
        state.cleanup();
        let request = match operation {
            ResourceTransfer::Cancel { transfer_id } => {
                state
                    .grants
                    .retain(|_, g| g.wire.transfer_id != transfer_id);
                for pending in state
                    .pending
                    .values_mut()
                    .filter(|p| p.request.transfer_id == transfer_id)
                {
                    pending.cancelled = true;
                }
                self.cancel_pending_resources(connection);
                return Err(ClientReplyPayload::Acknowledged(Box::new(
                    OperationAcknowledged { revision: None },
                )));
            }
            ResourceTransfer::Prepare(request) => *request,
        };
        meerkat_protocol::view::validate_prepare(&request).map_err(|_| error("invalid_request"))?;
        if let Some(memo) = state.memo.get(id) {
            return Err(if memo.request == request {
                memo.reply.clone()
            } else {
                error("id_conflict")
            });
        }
        if let Some(pending) = state.pending.get(id) {
            return Err(error(if pending.request == request {
                "transfer_pending"
            } else {
                "id_conflict"
            }));
        }
        if state
            .memo
            .values()
            .any(|m| m.request.transfer_id == request.transfer_id)
            || state
                .pending
                .values()
                .any(|m| m.request.transfer_id == request.transfer_id)
        {
            return Err(error("id_conflict"));
        }
        if state.grants.len() + state.pending.len() >= 32
            || state.memo.len() + state.pending.len() >= 64
        {
            return Err(error("resource_limit"));
        }
        match request.resource.as_ref().expect("validated") {
            pb::desktop_prepare_transfer::Resource::Image(image) => {
                let reservation = state
                    .context
                    .budget
                    .try_snapshot(crate::remote::attachments::MAX_IMAGE as u32)
                    .map_err(|_| error("resource_limit"))?;
                let operation = ClientOperation::ReadImage {
                    session: image
                        .session
                        .clone()
                        .unwrap()
                        .try_into()
                        .map_err(|_| error("invalid_request"))?,
                    image_id: image.image_id.clone(),
                };
                state.pending.insert(
                    id.into(),
                    Pending {
                        request,
                        reservation,
                        cancelled: false,
                        created: Instant::now(),
                    },
                );
                Ok(operation)
            }
            pb::desktop_prepare_transfer::Resource::Upload(upload) => {
                let upload = upload.clone();
                let result = self.attachment_operation(
                    &scope,
                    AttachmentOperation::Begin {
                        upload_id: upload.upload_id.clone(),
                        media_type: upload.media_type.clone(),
                        bytes: upload.total_bytes,
                        sha256: hex(&upload.sha256),
                    },
                );
                let ClientReplyPayload::AttachmentUpload(ref begun) = result else {
                    return Err(result);
                };
                if begun.photo.is_some() {
                    self.memo_resource(connection, id, request, result.clone());
                    return Err(result);
                }
                if request.offset > begun.next_offset {
                    return Err(error("invalid_offset"));
                }
                let resource_id = begun.attachment_id.clone();
                let total = upload.total_bytes;
                let sha256 = upload.sha256.clone();
                let mut resumed = request.clone();
                resumed.offset = begun.next_offset;
                resumed.length = total - begun.next_offset;
                let reply = self.issue_resource(
                    connection,
                    id,
                    resumed,
                    Resource::Upload(upload),
                    resource_id,
                    total,
                    sha256,
                    None,
                    None,
                );
                self.memo_resource(connection, id, request, reply.clone());
                Err(reply)
            }
        }
    }
    fn memo_resource(
        &mut self,
        connection: ConnectionId,
        id: &str,
        request: pb::DesktopPrepareTransfer,
        reply: ClientReplyPayload,
    ) {
        if let Some(state) = self.peer_resources.connections.get_mut(&connection) {
            state.memo.insert(
                id.into(),
                Memo {
                    request,
                    reply,
                    created: Instant::now(),
                },
            );
        }
    }
    pub(super) fn finish_resource(
        &mut self,
        connection: ConnectionId,
        id: &str,
        payload: ClientReplyPayload,
    ) -> ClientReplyPayload {
        let Some(pending) = self
            .peer_resources
            .connections
            .get_mut(&connection)
            .and_then(|s| s.pending.remove(id))
        else {
            return payload;
        };
        if pending.cancelled {
            return error("transfer_cancelled");
        }
        if pending.created.elapsed() >= GRANT_TTL {
            return error("grant_expired");
        }
        let operation = ClientOperation::ResourceTransfer(ResourceTransfer::Prepare(Box::new(
            pending.request.clone(),
        )));
        let epoch = Epoch::new(self.remote_control_epoch.clone()).unwrap();
        if let Err(refused) = self.admitted(connection, Some(&epoch), &operation) {
            return refused;
        }
        let ClientReplyPayload::Image(image) = payload else {
            return payload;
        };
        let total = image.data.len() as u64;
        if total > pending.reservation.bytes() as u64
            || pending
                .request
                .offset
                .checked_add(pending.request.length)
                .is_none_or(|end| end > total)
        {
            return error("invalid_range");
        }
        let start = pending.request.offset as usize;
        let end = start + pending.request.length as usize;
        let hash = digest(&image.data[start..end]);
        let resource_id = crate::remote::protocol::random_token(24);
        self.issue_resource(
            connection,
            id,
            pending.request,
            Resource::Download(Accounted::new(image.data, pending.reservation)),
            resource_id,
            total,
            hash,
            Some(image.context.session.into()),
            Some(image.image.into()),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn issue_resource(
        &mut self,
        connection: ConnectionId,
        id: &str,
        request: pb::DesktopPrepareTransfer,
        resource: Resource,
        resource_id: String,
        total_bytes: u64,
        sha256: Vec<u8>,
        session: Option<pb::SessionAddress>,
        image: Option<pb::ImageRef>,
    ) -> ClientReplyPayload {
        let mut token = vec![0; 32];
        if SystemRandom::new().fill(&mut token).is_err() {
            return error("internal");
        }
        let direction = match resource {
            Resource::Upload(_) => pb::PeerTransferDirection::Upload,
            Resource::Download(_) => pb::PeerTransferDirection::Download,
        };
        let epoch = Epoch::new(self.remote_control_epoch.clone()).unwrap();
        let wire = pb::PeerResourceGrant {
            grant: token.clone(),
            transfer_id: request.transfer_id.clone(),
            resource_id,
            offset: request.offset,
            length: request.length,
            expires_unix_ms: (SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                + GRANT_TTL)
                .as_millis() as u64,
            request_id: id.into(),
            epoch: epoch.as_str().into(),
            direction: direction as i32,
            sha256,
            total_bytes,
        };
        let Some(state) = self.peer_resources.connections.get_mut(&connection) else {
            return error("connection_closed");
        };
        state.grants.insert(
            token,
            Grant {
                wire: wire.clone(),
                network_id: state.context.network_id,
                principal: state.principal.clone(),
                epoch,
                resource,
                next: request.offset,
                claimed: false,
                created: Instant::now(),
                cancelled: CancellationToken::new(),
            },
        );
        let reply = ClientReplyPayload::ResourcePrepared(Box::new(ResourcePrepared(
            pb::DesktopResourcePrepared {
                grant: Some(wire),
                session,
                image,
            },
        )));
        self.memo_resource(connection, id, request, reply.clone());
        reply
    }
    pub(crate) fn resource_command(
        &mut self,
        connection: ConnectionId,
        command: ResourceCommand,
    ) -> ResourceResult {
        let principal = self
            .client(connection)
            .ok_or("connection_closed")?
            .context
            .principal
            .clone();
        if let ResourceCommand::Attach(context) = command {
            if self.peer_resources.connections.contains_key(&connection) {
                return Err("already_attached");
            }
            self.peer_resources.connections.insert(
                connection,
                ConnectionResources {
                    context,
                    principal,
                    grants: Default::default(),
                    memo: Default::default(),
                    pending: Default::default(),
                },
            );
            return Ok(ResourceReply::Ready);
        }
        if matches!(command, ResourceCommand::Sweep) {
            self.peer_resources
                .connections
                .get_mut(&connection)
                .ok_or("unsupported")?
                .cleanup();
            self.cancel_pending_resources(connection);
            return Ok(ResourceReply::Ready);
        }
        let epoch = Epoch::new(self.remote_control_epoch.clone()).unwrap();
        self.admitted(
            connection,
            Some(&epoch),
            &ClientOperation::Attachments(AttachmentOperation::ReadCapabilities),
        )
        .map_err(|_| "forbidden")?;
        let state = self
            .peer_resources
            .connections
            .get_mut(&connection)
            .ok_or("unsupported")?;
        let token = match &command {
            ResourceCommand::Claim(p) => &p.grant,
            ResourceCommand::Upload { token, .. }
            | ResourceCommand::Read { token, .. }
            | ResourceCommand::CheckComplete { token }
            | ResourceCommand::Finish { token }
            | ResourceCommand::Cancel { token } => token,
            ResourceCommand::Attach(_) | ResourceCommand::Sweep => unreachable!(),
        };
        let grant = state.grants.get_mut(token).ok_or("invalid_grant")?;
        if grant.created.elapsed() >= GRANT_TTL {
            state.grants.remove(token);
            return Err("grant_expired");
        }
        if grant.principal != principal
            || grant.epoch != epoch
            || grant.network_id != state.context.network_id
        {
            state.grants.remove(token);
            return Err("forbidden");
        }
        match command {
            ResourceCommand::Claim(p) => {
                if p.version != meerkat_protocol::connectivity::VERSION
                    || p.kind != pb::PeerStreamKind::Attachment as i32
                    || p.transfer_id != grant.wire.transfer_id
                    || p.resource_id != grant.wire.resource_id
                    || p.offset != grant.wire.offset
                    || p.length != grant.wire.length
                    || p.direction != grant.wire.direction
                    || p.epoch != grant.wire.epoch
                {
                    return Err("invalid_grant");
                }
                if grant.claimed {
                    return Err("already_used");
                }
                grant.claimed = true;
                Ok(ResourceReply::Claimed {
                    grant: grant.wire.clone(),
                    cancelled: grant.cancelled.clone(),
                })
            }
            ResourceCommand::Upload {
                token: _,
                offset,
                bytes,
            } => {
                if !grant.claimed
                    || offset != grant.next
                    || bytes.value.is_empty()
                    || bytes.value.len() > 65536
                    || offset
                        .checked_add(bytes.value.len() as u64)
                        .is_none_or(|end| end > grant.wire.offset + grant.wire.length)
                {
                    return Err("invalid_range");
                }
                let Resource::Upload(upload) = &grant.resource else {
                    return Err("invalid_purpose");
                };
                let request = crate::remote::attachments::Request::Put {
                    upload_id: upload.upload_id.clone(),
                    media_type: upload.media_type.clone(),
                    bytes: upload.total_bytes as usize,
                    sha256: hex(&upload.sha256),
                    offset: offset as usize,
                    chunk: bytes.value,
                };
                let result = self
                    .remote_attachments
                    .request(&principal.scope(), &request)?;
                let Some(pb::attachment_result::Kind::Put(put)) = result.kind else {
                    return Err("internal");
                };
                grant.next = put.next_offset;
                Ok(ResourceReply::Upload(pb::DesktopAttachmentUploadResult {
                    attachment_id: put.attachment_id,
                    next_offset: put.next_offset,
                    photo: put.attachment,
                }))
            }
            ResourceCommand::Read {
                offset,
                count,
                permit,
                ..
            } => {
                if !grant.claimed
                    || offset != grant.next
                    || count == 0
                    || count > 65536
                    || count > permit.bytes()
                    || offset
                        .checked_add(count as u64)
                        .is_none_or(|end| end > grant.wire.offset + grant.wire.length)
                {
                    return Err("invalid_range");
                }
                let Resource::Download(snapshot) = &grant.resource else {
                    return Err("invalid_purpose");
                };
                let data =
                    snapshot.value[offset as usize..offset as usize + count as usize].to_vec();
                grant.next += count as u64;
                Ok(ResourceReply::Chunk {
                    data,
                    _permit: permit,
                })
            }
            ResourceCommand::CheckComplete { .. } => {
                if !grant.claimed || grant.next != grant.wire.offset + grant.wire.length {
                    return Err("truncated_transfer");
                }
                Ok(ResourceReply::Ready)
            }
            ResourceCommand::Finish { token } => {
                if !grant.claimed || grant.next != grant.wire.offset + grant.wire.length {
                    return Err("truncated_transfer");
                }
                state.grants.remove(&token);
                Ok(ResourceReply::Ready)
            }
            ResourceCommand::Cancel { token } => {
                state.grants.remove(&token);
                Ok(ResourceReply::Ready)
            }
            ResourceCommand::Attach(_) | ResourceCommand::Sweep => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{application::Principal, host_core::CoreOptions};
    use meerkat_protocol::view::{ClientProfile, DeviceRole, ManagedDeviceKind};
    fn setup() -> (tempfile::TempDir, HostCore, ConnectionId, Epoch) {
        let dir = tempfile::tempdir().unwrap();
        let mut core = HostCore::new(CoreOptions {
            config_dir: dir.path().join("config"),
            user_dir: dir.path().into(),
            settings: Default::default(),
            settings_error: None,
            documents: None,
            temp_dirs: vec![],
            locale: crate::language::Locale::English,
            worktree_root: dir.path().join("worktrees"),
        });
        core.remote.devices = Ok(vec![crate::remote::devices::Device {
            id: "device".into(),
            name: "device".into(),
            display_name: None,
            model: "test".into(),
            role: DeviceRole::Owner,
            kind: ManagedDeviceKind::Desktop,
            public_key: "test".into(),
            paired_at: 1,
            last_connected_at: None,
        }]);
        let c = core.connect(
            Principal::Device {
                id: "device".into(),
                role: DeviceRole::Owner,
            },
            ClientProfile::Desktop,
        );
        attach(&mut core, c, [1; 32]);
        let epoch = core.identity().epoch;
        (dir, core, c, epoch)
    }
    fn attach(core: &mut HostCore, c: ConnectionId, network: [u8; 32]) {
        assert!(
            core.resource_command(
                c,
                ResourceCommand::Attach(ResourceContext {
                    network_id: network,
                    budget: meerkat_connectivity::budget::ConnectionBudget::new(
                        Default::default(),
                        meerkat_protocol::connectivity::PeerCapabilities {
                            max_frame_bytes: 128 * 1024 * 1024,
                            max_bulk_streams: 4
                        }
                    )
                    .unwrap()
                })
            )
            .is_ok()
        );
    }
    fn request(transfer: &str) -> pb::DesktopPrepareTransfer {
        pb::DesktopPrepareTransfer {
            transfer_id: transfer.into(),
            offset: 0,
            length: 100,
            resource: Some(pb::desktop_prepare_transfer::Resource::Upload(
                pb::DesktopTransferUpload {
                    upload_id: "upload".into(),
                    media_type: "image/png".into(),
                    total_bytes: 100,
                    sha256: vec![1; 32],
                },
            )),
        }
    }
    fn prepared(
        core: &mut HostCore,
        c: ConnectionId,
        epoch: &Epoch,
        id: &str,
        request: pb::DesktopPrepareTransfer,
    ) -> ClientReplyPayload {
        core.prepare_resource(
            c,
            id,
            Some(epoch),
            ResourceTransfer::Prepare(Box::new(request)),
        )
        .unwrap_err()
    }
    fn grant(reply: ClientReplyPayload) -> pb::PeerResourceGrant {
        let ClientReplyPayload::ResourcePrepared(reply) = reply else {
            panic!("{reply:?}")
        };
        reply.0.grant.unwrap()
    }
    fn code(reply: ClientReplyPayload) -> String {
        let ClientReplyPayload::Failure(f) = reply else {
            panic!("{reply:?}")
        };
        f.code
    }
    #[test]
    fn exact_request_deduplicates_but_changed_payload_or_rebound_transfer_conflicts() {
        let (_dir, mut core, c, epoch) = setup();
        let reply = prepared(&mut core, c, &epoch, "id", request("transfer"));
        assert_eq!(
            reply,
            prepared(&mut core, c, &epoch, "id", request("transfer"))
        );
        assert_eq!(
            code(prepared(&mut core, c, &epoch, "id", request("other"))),
            "id_conflict"
        );
        assert_eq!(
            code(prepared(
                &mut core,
                c,
                &epoch,
                "other-id",
                request("transfer")
            )),
            "id_conflict"
        );
    }
    #[test]
    fn grant_binds_connection_resource_range_epoch_purpose_and_is_single_claim() {
        let (_dir, mut core, c, epoch) = setup();
        let g = grant(prepared(&mut core, c, &epoch, "id", request("transfer")));
        let good = meerkat_connectivity::attachment::preface(&g);
        let mut variants = Vec::new();
        let mut p = good.clone();
        p.resource_id.push('x');
        variants.push(p);
        let mut p = good.clone();
        p.offset += 1;
        variants.push(p);
        let mut p = good.clone();
        p.length += 1;
        variants.push(p);
        let mut p = good.clone();
        p.epoch.push('x');
        variants.push(p);
        let mut p = good.clone();
        p.direction = pb::PeerTransferDirection::Download as i32;
        variants.push(p);
        let mut p = good.clone();
        p.kind = 99;
        variants.push(p);
        for p in variants {
            assert!(core.resource_command(c, ResourceCommand::Claim(p)).is_err());
        }
        let other = core.connect(Principal::LocalUser, ClientProfile::Desktop);
        attach(&mut core, other, [2; 32]);
        assert!(
            core.resource_command(other, ResourceCommand::Claim(good.clone()))
                .is_err()
        );
        assert!(
            core.resource_command(c, ResourceCommand::Claim(good.clone()))
                .is_ok()
        );
        assert!(matches!(
            core.resource_command(c, ResourceCommand::Claim(good)),
            Err("already_used")
        ));
        assert!(matches!(
            core.resource_command(c, ResourceCommand::CheckComplete { token: g.grant }),
            Err("truncated_transfer")
        ));
    }
    #[test]
    fn monotonic_expiry_and_live_role_changes_refuse_claims_and_release_state() {
        let (_dir, mut core, c, epoch) = setup();
        let g = grant(prepared(&mut core, c, &epoch, "id", request("transfer")));
        core.peer_resources
            .connections
            .get_mut(&c)
            .unwrap()
            .grants
            .get_mut(&g.grant)
            .unwrap()
            .created = Instant::now() - GRANT_TTL;
        assert!(matches!(
            core.resource_command(
                c,
                ResourceCommand::Claim(meerkat_connectivity::attachment::preface(&g))
            ),
            Err("grant_expired")
        ));
        let g = grant(prepared(&mut core, c, &epoch, "id2", request("transfer2")));
        core.clients.get_mut(c).unwrap().context.principal = Principal::Device {
            id: "device".into(),
            role: DeviceRole::Controller,
        };
        assert!(matches!(
            core.resource_command(
                c,
                ResourceCommand::Claim(meerkat_connectivity::attachment::preface(&g))
            ),
            Err("forbidden")
        ));
        assert!(core.peer_resources.connections[&c].grants.is_empty());
        core.disconnect(c);
        assert!(!core.peer_resources.connections.contains_key(&c));
    }
}
