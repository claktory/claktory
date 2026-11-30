use std::collections::HashMap;
use std::io::Write as _;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aws_lc_rs::rand::{SystemRandom, fill};
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
use axum::extract::{DefaultBodyLimit, Form, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::net::TcpListener;
use url::Url;

use crate::{Failure, sandbox};

pub(crate) const CLIENT: &str = "claktory-qa.apps.googleusercontent.com";
pub(crate) const APPLE_CALLBACK: &str = "com.googleusercontent.apps.claktory-qa:/oauth2redirect";
const EPHEMERAL_CALLBACK: &str = "http://127.0.0.1:0/oauth2redirect";
const CODE_TTL: Duration = Duration::from_secs(60);
const TOKEN_TTL: u64 = 300;
const MAX_CODES: usize = 64;

type Fields = HashMap<String, String>;

struct Pending {
    redirect_uri: String,
    challenge: String,
    nonce: String,
    persona: Persona,
    created: Instant,
}

#[derive(Clone, Copy)]
enum Persona {
    Admin,
    Member,
    Outsider,
    Unverified,
}

impl Persona {
    fn from_hint(hint: Option<&str>) -> Option<Self> {
        match hint {
            None | Some("cto@org.example.test") => Some(Self::Admin),
            Some("member@org.example.test") => Some(Self::Member),
            Some("guest@outside.example.test") => Some(Self::Outsider),
            Some("unverified@org.example.test") => Some(Self::Unverified),
            _ => None,
        }
    }

    fn claims(self) -> (&'static str, &'static str, &'static str, bool) {
        match self {
            Self::Admin => ("qa-cto", "cto@org.example.test", "org.example.test", true),
            Self::Member => ("qa-member", "member@org.example.test", "org.example.test", true),
            Self::Outsider => ("qa-guest", "guest@outside.example.test", "outside.example.test", true),
            Self::Unverified => ("qa-unverified", "unverified@org.example.test", "org.example.test", false),
        }
    }
}

struct Issuer {
    url: String,
    redirect: Callback,
    key: KeyPair,
    kid: String,
    pending: Mutex<HashMap<String, Pending>>,
}

impl Issuer {
    fn new(url: String, redirect: Callback) -> Result<Self, Failure> {
        let key = KeyPair::generate(KeySize::Rsa2048).map_err(|_| Failure::failed("could not make a QA OIDC signing key"))?;
        let kid = random_id().map_err(|_| Failure::failed("could not make a QA OIDC key ID"))?;
        Ok(Self { url, redirect, key, kid, pending: Mutex::default() })
    }

    fn keys(&self) -> Value {
        let public = self.key.public_key();
        json!({"keys": [{
            "kid": self.kid, "kty": "RSA", "use": "sig", "alg": "RS256",
            "n": URL_SAFE_NO_PAD.encode(public.modulus().big_endian_without_leading_zero()),
            "e": URL_SAFE_NO_PAD.encode(public.exponent().big_endian_without_leading_zero()),
        }]})
    }

    fn id_token(&self, nonce: &str, persona: Persona) -> Result<String, ()> {
        let (sub, email, hd, verified) = persona.claims();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| ())?.as_secs();
        let header = json!({"alg": "RS256", "typ": "JWT", "kid": self.kid});
        let claims = json!({
            "iss": self.url, "aud": CLIENT, "sub": sub, "email": email, "email_verified": verified,
            "hd": hd, "nonce": nonce, "iat": now, "exp": now + TOKEN_TTL,
        });
        let signed = format!("{}.{}", URL_SAFE_NO_PAD.encode(header.to_string()), URL_SAFE_NO_PAD.encode(claims.to_string()));
        let public = self.key.public_key();
        let mut signature = vec![0; public.modulus_len()];
        self.key.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), signed.as_bytes(), &mut signature).map_err(|_| ())?;
        Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }
}

