//! A conversation's permission, model and effort as protocol clients read and change them,
//! against a configuration revision, and each Agent's model list with what is known of it.
//! The values and the changes are the phone's ([`Change::SetPermission`] and the rest).

use super::sessions::{fingerprint, host_provider};
use super::{failure, operations::wire_session};
use crate::host_core::HostCore;
use crate::remote::control::{Change, Request};
use meerkat_protocol::view::{
    AccountUsageState, AccountUsageView, ClientReplyPayload, ModelDiscoveryState, ModelOption,
    ModelOptionsView, OperationFailure, PermissionSelection, Provider, ResourceKey, SessionAddress,
    SessionConfiguration,
};
use prost::Message as _;

/// The change of one setting a client asks for.
pub(crate) enum Setting {
    Permission(PermissionSelection),
    Model(String),
    Effort(String),
}

impl HostCore {
    pub(super) fn configuration(
        &self,
        session: SessionAddress,
    ) -> Result<SessionConfiguration, ClientReplyPayload> {
        let index = self.conversation_index(&session);
        let (permission, model, effort, slash_commands) =
            if let Some(index) = index.filter(|i| !self.read_only(*i)) {
                (
                    self.control_permission(index),
                    self.control_model(index),
                    self.control_effort(index),
                    self.agent_chat.sessions[index].slash_commands.clone(),
                )
            } else if let Some(permission) =
                self.external_agy_permission(host_provider(session.provider), &session.session_id)
            {
                (
                    permission,
                    Default::default(),
                    Default::default(),
                    Vec::new(),
                )
            } else if index.is_some() {
                return Err(failure(
                    "read_only",
                    "This session takes no settings from here",
                ));
            } else {
                return Err(failure(
                    "conversation_not_loaded",
                    "This Host has not joined that session",
                ));
            };
        let command_keys: Vec<_> = slash_commands
            .iter()
            .map(|c| {
                (
                    c.name.as_str(),
                    c.description.as_str(),
                    c.argument_hint.as_str(),
                    c.builtin,
                )
            })
            .collect();
        let revision = fingerprint((
            permission.encode_to_vec(),
            model.encode_to_vec(),
            effort.encode_to_vec(),
            command_keys,
        ));
        let invalid =
            |e: meerkat_protocol::view::ProtocolError| failure("internal", &e.to_string());
        Ok(SessionConfiguration {
            identity: self.identity(),
            session,
            revision,
            permission: permission.try_into().map_err(invalid)?,
            model: model.try_into().map_err(invalid)?,
            effort: effort.try_into().map_err(invalid)?,
            slash_commands,
        })
    }

    pub(crate) fn read_session_configuration(&self, session: SessionAddress) -> ClientReplyPayload {
        match self.configuration(session) {
            Ok(configuration) => ClientReplyPayload::SessionConfiguration(Box::new(configuration)),
            Err(reply) => reply,
        }
    }

    /// Sets one of the conversation's settings, as the phone does, if its configuration is
    /// still the one the client read; answers with the configuration it leaves.
    pub(crate) fn set_configuration(
        &mut self,
        scope: &str,
        id: String,
        session: SessionAddress,
        expected_revision: u64,
        setting: Setting,
    ) -> ClientReplyPayload {
        if self
            .external_agy_permission(host_provider(session.provider), &session.session_id)
            .is_some()
            && self
                .conversation_index(&session)
                .is_none_or(|i| self.read_only(i))
        {
            return failure("read_only", "This session takes no settings from here");
        }
        match self.configuration(session.clone()) {
            Ok(read) if read.revision != expected_revision => {
                return failure(
                    "revision_conflict",
                    "The session's settings changed since they were read",
                );
            }
            Ok(_) => {}
            Err(reply) => return reply,
        }
        let epoch = self.remote_control_epoch.clone();
        let (provider, session_id) = wire_session(session.clone());
        let change = match setting {
            Setting::Permission(option) => {
                match crate::remote::control::preset(i32::from(option)) {
                    Ok(option) => Change::SetPermission {
                        id,
                        epoch,
                        provider,
                        session_id,
                        option,
                    },
                    Err(code) => return failure(code, code),
                }
            }
            Setting::Model(option) => Change::SetModel {
                id,
                epoch,
                provider,
                session_id,
                option,
            },
            Setting::Effort(option) => Change::SetEffort {
                id,
                epoch,
                provider,
                session_id,
                option,
            },
        };
        match super::operations::reply_payload(self.control(scope, Request::Change(change))) {
            failed @ ClientReplyPayload::Failure(_) => failed,
            _ => self.read_session_configuration(session),
        }
    }

