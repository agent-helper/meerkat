//! Meerkat Cloud account HTTP client and local Host authorization.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{
    StatusCode,
    blocking::{Client, ClientBuilder, RequestBuilder},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{io::Read, path::PathBuf, process::Command, sync::Arc, time::Duration};
use url::Url;
use uuid::Uuid;

#[cfg(any(target_os = "macos", windows))]
const CREDENTIAL_SERVICE: &str = "app.meerkat.desktop.account";
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Error {
    Connection,
    InvalidReply,
    Unauthorized,
    ChallengeExpired,
    Conflict,
    IdentityConflict,
    AuthorizationDenied,
    UnionIdUnavailable,
    ProviderUnavailable,
    RateLimited,
    Status(u16),
    Credentials,
    SessionRefreshNeeded,
    HostUnavailable,
    HostSigning,
    Browser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider {
    Github,
    Wechat,
    Apple,
}

impl Provider {
    fn desktop_channel(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Wechat => "wechat_web",
            Self::Apple => "apple_web",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum BrowserFlow {
    SignIn,
    Bind(Provider),
}

impl BrowserFlow {
    fn browser_path(self) -> &'static str {
        match self {
            Self::SignIn => "account/login",
            Self::Bind(_) => "v1/account-auth/browser",
        }
    }

    fn claim_path(self) -> &'static str {
        match self {
            Self::SignIn => "v1/account-auth/login/claim",
            Self::Bind(_) => "v1/account-auth/bind/claim",
        }
    }
}

#[derive(Clone, Deserialize)]
struct BrowserGrant {
    id: Uuid,
    claim_token: String,
    expires_in: u64,
    browser_url: Url,
}

#[derive(Clone)]
pub(crate) struct Login {
    grant: BrowserGrant,
    flow: BrowserFlow,
    expires: std::time::Instant,
}

impl Login {
    pub(crate) fn id(&self) -> Uuid {
        self.grant.id
    }

    pub(crate) fn browser_url(&self) -> &Url {
        &self.grant.browser_url
    }

    pub(crate) fn flow(&self) -> BrowserFlow {
        self.flow
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct IdentityProfile {
    pub(crate) provider: Provider,
    #[serde(default)]
    pub(crate) display_name: Option<String>,
    #[serde(default)]
    pub(crate) avatar_url: Option<String>,
    #[serde(default)]
    pub(crate) is_primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct PrimaryIdentity {
    pub(crate) primary_provider: Provider,
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[serde(default)]
    pub(crate) avatar_url: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Session {
    pub(crate) account: Uuid,
    pub(crate) name: Option<String>,
    pub(crate) avatar_url: Option<String>,
    pub(crate) primary_provider: Option<Provider>,
    token: String,
    pub(crate) hosts: Vec<String>,
    pub(crate) providers: Option<Vec<Provider>>,
    pub(crate) identities: Vec<IdentityProfile>,
}

impl Session {
    pub(crate) fn display_name(&self) -> Option<&str> {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
    }

    pub(crate) fn identity(&self, provider: Provider) -> Option<&IdentityProfile> {
        self.identities
            .iter()
            .find(|identity| identity.provider == provider)
    }

    pub(crate) fn apply_primary(&mut self, updated: PrimaryIdentity) {
        self.primary_provider = Some(updated.primary_provider);
        if let Some(name) = clean_optional(updated.name) {
            self.name = Some(name);
        }
        self.avatar_url = clean_https_url(updated.avatar_url);
        for identity in &mut self.identities {
            identity.is_primary = identity.provider == updated.primary_provider;
        }
    }
}

#[cfg(test)]
impl Session {
    pub(crate) fn test_signed_in() -> Self {
        Self {
            account: Uuid::nil(),
            name: None,
            avatar_url: None,
            primary_provider: None,
            token: String::new(),
            hosts: Vec::new(),
            providers: None,
            identities: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct LocalHost {
    pub(crate) config_dir: PathBuf,
}

impl LocalHost {
    fn command(&self, name: &str) -> Result<Command, Error> {
        let installed = meerkat_service_manager::InstallRoot::default_root()
            .ok()
            .map(|root| root.executable());
        // The packaged CLI knows this app's signing contract, even before a service upgrade.
        let executable = crate::host_setup::bundled_source()
            .filter(|path| path.is_file())
            .or_else(|| installed.filter(|path| path.is_file()))
            .ok_or(Error::HostUnavailable)?;
        let mut command = Command::new(executable);
        command.arg(name).arg("--config-dir").arg(&self.config_dir);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        Ok(command)
    }

    fn endpoint(&self) -> Result<String, Error> {
        let output = self
            .command("claim-endpoint")?
            .output()
            .map_err(|_| Error::HostUnavailable)?;
        if !output.status.success() {
            return Err(Error::HostUnavailable);
        }
        let endpoint = String::from_utf8(output.stdout).map_err(|_| Error::HostUnavailable)?;
        let endpoint = endpoint.trim();
        if !endpoint_id(endpoint) {
            return Err(Error::HostUnavailable);
        }
        Ok(endpoint.to_owned())
    }

    fn sign(&self, origin: &Url, account: Uuid, id: Uuid, bytes: &str) -> Result<String, Error> {
        let output = self
            .command("sign-claim")?
            .args([
                "--origin",
                &origin.origin().ascii_serialization(),
                "--account-id",
                &account.to_string(),
                "--challenge-id",
                &id.to_string(),
                "--signing-bytes",
                bytes,
            ])
            .output()
            .map_err(|_| Error::HostSigning)?;
        if !output.status.success() {
            return Err(Error::HostSigning);
        }
        let signature = String::from_utf8(output.stdout).map_err(|_| Error::HostSigning)?;
        let signature = signature.trim();
        if !base64url(signature, 86) {
            return Err(Error::HostSigning);
        }
        Ok(signature.to_owned())
    }
}

fn endpoint_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn base64url(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn clean_optional(value: Option<String>) -> Option<String> {
    value.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn clean_https_url(value: Option<String>) -> Option<String> {
    let trimmed = clean_optional(value)?;
    let parsed = Url::parse(&trimmed).ok()?;
    (parsed.scheme() == "https" && parsed.host_str().is_some()).then_some(trimmed)
}

pub(crate) fn fetch_avatar_bytes(url: &str) -> Option<Vec<u8>> {
    const MAX_AVATAR_BYTES: u64 = 2 * 1024 * 1024;
    let parsed = Url::parse(url.trim()).ok()?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return None;
    }
    let client = Cloud::http_builder()
        .ok()?
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(3))
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?;
    let response = client.get(parsed).send().ok()?;
    if response.status() != StatusCode::OK {
        return None;
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_AVATAR_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_AVATAR_BYTES {
        return None;
    }
    Some(bytes)
}

pub(crate) fn configured_origin() -> Option<Url> {
    canonical_origin(option_env!("MEERKAT_ACCOUNT_ORIGIN")?)
}

fn canonical_origin(value: &str) -> Option<Url> {
    let origin = Url::parse(value).ok()?;
    (origin.scheme() == "https" && origin.origin().ascii_serialization() == value).then_some(origin)
}

fn valid_browser_url(origin: &Url, grant: &BrowserGrant, flow: BrowserFlow) -> bool {
    origin
        .join(&format!("{}?id={}", flow.browser_path(), grant.id))
        .is_ok_and(|expected| expected == grant.browser_url)
}

#[derive(Deserialize)]
struct Challenge {
    id: Uuid,
    expires: u64,
    signing_bytes: String,
}

impl Challenge {
    fn matches(&self, origin: &Url, account: Uuid, endpoint: &str) -> bool {
        let origin = origin.origin().ascii_serialization();
        let expected = format!(
            "meerkat.host-claim.v1\n{origin}\n{account}\n{endpoint}\n{}\n{}\n",
            self.id, self.expires
        );
        URL_SAFE_NO_PAD.encode(expected) == self.signing_bytes
    }
}

fn parse<T: DeserializeOwned>(response: reqwest::blocking::Response) -> Result<T, Error> {
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Connection)?;
    if bytes.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(Error::InvalidReply);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::InvalidReply)
}

pub(crate) struct Cloud<'a> {
    origin: &'a Url,
    http: Client,
}

impl<'a> Cloud<'a> {
    pub(crate) fn new(origin: &'a Url) -> Result<Self, Error> {
        let http = Self::http_builder()?
            .https_only(true)
            .build()
            .map_err(|_| Error::Connection)?;
        Ok(Self { origin, http })
    }

    fn http_builder() -> Result<ClientBuilder, Error> {
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| Error::Connection)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Client::builder()
            .tls_backend_preconfigured(tls)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15)))
    }

    fn url(&self, path: &str) -> Url {
        self.origin.join(path).expect("fixed Cloud API path")
    }

    pub(crate) fn start(&self) -> Result<Login, Error> {
        self.start_browser(
            self.http.post(self.url("v1/account-auth/desktop/start")),
            BrowserFlow::SignIn,
        )
    }

    pub(crate) fn start_binding(
        &self,
        session: &Session,
        provider: Provider,
    ) -> Result<Login, Error> {
        let request = self
            .http
            .post(self.url("v1/account-auth/bind/start"))
            .bearer_auth(&session.token)
            .json(&serde_json::json!({ "channel": provider.desktop_channel() }));
        self.start_browser(request, BrowserFlow::Bind(provider))
    }

    fn start_browser(&self, request: RequestBuilder, flow: BrowserFlow) -> Result<Login, Error> {
        let response = request.send().map_err(|_| Error::Connection)?;
        let grant: BrowserGrant = parse(expect_auth(response)?)?;
        if !valid_browser_url(self.origin, &grant, flow) || !base64url(&grant.claim_token, 43) {
            return Err(Error::InvalidReply);
        }
        let expires = std::time::Instant::now() + Duration::from_secs(grant.expires_in.min(600));
        Ok(Login {
            grant,
            flow,
            expires,
        })
    }

    fn claim_request(&self, login: &Login) -> RequestBuilder {
        let mut url = self.url(login.flow.claim_path());
        url.query_pairs_mut()
            .append_pair("id", &login.grant.id.to_string());
        self.http.post(url)
    }

    pub(crate) fn finish(&self, login: &Login) -> Result<Option<Session>, Error> {
        if std::time::Instant::now() >= login.expires {
            return Err(Error::ChallengeExpired);
        }
        if !matches!(login.flow, BrowserFlow::SignIn) {
            return Err(Error::InvalidReply);
        }
        #[derive(Deserialize)]
        struct Token {
            access_token: String,
        }
        let response = self
            .claim_request(login)
            .bearer_auth(&login.grant.claim_token)
            .send()
            .map_err(|_| Error::Connection)?;
        if response.status() == StatusCode::ACCEPTED {
            return Ok(None);
        }
        let token: Token = parse(expect_auth(response)?)?;
        if !base64url(&token.access_token, 43) {
            return Err(Error::InvalidReply);
        }
        let token = token.access_token;
        // Persist first so a transient account or list failure can't strand a consumed login.
        if let Err(error) = self.save_token(&token) {
            let _ = self.revoke(&token);
            return Err(error);
        }
        self.session(token)
            .map(Some)
            .map_err(|_| Error::SessionRefreshNeeded)
    }

    pub(crate) fn finish_binding(
        &self,
        session: &Session,
        login: &Login,
    ) -> Result<Option<Provider>, Error> {
        let BrowserFlow::Bind(expected) = login.flow else {
            return Err(Error::InvalidReply);
        };
        #[derive(Deserialize)]
        struct Binding {
            provider: Provider,
        }
        let response = self
            .claim_request(login)
            .bearer_auth(&session.token)
            .json(&serde_json::json!({ "claim_token": &login.grant.claim_token }))
            .send()
            .map_err(|_| Error::Connection)?;
        if response.status() == StatusCode::ACCEPTED {
            return Ok(None);
        }
        let binding: Binding = parse(expect_auth(response)?)?;
        if binding.provider != expected {
            return Err(Error::InvalidReply);
        }
        Ok(Some(binding.provider))
    }

    pub(crate) fn restore(&self) -> Result<Option<Session>, Error> {
        let Some(token) = with_store(self.origin, |store, account| store.load(account))? else {
            return Ok(None);
        };
        let token = String::from_utf8(token).map_err(|_| Error::Credentials)?;
        match self.session(token) {
            Err(Error::Unauthorized) => {
                remove_token(self.origin)?;
                Ok(None)
            }
            other => other.map(Some),
        }
    }

    fn session(&self, token: String) -> Result<Session, Error> {
        #[derive(Deserialize)]
        struct Identity {
            account_id: Uuid,
            #[serde(default)]
            name: Option<String>,
            #[serde(default)]
            avatar_url: Option<String>,
            #[serde(default)]
            primary_provider: Option<Provider>,
        }
        #[derive(Deserialize)]
        struct Hosts {
            hosts: Vec<String>,
        }
        if !base64url(&token, 43) {
            return Err(Error::Credentials);
        }
        let get = |path| {
            expect(
                self.http.get(self.url(path)).bearer_auth(&token).send(),
                StatusCode::OK,
            )
        };
        let identity: Identity = parse(get("v1/me")?)?;
        let hosts: Hosts = parse(get("v1/hosts")?)?;
        if !hosts.hosts.iter().all(|host| endpoint_id(host)) {
            return Err(Error::InvalidReply);
        }
        #[derive(Deserialize)]
        struct Identities {
            providers: Vec<Provider>,
            #[serde(default)]
            primary_provider: Option<Provider>,
            #[serde(default)]
            identities: Vec<IdentityProfile>,
        }
        let parsed_identities = get("v1/account-auth/identities")
            .and_then(parse::<Identities>)
            .ok();
        let (providers, identities_primary, identities) = match parsed_identities {
            Some(parsed) => {
                let profiles = parsed
                    .identities
                    .into_iter()
                    .map(|mut item| {
                        item.display_name = clean_optional(item.display_name);
                        item.avatar_url = clean_https_url(item.avatar_url);
                        item
                    })
                    .collect();
                (Some(parsed.providers), parsed.primary_provider, profiles)
            }
            None => (None, None, Vec::new()),
        };
        Ok(Session {
            account: identity.account_id,
            name: clean_optional(identity.name),
            avatar_url: clean_https_url(identity.avatar_url),
            primary_provider: identity.primary_provider.or(identities_primary),
            token,
            hosts: hosts.hosts,
            providers,
            identities,
        })
    }

    pub(crate) fn set_primary_identity(
        &self,
        session: &Session,
        provider: Provider,
    ) -> Result<PrimaryIdentity, Error> {
        let response = expect(
            self.http
                .put(self.url("v1/account-auth/primary-identity"))
                .bearer_auth(&session.token)
                .json(&serde_json::json!({ "provider": provider }))
                .send(),
            StatusCode::OK,
        )?;
        parse(response)
    }

    pub(crate) fn logout(&self, session: &Session) -> Result<(), Error> {
        self.logout_with(session, |token| {
            let stored = with_store(self.origin, |store, account| store.load(account))?;
            if stored.as_deref() == Some(token.as_bytes()) {
                remove_token(self.origin)?;
            }
            Ok(())
        })
    }

    fn logout_with(
        &self,
        session: &Session,
        forget_token: impl FnOnce(&str) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.revoke(&session.token)?;
        forget_token(&session.token)
    }

    fn revoke(&self, token: &str) -> Result<(), Error> {
        match expect(
            self.http
                .post(self.url("v1/logout"))
                .bearer_auth(token)
                .send(),
            StatusCode::NO_CONTENT,
        ) {
            Ok(_) | Err(Error::Unauthorized) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn save_token(&self, token: &str) -> Result<(), Error> {
        let added = with_store(self.origin, |store, account| {
            store.add(account, token.as_bytes())
        })?;
        if !added {
            return Err(Error::Credentials);
        }
        Ok(())
    }

    pub(crate) fn claim(&self, session: &Session, host: &LocalHost) -> Result<String, Error> {
        #[derive(Deserialize)]
        struct Owner {
            account_id: Uuid,
            endpoint_id: String,
        }

        let endpoint = host.endpoint()?;
        let post = |path| self.http.post(self.url(path)).bearer_auth(&session.token);
        let request = post("v1/hosts/claims").json(&serde_json::json!({ "endpoint_id": endpoint }));
        let challenge: Challenge = parse(expect(request.send(), StatusCode::OK)?)?;
        if !challenge.matches(self.origin, session.account, &endpoint) {
            return Err(Error::InvalidReply);
        }
        let signature = host.sign(
            self.origin,
            session.account,
            challenge.id,
            &challenge.signing_bytes,
        )?;
        let request = post(&format!("v1/hosts/claims/{}/confirm", challenge.id))
            .json(&serde_json::json!({ "signature": signature }));
        let owner: Owner = parse(expect(request.send(), StatusCode::OK)?)?;
        if owner.account_id != session.account || owner.endpoint_id != endpoint {
            return Err(Error::InvalidReply);
        }
        Ok(endpoint)
    }
}

fn expect(
    response: reqwest::Result<reqwest::blocking::Response>,
    expected: StatusCode,
) -> Result<reqwest::blocking::Response, Error> {
    let response = response.map_err(|_| Error::Connection)?;
    match response.status() {
        status if status == expected => Ok(response),
        StatusCode::UNAUTHORIZED => Err(Error::Unauthorized),
        StatusCode::GONE => Err(Error::ChallengeExpired),
        StatusCode::CONFLICT => Err(Error::Conflict),
        status => Err(Error::Status(status.as_u16())),
    }
}

fn expect_auth(
    response: reqwest::blocking::Response,
) -> Result<reqwest::blocking::Response, Error> {
    match response.status() {
        StatusCode::CONFLICT => Err(Error::IdentityConflict),
        StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        StatusCode::SERVICE_UNAVAILABLE => Err(Error::ProviderUnavailable),
        StatusCode::UNPROCESSABLE_ENTITY => {
            #[derive(Deserialize)]
            struct Fault {
                error: String,
            }
            match parse::<Fault>(response)?.error.as_str() {
                "authorization_denied" => Err(Error::AuthorizationDenied),
                "unionid_unavailable" => Err(Error::UnionIdUnavailable),
                _ => Err(Error::Status(422)),
            }
        }
        _ => expect(Ok(response), StatusCode::OK),
    }
}

#[cfg(target_os = "macos")]
type Store = meerkat_client::KeychainStore;
#[cfg(windows)]
type Store = meerkat_client::CredentialManagerStore;

#[cfg(any(target_os = "macos", windows))]
fn with_store<T>(
    origin: &Url,
    op: impl FnOnce(
        &dyn meerkat_client::CredentialStore,
        &str,
    ) -> Result<T, meerkat_client::ClientError>,
) -> Result<T, Error> {
    op(
        &Store::new(CREDENTIAL_SERVICE),
        &origin.origin().ascii_serialization(),
    )
    .map_err(|_| Error::Credentials)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn with_store<T>(
    _: &Url,
    _: impl FnOnce(&dyn meerkat_client::CredentialStore, &str) -> Result<T, meerkat_client::ClientError>,
) -> Result<T, Error> {
    Err(Error::Credentials)
}

fn remove_token(origin: &Url) -> Result<(), Error> {
    #[cfg(any(target_os = "macos", windows))]
    return Store::new(CREDENTIAL_SERVICE)
        .remove(&origin.origin().ascii_serialization())
        .map_err(|_| Error::Credentials);
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = origin;
        Err(Error::Credentials)
    }
}

#[cfg(test)]
struct MockRequest<'a> {
    method: &'a str,
    path: &'a str,
    bearer: Option<&'a str>,
    body: Option<serde_json::Value>,
    status: &'a str,
    response: String,
}

#[cfg(test)]
fn with_mock_cloud(requests: Vec<MockRequest<'static>>, test: impl FnOnce(&Cloud<'_>)) {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let address = origin.as_str().to_owned();
    let server = std::thread::spawn(move || {
        for expected in requests {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&mut socket);
            let headers = reader
                .by_ref()
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>();
            assert_eq!(
                headers[0],
                format!("{} {} HTTP/1.1", expected.method, expected.path)
            );
            let field = |name: &str| {
                headers
                    .iter()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
                    .map(|(_, value)| value.trim())
            };
            assert_eq!(
                field("authorization").map(str::to_owned),
                expected.bearer.map(|token| format!("Bearer {token}"))
            );
            let length = field("content-length").map_or(0, |length| length.parse().unwrap());
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            match expected.body {
                Some(expected) => assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                    expected
                ),
                None => assert!(body.is_empty()),
            }
            let response = expected.response.replace("{origin}", &address);
            write!(
                socket,
                "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                expected.status,
                response.len()
            )
            .unwrap();
        }
    });
    let cloud = Cloud {
        origin: &origin,
        http: Cloud::http_builder()
            .unwrap()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap(),
    };
    test(&cloud);
    server.join().unwrap();
}