fn random_id() -> Result<String, ()> {
    let mut bytes = [0; 32];
    fill(&mut bytes).map_err(|_| ())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

enum Callback {
    Exact(Url),
    EphemeralLoopback,
}

impl Callback {
    fn as_str(&self) -> &str {
        match self {
            Self::Exact(url) => url.as_str(),
            Self::EphemeralLoopback => EPHEMERAL_CALLBACK,
        }
    }

    fn accepts(&self, raw: &str) -> bool {
        match self {
            Self::Exact(url) => raw == url.as_str(),
            Self::EphemeralLoopback => raw
                .strip_prefix("http://127.0.0.1:")
                .and_then(|rest| rest.strip_suffix("/oauth2redirect"))
                .is_some_and(|port| port.parse::<u16>().is_ok_and(|n| n != 0 && n.to_string() == port)),
        }
    }
}

fn callback(raw: &str) -> Result<Callback, Failure> {
    if raw == EPHEMERAL_CALLBACK {
        return Ok(Callback::EphemeralLoopback);
    }
    let redirect = Url::parse(raw).map_err(|_| Failure::usage("invalid OIDC callback URL"))?;
    if raw == APPLE_CALLBACK {
        return Ok(Callback::Exact(redirect));
    }
    if redirect.scheme() != "http"
        || redirect.host_str() != Some("127.0.0.1")
        || !redirect.username().is_empty()
        || redirect.password().is_some()
        || redirect.query().is_some()
        || redirect.fragment().is_some()
        || redirect.as_str() != raw
    {
        return Err(Failure::refused(format!(
            "QA OIDC needs a canonical HTTP callback on 127.0.0.1 without credentials, query or fragment, or {APPLE_CALLBACK}"
        )));
    }
    sandbox::check_port(redirect.port().ok_or_else(|| Failure::refused("QA OIDC needs an explicit callback port"))?)?;
    Ok(Callback::Exact(redirect))
}

struct Service {
    listener: TcpListener,
    issuer: Arc<Issuer>,
}

impl Service {
    async fn run(self) -> Result<(), Failure> {
        let router = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/jwks", get(jwks))
            .route("/authorize", get(authorize))
            .route("/token", post(token))
            .layer(DefaultBodyLimit::max(4096))
            .with_state(self.issuer);
        axum::serve(self.listener, router).await.map_err(|err| Failure::failed(format!("serve QA OIDC: {err}")))
    }
}

async fn bind(port: u16, redirect: &str) -> Result<Service, Failure> {
    if port != 0 {
        sandbox::check_port(port)?;
    }
    let redirect = callback(redirect)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await.map_err(|err| Failure::failed(format!("bind QA OIDC: {err}")))?;
    let address = listener.local_addr().map_err(|err| Failure::failed(format!("QA OIDC address: {err}")))?;
    sandbox::check_port(address.port())?;
    if matches!(&redirect, Callback::Exact(url) if url.port() == Some(address.port())) {
        return Err(Failure::refused("the QA OIDC callback needs its own port"));
    }
    let issuer = Arc::new(Issuer::new(format!("http://{address}"), redirect)?);
    Ok(Service { listener, issuer })
}

#[cfg(feature = "org-fixture")]
pub(crate) async fn fixture(
    redirect: &str,
) -> Result<(String, Value, impl std::future::Future<Output = Result<(), Failure>> + use<>), Failure> {
    let service = bind(0, redirect).await?;
    Ok((service.issuer.url.clone(), service.issuer.keys(), service.run()))
}

pub async fn serve(port: u16, redirect: &str, lifetime: Duration) -> Result<(), Failure> {
    if !(Duration::from_secs(1)..=Duration::from_secs(900)).contains(&lifetime) {
        return Err(Failure::usage("qa-oidc --secs must be between 1 and 900"));
    }
    let service = bind(port, redirect).await?;
    let issuer = &service.issuer;
    println!("{}", json!({"ok": true, "issuer": issuer.url, "client_id": CLIENT, "redirect_uri": issuer.redirect.as_str()}));
    std::io::stdout().flush().map_err(|err| Failure::failed(format!("write QA OIDC ready line: {err}")))?;
    tokio::select! {
        result = service.run() => result,
        _ = tokio::time::sleep(lifetime) => Ok(()),
    }
}

async fn discovery(State(issuer): State<Arc<Issuer>>) -> Json<Value> {
    let base = &issuer.url;
    Json(json!({
        "issuer": base, "authorization_endpoint": format!("{base}/authorize"), "token_endpoint": format!("{base}/token"),
        "jwks_uri": format!("{base}/jwks"), "response_types_supported": ["code"], "grant_types_supported": ["authorization_code"],
        "subject_types_supported": ["public"], "scopes_supported": ["openid", "email"],
        "id_token_signing_alg_values_supported": ["RS256"], "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
    }))
}

async fn jwks(State(issuer): State<Arc<Issuer>>) -> Json<Value> {
    Json(issuer.keys())
}

fn error(status: StatusCode, code: &'static str) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error": code}))).into_response()
}

fn field<'a>(fields: &'a Fields, name: &str) -> &'a str {
    fields.get(name).map_or("", String::as_str)
}