    /// The plan usage of the account `provider` is logged in with, as the Host last read it:
    /// reading it starts a read when out of date or `refresh` asks (see
    /// [`AccountUsages`](crate::account_usage::AccountUsages)).
    pub(crate) fn read_account_usage(
        &mut self,
        provider: Provider,
        refresh: bool,
        visible: bool,
    ) -> ClientReplyPayload {
        use crate::account_usage::UsageState;
        let host = host_provider(provider);
        if self
            .account_usage
            .start_read(host, refresh, visible, std::time::SystemTime::now())
            && !(host == crate::runtime::Provider::Claude
                && self.agent_chat.read_claude_usage(None))
        {
            self.account_usage.queue(host);
        }
        let (state, usage, error) = self.account_usage.view(host);
        ClientReplyPayload::AccountUsage(Box::new(AccountUsageView {
            identity: self.identity(),
            provider,
            revision: self.account_usage.revision(host),
            state: match state {
                UsageState::Unknown => AccountUsageState::Unknown(0),
                UsageState::Loading => AccountUsageState::Loading,
                UsageState::Ready => AccountUsageState::Ready,
                UsageState::Failed => AccountUsageState::Failed,
            },
            usage: usage.cloned(),
            error: error.map(|message| OperationFailure {
                code: "account_usage_unavailable".into(),
                message: message.to_owned(),
            }),
        }))
    }

    /// Whether a client watches the account usage of `provider`.
    pub(crate) fn usage_watched(&self, provider: crate::runtime::Provider) -> bool {
        self.clients
            .iter()
            .flat_map(|client| client.subscriptions.values().flatten())
            .any(|key| matches!(key, ResourceKey::AccountUsage(p) if host_provider(*p) == provider))
    }

    /// The models `provider` offers: ready once listed, loading while they are read (a
    /// read starts unless one runs), failed once when the last read found none.
    pub(super) fn read_model_options(
        &mut self,
        provider: Provider,
        mut allowance: super::reply_budget::ReplyAllowance,
    ) -> ClientReplyPayload {
        let host = host_provider(provider);
        let known = self.agent_chat.models(host).is_some();
        let error = if known {
            None
        } else {
            self.agent_chat.take_model_error(host)
        };
        if let Err(refused) = allowance.optional(error.as_deref()) {
            return refused;
        }
        if error.is_none() {
            self.agent_chat.want_models(host);
        }
        let items: Vec<ModelOption> = self
            .agent_chat
            .models(host)
            .unwrap_or_default()
            .iter()
            .take(200)
            .map(|o| ModelOption {
                id: o.id.clone(),
                name: o.name.clone(),
                description: o.description.clone(),
                efforts: o.efforts.clone(),
                default: o.default,
            })
            .collect();
        let state = if known {
            ModelDiscoveryState::Ready
        } else if error.is_some() {
            ModelDiscoveryState::Failed
        } else if self.agent_chat.reading_models(host) {
            ModelDiscoveryState::Loading
        } else {
            // Not read, and not being read: the Host has not looked yet.
            ModelDiscoveryState::Unknown(0)
        };
        ClientReplyPayload::Models(Box::new(ModelOptionsView {
            identity: self.identity(),
            provider,
            revision: fingerprint((
                format!("{state:?}"),
                items.iter().map(|o| o.id.clone()).collect::<Vec<_>>(),
            )),
            state,
            items,
            error: error.map(|message| OperationFailure {
                code: "models_unavailable".into(),
                message,
            }),
        }))
    }
}
