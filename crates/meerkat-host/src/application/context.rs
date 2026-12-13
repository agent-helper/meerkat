use meerkat_protocol::view::{
    ClientLocale, ClientProfile, DeviceRole, ResourceKey, SessionAddress,
};
use std::collections::HashMap;

/// One client connection to this Host run; never reused within a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConnectionId(pub u64);

/// Who is asking, as the transport authenticated them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Principal {
    /// The same OS user over local IPC: always owner.
    LocalUser,
    /// A paired device; its role comes from the device record, not from the client.
    Device { id: String, role: DeviceRole },
}

impl Principal {
    pub fn is_owner(&self) -> bool {
        match self {
            Self::LocalUser => true,
            Self::Device { role, .. } => *role == DeviceRole::Owner,
        }
    }

    /// Scope for request IDs: retries from one principal deduplicate, others never collide.
    pub(crate) fn scope(&self) -> String {
        match self {
            Self::LocalUser => "local".into(),
            Self::Device { id, .. } => id.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientContext {
    pub connection_id: ConnectionId,
    pub principal: Principal,
    pub profile: ClientProfile,
    /// `None` until the client says; the Host's own language never changes for it.
    pub locale: Option<ClientLocale>,
}

/// What belongs to one connection and goes away with it. Sessions, turns, queues and
/// approvals are the Host's and never live here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientState {
    pub context: ClientContext,
    pub view: Option<SessionAddress>,
    pub list_open: bool,
    pub notifications_open: bool,
    /// What this connection is told of when it changes, by subscription ID.
    pub subscriptions: std::collections::BTreeMap<String, Vec<ResourceKey>>,
}

#[derive(Debug, Default)]
pub struct Clients {
    next: u64,
    connected: HashMap<ConnectionId, ClientState>,
}

impl Clients {
    pub(crate) fn connect(&mut self, principal: Principal, profile: ClientProfile) -> ConnectionId {
        self.next += 1;
        let id = ConnectionId(self.next);
        let context = ClientContext {
            connection_id: id,
            principal,
            profile,
            locale: None,
        };
        self.connected.insert(
            id,
            ClientState {
                context,
                view: None,
                list_open: false,
                notifications_open: false,
                subscriptions: Default::default(),
            },
        );
        id
    }

    pub(crate) fn disconnect(&mut self, id: ConnectionId) -> Option<ClientState> {
        self.connected.remove(&id)
    }

    pub(crate) fn get(&self, id: ConnectionId) -> Option<&ClientState> {
        self.connected.get(&id)
    }

    pub(crate) fn get_mut(&mut self, id: ConnectionId) -> Option<&mut ClientState> {
        self.connected.get_mut(&id)
    }

    /// The connections open, in no particular order.
    pub(crate) fn refresh_devices(&mut self, devices: &[crate::remote::devices::Device]) {
        for client in self.connected.values_mut() {
            if let Principal::Device { id, role } = &mut client.context.principal {
                *role = devices
                    .iter()
                    .find(|d| &d.id == id)
                    .map_or(DeviceRole::Controller, |d| d.role);
            }
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &ClientState> {
        self.connected.values()
    }
}