async fn authorize(State(issuer): State<Arc<Issuer>>, Query(fields): Query<Fields>) -> Response {
    let redirect_uri = field(&fields, "redirect_uri");
    let state = field(&fields, "state");
    let nonce = field(&fields, "nonce");
    let challenge = field(&fields, "code_challenge");
    let valid_challenge = challenge.len() == 43 && URL_SAFE_NO_PAD.decode(challenge).is_ok_and(|bytes| bytes.len() == 32);
    let persona = Persona::from_hint(fields.get("login_hint").map(String::as_str));
    if field(&fields, "client_id") != CLIENT
        || !issuer.redirect.accepts(redirect_uri)
        || field(&fields, "response_type") != "code"
        || !field(&fields, "scope").split_ascii_whitespace().any(|scope| scope == "openid")
        || field(&fields, "code_challenge_method") != "S256"
        || !valid_challenge
        || !(1..=512).contains(&state.len())
        || !(1..=512).contains(&nonce.len())
    {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    }
    let Some(persona) = persona else { return error(StatusCode::BAD_REQUEST, "invalid_request") };
    let Ok(code) = random_id() else { return error(StatusCode::INTERNAL_SERVER_ERROR, "server_error") };
    {
        let Ok(mut pending) = issuer.pending.lock() else { return error(StatusCode::INTERNAL_SERVER_ERROR, "server_error") };
        pending.retain(|_, entry| entry.created.elapsed() < CODE_TTL);
        if pending.len() >= MAX_CODES {
            return error(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable");
        }
        pending.insert(
            code.clone(),
            Pending {
                redirect_uri: redirect_uri.to_owned(),
                challenge: challenge.to_owned(),
                nonce: nonce.to_owned(),
                persona,
                created: Instant::now(),
            },
        );
    }
    let query = url::form_urlencoded::Serializer::new(String::new()).append_pair("code", &code).append_pair("state", state).finish();
    let redirect = format!("{redirect_uri}?{query}");
    (StatusCode::FOUND, [(header::LOCATION, redirect.as_str()), (header::CACHE_CONTROL, "no-store")]).into_response()
}

async fn token(State(issuer): State<Arc<Issuer>>, Form(fields): Form<Fields>) -> Response {
    let redirect_uri = field(&fields, "redirect_uri");
    if field(&fields, "grant_type") != "authorization_code" || !issuer.redirect.accepts(redirect_uri) {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    }
    if field(&fields, "client_id") != CLIENT {
        return error(StatusCode::BAD_REQUEST, "invalid_client");
    }
    let verifier = field(&fields, "code_verifier");
    if !(43..=128).contains(&verifier.len()) || !verifier.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b)) {
        return error(StatusCode::BAD_REQUEST, "invalid_grant");
    }
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let pending = {
        let Ok(mut pending) = issuer.pending.lock() else { return error(StatusCode::INTERNAL_SERVER_ERROR, "server_error") };
        pending.retain(|_, entry| entry.created.elapsed() < CODE_TTL);
        let code = field(&fields, "code");
        if !pending.get(code).is_some_and(|entry| entry.redirect_uri == redirect_uri && entry.challenge == challenge) {
            return error(StatusCode::BAD_REQUEST, "invalid_grant");
        }
        pending.remove(code)
    };
    let Some(pending) = pending else { return error(StatusCode::BAD_REQUEST, "invalid_grant") };
    let (Ok(id_token), Ok(access_token)) = (issuer.id_token(&pending.nonce, pending.persona), random_id()) else {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "server_error");
    };
    (
        [(header::CACHE_CONTROL, "no-store"), (header::PRAGMA, "no-cache")],
        Json(json!({
            "token_type": "Bearer", "id_token": id_token, "access_token": access_token, "expires_in": TOKEN_TTL,
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
    use axum::body::to_bytes;

    const REDIRECT: &str = "http://127.0.0.1:19051/callback";
    const VERIFIER: &str = "a123456789012345678901234567890123456789012";

    fn fields(pairs: &[(&str, &str)]) -> Fields {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn authorization(challenge: &str, redirect: &str) -> Query<Fields> {
        Query(fields(&[
            ("client_id", CLIENT),
            ("redirect_uri", redirect),
            ("response_type", "code"),
            ("scope", "openid email"),
            ("state", "callback state + ?"),
            ("nonce", "org-specific-enrollment-nonce"),
            ("code_challenge_method", "S256"),
            ("code_challenge", challenge),
            ("login_hint", "member@org.example.test"),
        ]))
    }

    fn exchange_at(code: &str, verifier: &str, redirect: &str) -> Form<Fields> {
        Form(fields(&[
            ("grant_type", "authorization_code"),
            ("client_id", CLIENT),
            ("redirect_uri", redirect),
            ("code", code),
            ("code_verifier", verifier),
        ]))
    }

    fn exchange(code: &str, verifier: &str) -> Form<Fields> {
        exchange_at(code, verifier, REDIRECT)
    }

    #[test]
    fn only_disposable_loopback_callbacks() {
        for url in [
            "http://127.0.0.1:7420/callback",
            "http://127.0.0.1:7421/callback",
            "http://127.0.0.1/callback",
            "http://localhost:19051/callback",
            "http://example.test:19051/callback",
            "http://127.0.0.1:19051/callback#fragment",
            "http://127.0.0.1:19051/callback?code=already-present",
        ] {
            assert!(callback(url).is_err(), "accepted a callback outside fixture policy: {url}");
        }
        assert!(callback(REDIRECT).is_ok());
    }

    #[tokio::test]
    async fn apple_sign_in_redirects_and_exchanges_only_at_the_exact_fixture_callback() {
        const CALLBACK: &str = "com.googleusercontent.apps.claktory-qa:/oauth2redirect";
        for other in [
            "com.googleusercontent.apps.claktory-qa:/oauth2redirect?state=existing",
            "com.googleusercontent.apps.claktory-qa:/oauth2redirect#fragment",
            "com.googleusercontent.apps.claktory-qa:/other",
            "com.googleusercontent.apps.claktory-qa://oauth2redirect",
            "com.googleusercontent.apps.other:/oauth2redirect",
        ] {
            assert!(callback(other).is_err(), "accepted a different Apple callback: {other}");
        }
        let issuer = Arc::new(Issuer::new("http://127.0.0.1:19050".into(), callback(CALLBACK).unwrap()).unwrap());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER));
        assert_eq!(authorize(State(issuer.clone()), authorization(&challenge, REDIRECT)).await.status(), StatusCode::BAD_REQUEST);
        let response = authorize(State(issuer.clone()), authorization(&challenge, CALLBACK)).await;
        assert_eq!(response.status(), StatusCode::FOUND);
        let (location, query) = response.headers()[header::LOCATION].to_str().unwrap().split_once('?').unwrap();
        assert_eq!(location, CALLBACK);
        let params: Fields = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
        assert_eq!(params["state"], "callback state + ?");
        let code = &params["code"];
        assert_eq!(token(State(issuer.clone()), exchange(code, VERIFIER)).await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(token(State(issuer), exchange_at(code, VERIFIER, CALLBACK)).await.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn ephemeral_loopback_rejects_other_origins_and_paths() {
        let issuer = Arc::new(Issuer::new("http://127.0.0.1:19050".into(), callback(EPHEMERAL_CALLBACK).unwrap()).unwrap());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER));
        for redirect in [
            EPHEMERAL_CALLBACK,
            APPLE_CALLBACK,
            REDIRECT,
            "http://127.0.0.1/oauth2redirect",
            "https://127.0.0.1:19051/oauth2redirect",
            "http://localhost:19051/oauth2redirect",
            "http://127.0.0.2:19051/oauth2redirect",
            "http://user@127.0.0.1:19051/oauth2redirect",
            "http://127.0.0.1:19051/oauth2redirect?state=existing",
            "http://127.0.0.1:19051/oauth2redirect#fragment",
            "http://127.0.0.1:65536/oauth2redirect",
        ] {
            let response = authorize(State(issuer.clone()), authorization(&challenge, redirect)).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "accepted {redirect}");
            assert!(!response.headers().contains_key(header::LOCATION));
        }
    }

    #[tokio::test]
    async fn ephemeral_loopback_code_can_only_be_redeemed_once_at_its_own_port() {
        const FIRST: &str = "http://127.0.0.1:19051/oauth2redirect";
        const SECOND: &str = "http://127.0.0.1:80/oauth2redirect";
        let issuer = Arc::new(Issuer::new("http://127.0.0.1:19050".into(), callback(EPHEMERAL_CALLBACK).unwrap()).unwrap());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER));
        let mut codes = Vec::new();
        for redirect in [FIRST, SECOND] {
            let response = authorize(State(issuer.clone()), authorization(&challenge, redirect)).await;
            assert_eq!(response.status(), StatusCode::FOUND);
            let (location, query) = response.headers()[header::LOCATION].to_str().unwrap().split_once('?').unwrap();
            assert_eq!(location, redirect);
            let mut params: Fields = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
            assert_eq!(params["state"], "callback state + ?");
            codes.push(params.remove("code").unwrap());
        }
        for (code, redirect, other) in [(&codes[0], FIRST, SECOND), (&codes[1], SECOND, FIRST)] {
            assert_eq!(token(State(issuer.clone()), exchange_at(code, VERIFIER, other)).await.status(), StatusCode::BAD_REQUEST);
            assert_eq!(token(State(issuer.clone()), exchange_at(code, VERIFIER, redirect)).await.status(), StatusCode::OK);
            assert_eq!(token(State(issuer.clone()), exchange_at(code, VERIFIER, redirect)).await.status(), StatusCode::BAD_REQUEST);
        }
    }

    #[tokio::test]
    async fn code_is_bound_to_callback_and_pkce_and_redeemed_once() {
        let issuer = Arc::new(Issuer::new("http://127.0.0.1:19050".into(), callback(REDIRECT).unwrap()).unwrap());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER));
        let response = authorize(State(issuer.clone()), authorization(&challenge, "http://127.0.0.1:19051/other")).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(!response.headers().contains_key(header::LOCATION));
        let response = authorize(State(issuer.clone()), authorization(&challenge, REDIRECT)).await;
        assert_eq!(response.status(), StatusCode::FOUND);
        let location = Url::parse(response.headers()[header::LOCATION].to_str().unwrap()).unwrap();
        assert_eq!(location.path(), "/callback");
        let params: Fields = location.query_pairs().into_owned().collect();
        assert_eq!(params["state"], "callback state + ?");
        let code = &params["code"];

        let response = token(State(issuer.clone()), exchange_at(code, VERIFIER, "http://127.0.0.1:19051/other")).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let response = token(State(issuer.clone()), exchange(code, &"b".repeat(43))).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let response = token(State(issuer.clone()), exchange(code, VERIFIER)).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let response_body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        let jwt = response_body["id_token"].as_str().unwrap();
        let (signed, signature) = jwt.rsplit_once('.').unwrap();
        let (header, claims) = signed.split_once('.').unwrap();
        let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).unwrap()).unwrap();
        let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).unwrap()).unwrap();
        let Json(jwks) = jwks(State(issuer.clone())).await;
        let jwk = &jwks["keys"][0];
        assert_eq!(header["kid"], jwk["kid"]);
        let public = RsaPublicKeyComponents {
            n: URL_SAFE_NO_PAD.decode(jwk["n"].as_str().unwrap()).unwrap(),
            e: URL_SAFE_NO_PAD.decode(jwk["e"].as_str().unwrap()).unwrap(),
        };
        assert!(public.verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &URL_SAFE_NO_PAD.decode(signature).unwrap()).is_ok());
        assert_eq!(claims["iss"], issuer.url);
        assert_eq!(claims["aud"], CLIENT);
        assert_eq!(claims["email"], "member@org.example.test");
        assert_eq!(claims["nonce"], "org-specific-enrollment-nonce");
        let response = token(State(issuer.clone()), exchange(code, VERIFIER)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}
