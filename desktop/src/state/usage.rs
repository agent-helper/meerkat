//! Account usage is shared by the desktop usage surfaces and Buddy. Settings and the
//! menu watch connected Hosts, while a conversation tooltip watches its own Host and Agent.
use super::State;
use meerkat_protocol::view::{
    AccountUsageView, ClientOperation, ClientReplyPayload, HostId, Provider, ResourceKey,
};

/// The Agents the usage shows, in order.
pub const USAGE_AGENTS: [Provider; 3] = [Provider::Codex, Provider::Claude, Provider::Antigravity];

fn keys() -> Vec<ResourceKey> {
    USAGE_AGENTS
        .iter()
        .copied()
        .map(ResourceKey::AccountUsage)
        .collect()
}

impl State {
    /// The Hosts the usage is for: the connected ones, this computer's first, with their
    /// names.
    pub fn usage_hosts(&self) -> Vec<(HostId, String)> {
        self.used_hosts()
            .into_iter()
            .filter(|host| host.status.is_none())
            .filter_map(|host| Some((host.id?, host.name)))
            .collect()
    }

    /// Host `host`'s account usage of `provider`, as last read.
    pub fn account_usage(&self, host: &HostId, provider: Provider) -> Option<&AccountUsageView> {
        let cached = self
            .hosts
            .slot(host)?
            .read_model
            .get(&ResourceKey::AccountUsage(provider))?;
        match cached.payload.as_ref() {
            ClientReplyPayload::AccountUsage(usage) => Some(usage),
            _ => None,
        }
    }

    pub(crate) fn watch_agent_usage(&mut self, host: &HostId, provider: Provider) -> bool {
        let resource = ResourceKey::AccountUsage(provider);
        let already_watched = self
            .hosts
            .slot(host)
            .is_some_and(|slot| slot.watched().contains(&resource));
        if self.hosts.watch(host, vec![resource]).is_err() {
            return false;
        }
        // A new watch reads immediately. A shared one still needs a freshness check.
        if already_watched {
            let _ = self.hosts.submit(
                host,
                ClientOperation::ReadAccountUsage {
                    provider,
                    refresh: false,
                    visible: false,
                },
            );
        }
        true
    }

    pub(crate) fn unwatch_agent_usage(&mut self, host: &HostId, provider: Provider) {
        self.hosts
            .unwatch(host, vec![ResourceKey::AccountUsage(provider)]);
    }

    /// Has each Host the usage shows read it now.
    pub(super) fn refresh_account_usage(&mut self) {
        for (host, _) in self.usage_hosts() {
            for provider in USAGE_AGENTS {
                let operation = ClientOperation::ReadAccountUsage {
                    provider,
                    refresh: true,
                    visible: false,
                };
                if let Err(refusal) = self.hosts.submit(&host, operation) {
                    log::debug!("Usage refresh not sent to {}: {refusal:?}", host.as_str());
                }
            }
        }
    }

    /// Watches the usage of the Hosts it shows while open, and lets go of the rest.
    pub(super) fn sync_usage_watches(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let buddy_open = self.buddy.as_ref().is_some_and(|buddy| buddy.usage_open());
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let buddy_open = false;
        let wanted: Vec<_> = if self.usage_open || buddy_open {
            let count = if self.usage_open { usize::MAX } else { 1 };
            self.usage_hosts()
                .into_iter()
                .take(count)
                .map(|(host, _)| host)
                .collect()
        } else {
            Vec::new()
        };
        if wanted == self.usage_watched {
            return;
        }
        let gone: Vec<_> = (self.usage_watched.iter())
            .filter(|host| !wanted.contains(host))
            .cloned()
            .collect();
        for host in &gone {
            self.hosts.unwatch(host, keys());
        }
        // A watch the Host refused is not asked again until the Host leaves the popup.
        for host in wanted
            .iter()
            .filter(|host| !self.usage_watched.contains(host))
        {
            if let Err(refusal) = self.hosts.watch(host, keys()) {
                log::warn!("Cannot watch the usage of {}: {refusal:?}", host.as_str());
            }
        }
        self.usage_watched = wanted;
    }
}