#[cfg(test)]
const TEST_SESSION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[cfg(test)]
pub(crate) fn logout_with_test_session() {
    let session = Session {
        account: Uuid::nil(),
        name: None,
        avatar_url: None,
        primary_provider: None,
        token: TEST_SESSION.into(),
        hosts: vec![],
        providers: Some(vec![Provider::Wechat]),
        identities: vec![],
    };
    with_mock_cloud(
        vec![MockRequest {
            method: "POST",
            path: "/v1/logout",
            bearer: Some(TEST_SESSION),
            body: None,
            status: "204 No Content",
            response: String::new(),
        }],
        |cloud| {
            let mut stored = Some(session.token.clone());
            cloud
                .logout_with(&session, |token| {
                    assert_eq!(stored.as_deref(), Some(token));
                    stored = None;
                    Ok(())
                })
                .unwrap();
            assert!(stored.is_none());
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_uses_distinct_login_and_binding_requests() {
        const ID: &str = "00000000-0000-0000-0000-000000000001";
        const CLAIM: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        const BIND_CLAIM: &str =
            "/v1/account-auth/bind/claim?id=00000000-0000-0000-0000-000000000001";
        let grant = |browser_path: &str| {
            serde_json::json!({
                "id": ID,
                "browser_url": format!("{{origin}}{browser_path}?id={ID}"),
                "claim_token": CLAIM,
                "expires_in": 600,
            })
            .to_string()
        };
        let chooser = grant("account/login");
        let browser = grant("v1/account-auth/browser");
        with_mock_cloud(
            vec![
                MockRequest {
                    method: "POST",
                    path: "/v1/account-auth/desktop/start",
                    bearer: None,
                    body: None,
                    status: "200 OK",
                    response: chooser,
                },
                MockRequest {
                    method: "POST",
                    path: "/v1/account-auth/login/claim?id=00000000-0000-0000-0000-000000000001",
                    bearer: Some(CLAIM),
                    body: None,
                    status: "202 Accepted",
                    response: String::new(),
                },
                MockRequest {
                    method: "POST",
                    path: "/v1/account-auth/bind/start",
                    bearer: Some(TEST_SESSION),
                    body: Some(serde_json::json!({"channel":"github"})),
                    status: "200 OK",
                    response: browser.clone(),
                },
                MockRequest {
                    method: "POST",
                    path: BIND_CLAIM,
                    bearer: Some(TEST_SESSION),
                    body: Some(serde_json::json!({"claim_token":CLAIM})),
                    status: "200 OK",
                    response: serde_json::json!({"provider":"github"}).to_string(),
                },
                MockRequest {
                    method: "POST",
                    path: "/v1/account-auth/bind/start",
                    bearer: Some(TEST_SESSION),
                    body: Some(serde_json::json!({"channel":"wechat_web"})),
                    status: "200 OK",
                    response: browser.clone(),
                },
                MockRequest {
                    method: "POST",
                    path: BIND_CLAIM,
                    bearer: Some(TEST_SESSION),
                    body: Some(serde_json::json!({"claim_token":CLAIM})),
                    status: "409 Conflict",
                    response: serde_json::json!({"error":"identity_conflict"}).to_string(),
                },
                MockRequest {
                    method: "POST",
                    path: "/v1/account-auth/bind/start",
                    bearer: Some(TEST_SESSION),
                    body: Some(serde_json::json!({"channel":"apple_web"})),
                    status: "200 OK",
                    response: browser,
                },
                MockRequest {
                    method: "POST",
                    path: BIND_CLAIM,
                    bearer: Some(TEST_SESSION),
                    body: Some(serde_json::json!({"claim_token":CLAIM})),
                    status: "200 OK",
                    response: serde_json::json!({"provider":"apple"}).to_string(),
                },
            ],
            |cloud| {
                let session = Session {
                    account: Uuid::nil(),
                    name: None,
                    avatar_url: None,
                    primary_provider: None,
                    token: TEST_SESSION.into(),
                    hosts: vec![],
                    providers: None,
                    identities: vec![],
                };
                let login = cloud.start().unwrap();
                assert!(cloud.finish(&login).unwrap().is_none());
                let binding = cloud.start_binding(&session, Provider::Github).unwrap();
                assert!(matches!(
                    cloud.finish_binding(&session, &binding),
                    Ok(Some(Provider::Github))
                ));
                let binding = cloud.start_binding(&session, Provider::Wechat).unwrap();
                assert!(matches!(
                    cloud.finish_binding(&session, &binding),
                    Err(Error::IdentityConflict)
                ));
                let binding = cloud.start_binding(&session, Provider::Apple).unwrap();
                assert!(matches!(
                    cloud.finish_binding(&session, &binding),
                    Ok(Some(Provider::Apple))
                ));
            },
        );
    }

    #[test]
    fn session_loads_profile_identities_and_switches_primary() {
        let account_id = Uuid::parse_str("00000000-0000-0000-0000-000000000042").unwrap();
        with_mock_cloud(
            vec![
                MockRequest {
                    method: "GET",
                    path: "/v1/me",
                    bearer: Some(TEST_SESSION),
                    body: None,
                    status: "200 OK",
                    response: serde_json::json!({
                        "account_id": account_id,
                        "name": "The Octocat",
                        "avatar_url": "https://avatars.githubusercontent.com/u/42",
                        "primary_provider": "github",
                    })
                    .to_string(),
                },
                MockRequest {
                    method: "GET",
                    path: "/v1/hosts",
                    bearer: Some(TEST_SESSION),
                    body: None,
                    status: "200 OK",
                    response: serde_json::json!({ "hosts": [] }).to_string(),
                },
                MockRequest {
                    method: "GET",
                    path: "/v1/account-auth/identities",
                    bearer: Some(TEST_SESSION),
                    body: None,
                    status: "200 OK",
                    response: serde_json::json!({
                        "providers": ["github", "apple"],
                        "primary_provider": "github",
                        "identities": [
                            {
                                "provider": "github",
                                "display_name": "The Octocat",
                                "avatar_url": "https://avatars.githubusercontent.com/u/42",
                                "is_primary": true,
                            },
                            {
                                "provider": "apple",
                                "display_name": "Octo Apple",
                                "avatar_url": null,
                                "is_primary": false,
                            }
                        ]
                    })
                    .to_string(),
                },
                MockRequest {
                    method: "PUT",
                    path: "/v1/account-auth/primary-identity",
                    bearer: Some(TEST_SESSION),
                    body: Some(serde_json::json!({"provider": "apple"})),
                    status: "200 OK",
                    response: serde_json::json!({
                        "primary_provider": "apple",
                        "name": "Octo Apple",
                        "avatar_url": null,
                    })
                    .to_string(),
                },
            ],
            |cloud| {
                let mut session = cloud.session(TEST_SESSION.into()).unwrap();
                assert_eq!(session.account, account_id);
                assert_eq!(session.display_name(), Some("The Octocat"));
                assert_eq!(
                    session.avatar_url.as_deref(),
                    Some("https://avatars.githubusercontent.com/u/42")
                );
                assert_eq!(session.primary_provider, Some(Provider::Github));
                assert_eq!(
                    session.providers.as_deref(),
                    Some(&[Provider::Github, Provider::Apple][..])
                );
                assert_eq!(session.identities.len(), 2);

                let updated = cloud
                    .set_primary_identity(&session, Provider::Apple)
                    .unwrap();
                session.apply_primary(updated);
                assert_eq!(session.primary_provider, Some(Provider::Apple));
                assert_eq!(session.display_name(), Some("Octo Apple"));
                assert_eq!(session.avatar_url, None);
                assert!(session.identity(Provider::Apple).unwrap().is_primary);
                assert!(!session.identity(Provider::Github).unwrap().is_primary);
            },
        );
    }

    #[test]
    fn challenge_must_match_the_requested_host_and_account() {
        let vector: serde_json::Value = serde_json::from_str(include_str!(
            "../../crates/meerkat-host/tests/fixtures/cloud-claim-v1.json"
        ))
        .unwrap();
        let mut challenge: Challenge = serde_json::from_value(vector.clone()).unwrap();
        let origin = canonical_origin(vector["origin"].as_str().unwrap()).unwrap();
        let account = Uuid::parse_str(vector["account_id"].as_str().unwrap()).unwrap();
        let endpoint = vector["endpoint_id"].as_str().unwrap();
        assert!(challenge.matches(&origin, account, endpoint));
        assert!(!challenge.matches(&origin, account, &"0".repeat(64)));
        assert!(!challenge.matches(&origin, Uuid::from_u128(0), endpoint));
        challenge.expires += 1;
        assert!(!challenge.matches(&origin, account, endpoint));
    }

    #[test]
    fn browser_handoff_requires_the_configured_https_origin_and_transaction() {
        let origin = canonical_origin("https://cloud.example.com").unwrap();
        for rejected in [
            "http://cloud.example.com",
            "https://cloud.example.com/path",
            "https://user@cloud.example.com",
            "https://cloud.example.com?redirect=1",
        ] {
            assert!(canonical_origin(rejected).is_none());
        }
        let id = Uuid::from_u128(1);
        let mut login = BrowserGrant {
            id,
            claim_token: String::new(),
            expires_in: 600,
            browser_url: origin.join(&format!("account/login?id={id}")).unwrap(),
        };
        assert!(valid_browser_url(&origin, &login, BrowserFlow::SignIn));
        login
            .browser_url
            .set_host(Some("other.example.com"))
            .unwrap();
        assert!(!valid_browser_url(&origin, &login, BrowserFlow::SignIn));
        login.browser_url = origin
            .join(&format!("account/login?id={id}&return_to=ios"))
            .unwrap();
        assert!(!valid_browser_url(&origin, &login, BrowserFlow::SignIn));
        login.browser_url = origin.join("account/login?id=other").unwrap();
        assert!(!valid_browser_url(&origin, &login, BrowserFlow::SignIn));
        login.browser_url = origin
            .join(&format!("v1/account-auth/browser?id={id}"))
            .unwrap();
        assert!(valid_browser_url(
            &origin,
            &login,
            BrowserFlow::Bind(Provider::Github)
        ));
        assert!(!valid_browser_url(&origin, &login, BrowserFlow::SignIn));
    }
}
