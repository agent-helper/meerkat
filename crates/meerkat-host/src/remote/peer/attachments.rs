//! Host-owner resource state. Tokens are connection-local, single-claim capabilities.
use crate::application::{ConnectionId, Principal};
use meerkat_connectivity::CancellationToken;
use meerkat_connectivity::budget::{Accounted, ConnectionBudget, MemoryPermit, SendPermit};
use meerkat_protocol::{
    v1 as pb,
    view::{ClientReplyPayload, Epoch},
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

pub const GRANT_TTL: Duration = Duration::from_secs(60);
pub struct ResourceContext {
    pub network_id: [u8; 32],
    pub budget: ConnectionBudget,
}
pub enum ResourceCommand {
    Attach(ResourceContext),
    Sweep,
    Claim(pb::PeerStreamPreface),
    Upload {
        token: Vec<u8>,
        offset: u64,
        bytes: Accounted<Vec<u8>>,
    },
    Read {
        token: Vec<u8>,
        offset: u64,
        count: u32,
        permit: SendPermit,
    },
    CheckComplete {
        token: Vec<u8>,
    },
    Finish {
        token: Vec<u8>,
    },
    Cancel {
        token: Vec<u8>,
    },
}
pub enum ResourceReply {
    Ready,
    Claimed {
        grant: pb::PeerResourceGrant,
        cancelled: CancellationToken,
    },
    Upload(pb::DesktopAttachmentUploadResult),
    Chunk {
        data: Vec<u8>,
        _permit: SendPermit,
    },
}
pub type ResourceResult = Result<ResourceReply, &'static str>;
#[derive(Default)]
pub(crate) struct Resources {
    pub connections: BTreeMap<ConnectionId, ConnectionResources>,
}
pub(crate) struct ConnectionResources {
    pub context: ResourceContext,
    pub principal: Principal,
    pub grants: BTreeMap<Vec<u8>, Grant>,
    pub memo: BTreeMap<String, Memo>,
    pub pending: BTreeMap<String, Pending>,
}
pub(crate) struct Pending {
    pub request: pb::DesktopPrepareTransfer,
    pub reservation: MemoryPermit,
    pub cancelled: bool,
    pub created: Instant,
}
pub(crate) struct Memo {
    pub request: pb::DesktopPrepareTransfer,
    pub reply: ClientReplyPayload,
    pub created: Instant,
}
pub(crate) struct Grant {
    pub wire: pb::PeerResourceGrant,
    pub network_id: [u8; 32],
    pub principal: Principal,
    pub epoch: Epoch,
    pub resource: Resource,
    pub next: u64,
    pub claimed: bool,
    pub created: Instant,
    pub cancelled: CancellationToken,
}
pub(crate) enum Resource {
    Upload(pb::DesktopTransferUpload),
    Download(Accounted<Vec<u8>>),
}
impl Drop for Grant {
    fn drop(&mut self) {
        self.cancelled.cancel();
    }
}
impl ConnectionResources {
    pub fn cleanup(&mut self) {
        self.grants.retain(|_, g| g.created.elapsed() < GRANT_TTL);
        self.memo.retain(|_, m| m.created.elapsed() < GRANT_TTL);
    }
}
