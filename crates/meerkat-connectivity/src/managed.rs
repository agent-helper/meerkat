//! HTTPS control plane for managed relay admission and signed route discovery.
use crate::{
    EndpointId, SecretKey,
    candidates::{DirectAddress, PeerCandidates},
    pairing_link::PairingCode,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

const MAX_RESPONSE: usize = 16 * 1024;
const MAX_LINK: usize = 12 * 1024;
// A two-minute record can appear slightly longer-lived on a slower clock.
const MAX_ROUTE_LIFETIME_MS: u64 = 150_000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid managed connection data")]
    Invalid,
    #[error("managed control service is unavailable")]
    Unavailable,
    #[error("managed control service rejected the request")]
    Rejected,
    #[error("Host registration is missing or expired")]
    NotRegistered,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlConfig {
    pub origin: String,
    pub deployment_id: String,
}

impl ControlConfig {
    pub fn validate(&self) -> Result<(), Error> {
        let url = Url::parse(&self.origin).map_err(|_| Error::Invalid)?;
        if self.origin.len() > 512
            || url.scheme() != "https"
            || url.port() == Some(0)
            || url.origin().ascii_serialization() != self.origin
            || !valid_id(&self.deployment_id, 128)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    pub fn from_welcome(value: meerkat_protocol::v1::ManagedConnection) -> Option<Self> {
        let config = Self {
            origin: value.control_origin,
            deployment_id: value.deployment_id,
        };
        config.validate().ok()?;
        Some(config)
    }
}

fn valid_id(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub fn endpoint_hex(endpoint: EndpointId) -> String {
    data_encoding::HEXLOWER.encode(endpoint.as_bytes())
}

pub fn unix_ms() -> Result<u64, Error> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Invalid)?;
    elapsed.as_millis().try_into().map_err(|_| Error::Invalid)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InviteWire {
    origin: String,
    deployment_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ticket: Option<String>,
}

pub struct ManagedInvitation {
    pub control: ControlConfig,
    pub ticket: Option<String>,
}

pub fn encode_invitation(
    base: &str,
    control: &ControlConfig,
    ticket: Option<&str>,
) -> Result<String, Error> {
    PairingCode::parse(base).map_err(|_| Error::Invalid)?;
    control.validate()?;
    if ticket.is_some_and(|value| !valid_id(value, 256)) {
        return Err(Error::Invalid);
    }
    let extension = InviteWire {
        origin: control.origin.clone(),
        deployment_id: control.deployment_id.clone(),
        ticket: ticket.map(str::to_owned),
    };
    let result = format!("{base}.{}", encode(&extension)?);
    if result.len() > MAX_LINK {
        return Err(Error::Invalid);
    }
    Ok(result)
}

pub fn parse_invitation(text: &str) -> Result<(PairingCode, Option<ManagedInvitation>), Error> {
    if text.len() > MAX_LINK {
        return Err(Error::Invalid);
    }
    let Some((base, suffix)) = text.split_once('.') else {
        return Ok((PairingCode::parse(text).map_err(|_| Error::Invalid)?, None));
    };
    let code = PairingCode::parse(base).map_err(|_| Error::Invalid)?;
    let wire: InviteWire = decode(suffix)?;
    let control = ControlConfig {
        origin: wire.origin,
        deployment_id: wire.deployment_id,
    };
    control.validate()?;
    if wire
        .ticket
        .as_deref()
        .is_some_and(|value| !valid_id(value, 256))
    {
        return Err(Error::Invalid);
    }
    Ok((
        code,
        Some(ManagedInvitation {
            control,
            ticket: wire.ticket,
        }),
    ))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteRecord {
    pub endpoint_id: String,
    pub revision: u64,
    pub expires_unix_ms: u64,
    pub direct: Vec<String>,
    pub relays: Vec<String>,
}

impl RouteRecord {
    pub fn candidates(&self, endpoint: EndpointId) -> Result<PeerCandidates, Error> {
        if self.endpoint_id != endpoint_hex(endpoint) || self.revision == 0 {
            return Err(Error::Invalid);
        }
        let addresses = self
            .direct
            .iter()
            .map(|addr| DirectAddress::parse_authority(addr))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| Error::Invalid)?;
        let relay_urls = self
            .relays
            .iter()
            .map(|url| Url::parse(url))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| Error::Invalid)?;
        let candidates = PeerCandidates {
            endpoint_id: endpoint,
            addresses,
            relay_urls,
        };
        candidates.validate().map_err(|_| Error::Invalid)?;
        Ok(candidates)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedRoute {
    pub record: String,
    pub signature: String,
}

impl SignedRoute {
    pub fn verify(
        &self,
        config: &ControlConfig,
        endpoint: EndpointId,
        now: u64,
    ) -> Result<RouteRecord, Error> {
        config.validate()?;
        if self.record.len() > MAX_RESPONSE || self.signature.len() != 86 {
            return Err(Error::Invalid);
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(&self.signature)
            .map_err(|_| Error::Invalid)?;
        let signature = iroh::Signature::try_from(bytes.as_slice()).map_err(|_| Error::Invalid)?;
        endpoint
            .verify(
                route_transcript(config, &self.record).as_bytes(),
                &signature,
            )
            .map_err(|_| Error::Invalid)?;
        let record: RouteRecord = decode(&self.record)?;
        if record.expires_unix_ms <= now || record.expires_unix_ms - now > MAX_ROUTE_LIFETIME_MS {
            return Err(Error::Invalid);
        }
        record.candidates(endpoint)?;
        Ok(record)
    }
}

#[derive(Clone)]
pub struct ControlClient {
    config: ControlConfig,
    key: SecretKey,
    http: reqwest::Client,
}

#[derive(Deserialize)]
struct Challenge {
    nonce: String,
    deployment_id: String,
}

#[derive(Serialize)]
struct Proof<'a> {
    endpoint_id: &'a str,
    nonce: &'a str,
    payload: &'a str,
    signature: String,
}

impl ControlClient {
    pub fn new(config: ControlConfig, key: SecretKey) -> Result<Self, Error> {
        Self::with_trust(config, key, &Default::default())
    }

    pub fn with_trust(
        config: ControlConfig,
        key: SecretKey,
        trust: &crate::trust::RelayTrust,
    ) -> Result<Self, Error> {
        config.validate()?;
        let scoped = trust.for_origin(&config.origin);
        let http = if scoped.is_some() {
            reqwest::Client::builder().no_proxy()
        } else {
            reqwest::Client::builder()
        };
        let tls = scoped
            .unwrap_or_else(iroh_relay::tls::CaTlsConfig::system)
            .client_config(iroh_relay::tls::default_provider())
            .map_err(|_| Error::Unavailable)?;
        let http = http
            .tls_backend_preconfigured(tls)
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(4))
            .build()
            .map_err(|_| Error::Unavailable)?;
        Ok(Self { config, key, http })
    }

    pub fn sign_route(&self, route: &RouteRecord) -> Result<SignedRoute, Error> {
        route.candidates(self.key.public())?;
        let record = encode(route)?;
        let signature = self
            .key
            .sign(route_transcript(&self.config, &record).as_bytes());
        Ok(SignedRoute {
            record,
            signature: URL_SAFE_NO_PAD.encode(signature.to_bytes()),
        })
    }

    pub async fn call<T: Serialize, R: DeserializeOwned>(
        &self,
        operation: &str,
        payload: &T,
        secret: Option<&str>,
    ) -> Result<R, Error> {
        if !matches!(
            operation,
            "register"
                | "issue"
                | "redeem"
                | "confirm"
                | "revoke"
                | "cancel"
                | "publish"
                | "lookup"
        ) {
            return Err(Error::Invalid);
        }
        let endpoint_id = endpoint_hex(self.key.public());
        let base = format!("{}/v1/managed", self.config.origin);
        let challenge: Challenge = read_json(
            self.http
                .post(format!("{base}/challenge"))
                .json(&serde_json::json!({ "endpoint_id": endpoint_id })),
        )
        .await?;
        if challenge.deployment_id != self.config.deployment_id
            || challenge.nonce.len() != 43
            || URL_SAFE_NO_PAD
                .decode(&challenge.nonce)
                .map_or(true, |nonce| nonce.len() != 32)
        {
            return Err(Error::Rejected);
        }
        let payload = encode(payload)?;
        if payload.len() > MAX_RESPONSE {
            return Err(Error::Invalid);
        }
        let transcript = [
            "meerkat-managed-v1",
            &self.config.origin,
            &self.config.deployment_id,
            operation,
            &endpoint_id,
            &challenge.nonce,
            &payload,
        ]
        .join("\n");
        let signature = URL_SAFE_NO_PAD.encode(self.key.sign(transcript.as_bytes()).to_bytes());
        let proof = Proof {
            endpoint_id: &endpoint_id,
            nonce: &challenge.nonce,
            payload: &payload,
            signature,
        };
        let mut request = self.http.post(format!("{base}/{operation}")).json(&proof);
        if let Some(secret) = secret {
            request = request.bearer_auth(secret);
        }
        read_json(request).await
    }

    pub async fn redeem(&self, host: EndpointId, ticket: &str) -> Result<(), Error> {
        if !valid_id(ticket, 256) {
            return Err(Error::Invalid);
        }
        let _: serde_json::Value = self
            .call(
                "redeem",
                &serde_json::json!({
                    "ticket": ticket, "host_endpoint_id": endpoint_hex(host)
                }),
                None,
            )
            .await?;
        Ok(())
    }

    pub async fn lookup(&self, host: EndpointId) -> Result<RouteRecord, Error> {
        let route: SignedRoute = self
            .call(
                "lookup",
                &serde_json::json!({
                    "host_endpoint_id": endpoint_hex(host)
                }),
                None,
            )
            .await?;
        route.verify(&self.config, host, unix_ms()?)
    }
}

fn route_transcript(config: &ControlConfig, record: &str) -> String {
    [
        "meerkat-managed-route-v1",
        &config.origin,
        &config.deployment_id,
        record,
    ]
    .join("\n")
}

fn encode<T: Serialize>(value: &T) -> Result<String, Error> {
    serde_json::to_vec(value)
        .map(|bytes| URL_SAFE_NO_PAD.encode(bytes))
        .map_err(|_| Error::Invalid)
}

fn decode<T: DeserializeOwned>(encoded: &str) -> Result<T, Error> {
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| Error::Invalid)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)
}

async fn read_json<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T, Error> {
    let mut response = request.send().await.map_err(|_| Error::Unavailable)?;
    if response.status() == reqwest::StatusCode::GONE {
        return Err(Error::NotRegistered);
    }
    if !response.status().is_success() {
        return Err(Error::Rejected);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unavailable)? {
        if chunk.len() > MAX_RESPONSE - bytes.len() {
            return Err(Error::Invalid);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)
}
