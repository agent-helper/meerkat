//! Operator-imported private certificate authorities, scoped to individual HTTPS origins.
use base64::{Engine, engine::general_purpose::STANDARD};
use iroh_relay::tls::CaTlsConfig;
use rustls::pki_types::CertificateDer;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};
use url::Url;
use x509_parser::prelude::parse_x509_certificate;

const MAX_BUNDLE: usize = 32 * 1024;
const MAX_DER: usize = 16 * 1024;
const MAX_ORIGINS: usize = 32;
const STORE: &str = "relay-trust.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    version: u8,
    origin: String,
    ca_der: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RelayTrust(BTreeMap<String, Vec<u8>>);

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

fn read_limited(path: &Path, max: usize) -> io::Result<Vec<u8>> {
    if !fs::metadata(path)?.is_file() {
        return Err(invalid("expected a regular relay trust file"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(invalid("relay trust file exceeds size limit"));
    }
    Ok(bytes)
}

impl Bundle {
    fn validate(self) -> io::Result<(String, Vec<u8>)> {
        let url = Url::parse(&self.origin).map_err(|_| invalid("invalid trust origin"))?;
        if self.version != 1
            || self.origin.len() > 512
            || url.scheme() != "https"
            || url.port() == Some(0)
            || self.origin != url.origin().ascii_serialization()
        {
            return Err(invalid("expected version 1 and a canonical HTTPS origin"));
        }
        let der = STANDARD
            .decode(self.ca_der)
            .map_err(|_| invalid("invalid CA Base64"))?;
        if der.len() > MAX_DER {
            return Err(invalid("CA exceeds size limit"));
        }
        let (remaining, cert) =
            parse_x509_certificate(&der).map_err(|_| invalid("invalid CA DER"))?;
        if !remaining.is_empty()
            || !cert.is_ca()
            || cert
                .key_usage()
                .map_err(|_| invalid("invalid key usage"))?
                .is_some_and(|usage| !usage.value.key_cert_sign())
        {
            return Err(invalid("expected a DER certificate authority"));
        }
        rustls::RootCertStore::empty()
            .add(CertificateDer::from(der.as_slice()))
            .map_err(|_| invalid("invalid TLS trust anchor"))?;
        Ok((self.origin, der))
    }
}

impl RelayTrust {
    pub fn read_bundle(path: &Path) -> io::Result<Vec<u8>> {
        read_limited(path, MAX_BUNDLE)
    }

    pub fn inspect_bundle(bytes: &[u8]) -> io::Result<(String, String)> {
        let trust = Self::from_bundle(bytes)?;
        let (origin, der) = trust.0.into_iter().next().expect("validated single origin");
        let hash = ring::digest::digest(&ring::digest::SHA256, &der);
        let fingerprint = hash
            .as_ref()
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":");
        Ok((origin, fingerprint))
    }

    pub fn from_bundle(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() > MAX_BUNDLE {
            return Err(invalid("relay trust bundle exceeds size limit"));
        }
        let bundle: Bundle = serde_json::from_slice(bytes)?;
        Ok(Self([bundle.validate()?].into()))
    }

    pub fn load(config_dir: &Path) -> io::Result<Self> {
        let bytes = match read_limited(&config_dir.join(STORE), MAX_ORIGINS * MAX_BUNDLE) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            result => result?,
        };
        let bundles: Vec<Bundle> = serde_json::from_slice(&bytes)?;
        if bundles.len() > MAX_ORIGINS {
            return Err(invalid("too many trusted relay origins"));
        }
        let mut trust = Self::default();
        for bundle in bundles {
            let (origin, cert) = bundle.validate()?;
            if trust.0.insert(origin, cert).is_some() {
                return Err(invalid("duplicate trusted relay origin"));
            }
        }
        Ok(trust)
    }

    pub fn import(config_dir: &Path, path: &Path, replace: bool) -> io::Result<String> {
        Self::import_bundle(config_dir, &Self::read_bundle(path)?, replace)
    }

    pub fn import_bundle(config_dir: &Path, bytes: &[u8], replace: bool) -> io::Result<String> {
        let imported = Self::from_bundle(bytes)?;
        let (origin, cert) = imported
            .0
            .into_iter()
            .next()
            .expect("validated single origin");
        fs::create_dir_all(config_dir)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(config_dir.join("relay-trust.lock"))?;
        lock.lock()?;
        let mut trust = Self::load(config_dir)?;
        if let Some(prior) = trust.0.get(&origin) {
            if *prior == cert {
                return Ok(origin);
            }
            if !replace {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "CA changed for this origin; verify the new CA and import with --replace",
                ));
            }
        } else if trust.0.len() >= MAX_ORIGINS {
            return Err(invalid("too many trusted relay origins"));
        }
        trust.0.insert(origin.clone(), cert);
        let records: Vec<_> = trust
            .0
            .iter()
            .map(|(origin, der)| Bundle {
                version: 1,
                origin: origin.clone(),
                ca_der: STANDARD.encode(der),
            })
            .collect();
        let mut tmp = tempfile::NamedTempFile::new_in(config_dir)?;
        serde_json::to_writer(&mut tmp, &records)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(config_dir.join(STORE))?;
        Ok(origin)
    }

    pub(crate) fn for_origin(&self, origin: &str) -> Option<CaTlsConfig> {
        self.0
            .get(origin)
            .map(|der| CaTlsConfig::custom_roots([CertificateDer::from(der.clone())]))
    }

    pub(crate) fn apply(
        &self,
        mut builder: iroh::endpoint::Builder,
    ) -> io::Result<iroh::endpoint::Builder> {
        for (origin, der) in &self.0 {
            let tls = CaTlsConfig::custom_roots([CertificateDer::from(der.clone())])
                .client_config(iroh_relay::tls::default_provider())?;
            builder = builder.relay_tls_config(origin.parse().expect("validated origin"), tls);
        }
        Ok(builder)
    }
}
