//! End-to-end account flows against a local fake server (no internet).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hermes_auth::{
    AccountManager, AccountStatus, AuthConfig, AuthError, DeviceFlowTiming, Endpoints, LoginStep, MemoryTokenStore,
    NoProgress, SkinProblem, SkinVariant, TokenStore, XboxErrorKind,
};
use hermes_core::{AccountKind, Locale, Localize};
use hermes_net::{HttpClient, HttpClientConfig};
use hermes_store::DataDirs;
use serde_json::json;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{body_partial_json, body_string_contains, header, header_regex, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PROFILE_ID: &str = "069a79f444e94726a5befca90e38aaf5";

struct Env {
    server: MockServer,
    manager: AccountManager,
    tokens: Arc<MemoryTokenStore>,
    dir: tempfile::TempDir,
}

fn config(server: &MockServer, client_id: bool) -> AuthConfig {
    let mut cfg = AuthConfig::default();
    if client_id {
        cfg = cfg.with_client_id("00000000-test-client");
    }
    cfg.endpoints = Endpoints::local(&server.uri());
    cfg.device = DeviceFlowTiming { min_interval: Duration::ZERO, slow_down_step: Duration::from_millis(10) };
    cfg.loopback_timeout = Duration::from_secs(10);
    cfg
}

async fn env_with(cfg: impl FnOnce(&MockServer) -> AuthConfig) -> Env {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let tokens = Arc::new(MemoryTokenStore::new());
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let manager = AccountManager::open(&DataDirs::at(dir.path()), http, cfg(&server), tokens.clone()).unwrap();
    Env { server, manager, tokens, dir }
}

async fn env() -> Env {
    env_with(|s| config(s, true)).await
}

fn token_ok(access: &str, refresh: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "token_type": "Bearer", "scope": "XboxLive.signin offline_access", "expires_in": 3600,
        "access_token": access, "refresh_token": refresh
    }))
}

fn oauth_err(code: &str) -> ResponseTemplate {
    ResponseTemplate::new(400).set_body_json(json!({ "error": code, "error_description": "test" }))
}

fn profile_json(skin_url: &str) -> serde_json::Value {
    json!({
        "id": PROFILE_ID, "name": "Notch",
        "skins": [{ "id": "s1", "state": "ACTIVE", "url": skin_url, "variant": "CLASSIC" }],
        "capes": [{ "id": "cape-1", "state": "ACTIVE", "url": "http://textures.minecraft.net/texture/cape", "alias": "Migrator" }]
    })
}

/// Xbox Live + XSTS mocks for the MSA access token `msa_access`.
async fn mount_xbox(server: &MockServer, msa_access: &str) {
    Mock::given(method("POST"))
        .and(path("/user/authenticate"))
        .and(body_partial_json(json!({
            "Properties": { "AuthMethod": "RPS", "RpsTicket": format!("d={msa_access}") },
            "RelyingParty": "http://auth.xboxlive.com"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "IssueInstant": "2026-01-01T00:00:00Z", "NotAfter": "2026-01-15T00:00:00Z",
            "Token": "xbl-token", "DisplayClaims": { "xui": [{ "uhs": "uhs1" }] }
        })))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/xsts/authorize"))
        .and(body_partial_json(json!({
            "Properties": { "SandboxId": "RETAIL", "UserTokens": ["xbl-token"] },
            "RelyingParty": "rp://api.minecraftservices.com/"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "Token": "xsts-token", "DisplayClaims": { "xui": [{ "uhs": "uhs1" }] }
        })))
        .mount(server)
        .await;
}

fn mc_login(token: &str, expires_in: i64) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "username": "internal-id", "access_token": token, "token_type": "Bearer", "expires_in": expires_in
    }))
}

/// Minecraft services mocks accepting any bearer token.
async fn mount_minecraft(server: &MockServer, mc_token: &str, expires_in: i64) {
    Mock::given(method("POST"))
        .and(path("/authentication/login_with_xbox"))
        .and(body_partial_json(json!({ "identityToken": "XBL3.0 x=uhs1;xsts-token" })))
        .respond_with(mc_login(mc_token, expires_in))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/entitlements/mcstore"))
        .and(header_regex("Authorization", "^Bearer mc-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [{ "name": "product_minecraft", "signature": "x" }, { "name": "game_minecraft", "signature": "y" }],
            "signature": "z", "keyId": "1"
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/minecraft/profile"))
        .and(header_regex("Authorization", "^Bearer mc-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(profile_json("http://textures.minecraft.net/texture/a")))
        .mount(server)
        .await;
}

/// Device code endpoint returning an immediately-pollable code.
async fn mount_device_code(server: &MockServer, expires_in: u64) {
    Mock::given(method("POST"))
        .and(path("/consumers/oauth2/v2.0/devicecode"))
        .and(body_string_contains("client_id=00000000-test-client"))
        .and(body_string_contains("scope=XboxLive.signin+offline_access"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": "dev-code", "user_code": "ABCD-EFGH", "verification_uri": "https://www.microsoft.com/link",
            "expires_in": expires_in, "interval": 0, "message": "Go to the page"
        })))
        .mount(server)
        .await;
}

/// Full successful login through the device code flow.
async fn device_login(e: &Env) -> Result<hermes_core::AccountRef, AuthError> {
    let login = e.manager.begin_device_login().await?;
    e.manager.login_with_device(login, &NoProgress, CancellationToken::new()).await
}

async fn mount_device_success(server: &MockServer, refresh: &str) {
    mount_device_code(server, 900).await;
    Mock::given(method("POST"))
        .and(path("/consumers/oauth2/v2.0/token"))
        .and(body_string_contains("device_code=dev-code"))
        .respond_with(token_ok("msa-access", refresh))
        .mount(server)
        .await;
}

fn accounts_json(e: &Env) -> String {
    std::fs::read_to_string(e.dir.path().join("accounts.json")).unwrap()
}

// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn browser_pkce_login_full_chain() {
    let e = env().await;
    mount_xbox(&e.server, "msa-access").await;
    mount_minecraft(&e.server, "mc-token-1", 86_400).await;
    Mock::given(method("POST"))
        .and(path("/consumers/oauth2/v2.0/token"))
        .and(body_string_contains("grant_type=authorization_code"))
        .and(body_string_contains("code=the-code"))
        .and(body_string_contains("code_verifier="))
        .and(body_string_contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A"))
        .respond_with(token_ok("msa-access", "rt-1"))
        .expect(1)
        .mount(&e.server)
        .await;

    let login = e.manager.begin_browser_login(Locale::PtBr).await.unwrap();
    let url = url::Url::parse(login.authorize_url()).unwrap();
    let q: std::collections::HashMap<String, String> = url.query_pairs().into_owned().collect();
    assert!(url.path().ends_with("/consumers/oauth2/v2.0/authorize"));
    assert_eq!(q["client_id"], "00000000-test-client");
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["scope"], "XboxLive.signin offline_access");
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["prompt"], "select_account");
    assert!(q["code_challenge"].len() == 43);
    assert!(q["redirect_uri"].starts_with("http://127.0.0.1:"));
    let state = q["state"].clone();
    let redirect = login.redirect_uri().to_owned();

    let steps = Arc::new(Mutex::new(Vec::new()));
    let s2 = steps.clone();
    let progress = move |s: LoginStep| s2.lock().unwrap().push(s);

    let browser = async {
        let client = reqwest::Client::new();
        // A request with the wrong state is ignored (CSRF), login keeps waiting.
        let r = client.get(format!("{redirect}/?code=evil&state=wrong")).send().await.unwrap();
        assert_eq!(r.status(), 404);
        let r = client.get(format!("{redirect}/?code=the-code&state={state}")).send().await.unwrap();
        assert_eq!(r.status(), 200);
        let html = r.text().await.unwrap();
        assert!(html.contains("Login concluído"), "{html}");
    };
    let (account, ()) = tokio::join!(e.manager.login_with_browser(login, &progress, CancellationToken::new()), browser);
    let account = account.unwrap();

    assert_eq!(account.kind, AccountKind::Microsoft);
    assert_eq!(account.profile.name, "Notch");
    assert_eq!(account.profile.uuid.simple().to_string(), PROFILE_ID);
    assert_eq!(
        *steps.lock().unwrap(),
        [LoginStep::Browser, LoginStep::XboxLive, LoginStep::Minecraft, LoginStep::Profile, LoginStep::Done]
    );
    let refresh_key = format!("hermes:{}:msa_refresh", account.id);
    assert_eq!(e.tokens.get(&refresh_key).unwrap().unwrap().expose(), "rt-1");

    // Metadata on disk never contains tokens.
    let json = accounts_json(&e);
    assert!(json.contains("Notch"));
    for secret in ["rt-1", "mc-token-1", "msa-access", "xsts-token", "xbl-token"] {
        assert!(!json.contains(secret), "{secret} leaked to accounts.json");
    }
    assert_eq!(e.manager.default_account().unwrap().id, account.id);

    // Valid token: ensure_fresh does not hit the network.
    let session = e.manager.ensure_fresh(&account.id).await.unwrap();
    assert_eq!(session.access_token.expose(), "mc-token-1");
    assert!(!format!("{session:?}").contains("mc-token-1"));
}

#[tokio::test]
async fn browser_login_cancel_and_access_denied() {
    let e = env().await;
    let login = e.manager.begin_browser_login(Locale::EnUs).await.unwrap();
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        c2.cancel();
    });
    let err = e.manager.login_with_browser(login, &NoProgress, cancel).await.unwrap_err();
    assert!(matches!(err, AuthError::Cancelled), "{err:?}");

    let login = e.manager.begin_browser_login(Locale::EnUs).await.unwrap();
    let state: String = url::Url::parse(login.authorize_url())
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .unwrap();
    let redirect = login.redirect_uri().to_owned();
    let browser = async {
        let r = reqwest::get(format!("{redirect}/?error=access_denied&state={state}")).await.unwrap();
        assert!(r.text().await.unwrap().contains("Login failed"));
    };
    let (res, ()) = tokio::join!(e.manager.login_with_browser(login, &NoProgress, CancellationToken::new()), browser);
    assert!(matches!(res, Err(AuthError::AccessDenied)));
}

#[tokio::test]
async fn missing_client_id_disables_microsoft() {
    let e = env_with(|s| config(s, false)).await;
    assert!(!e.manager.microsoft_available());
    let err = e.manager.begin_browser_login(Locale::EnUs).await.unwrap_err();
    assert!(matches!(err, AuthError::MicrosoftUnavailable));
    assert_eq!(err.message().id, "auth-microsoft-unavailable");
    assert!(matches!(e.manager.begin_device_login().await, Err(AuthError::MicrosoftUnavailable)));
}

#[tokio::test]
async fn device_flow_pending_slow_down_then_success() {
    let e = env().await;
    mount_xbox(&e.server, "msa-access").await;
    mount_minecraft(&e.server, "mc-token-1", 86_400).await;
    mount_device_code(&e.server, 900).await;
    let token = || {
        Mock::given(method("POST"))
            .and(path("/consumers/oauth2/v2.0/token"))
            .and(body_string_contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"))
            .and(body_string_contains("device_code=dev-code"))
    };
    token().respond_with(oauth_err("authorization_pending")).up_to_n_times(1).with_priority(1).mount(&e.server).await;
    token().respond_with(oauth_err("slow_down")).up_to_n_times(1).with_priority(2).mount(&e.server).await;
    token().respond_with(token_ok("msa-access", "rt-1")).with_priority(3).expect(1).mount(&e.server).await;

    let login = e.manager.begin_device_login().await.unwrap();
    assert_eq!(login.user_code, "ABCD-EFGH");
    assert_eq!(login.verification_uri, "https://www.microsoft.com/link");
    assert_eq!(login.expires_in, Duration::from_secs(900));
    let account = e.manager.login_with_device(login, &NoProgress, CancellationToken::new()).await.unwrap();
    assert_eq!(account.profile.name, "Notch");
}

#[tokio::test]
async fn device_flow_expired() {
    let e = env().await;
    mount_device_code(&e.server, 900).await;
    Mock::given(method("POST"))
        .and(path("/consumers/oauth2/v2.0/token"))
        .respond_with(oauth_err("expired_token"))
        .mount(&e.server)
        .await;
    assert!(matches!(device_login(&e).await, Err(AuthError::DeviceCodeExpired)));

    let e = env().await;
    mount_device_code(&e.server, 0).await;
    assert!(matches!(device_login(&e).await, Err(AuthError::DeviceCodeExpired)));

    let e = env().await;
    mount_device_code(&e.server, 900).await;
    Mock::given(method("POST"))
        .and(path("/consumers/oauth2/v2.0/token"))
        .respond_with(oauth_err("authorization_declined"))
        .mount(&e.server)
        .await;
    assert!(matches!(device_login(&e).await, Err(AuthError::AccessDenied)));
}

#[tokio::test]
async fn xsts_errors_are_mapped() {
    for (xerr, kind) in [
        (2148916233u64, XboxErrorKind::NoXboxProfile),
        (2148916235, XboxErrorKind::CountryUnavailable),
        (2148916236, XboxErrorKind::AgeVerificationRequired),
        (2148916238, XboxErrorKind::ChildNotInFamily),
    ] {
        let e = env().await;
        mount_device_success(&e.server, "rt-1").await;
        Mock::given(method("POST"))
            .and(path("/user/authenticate"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "Token": "xbl-token", "DisplayClaims": { "xui": [{ "uhs": "uhs1" }] }
            })))
            .mount(&e.server)
            .await;
        Mock::given(method("POST"))
            .and(path("/xsts/authorize"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "Identity": "0", "XErr": xerr, "Message": "", "Redirect": "https://start.ui.xboxlive.com/x"
            })))
            .mount(&e.server)
            .await;
        let err = device_login(&e).await.unwrap_err();
        let AuthError::Xbox(x) = &err else { panic!("{err:?}") };
        assert_eq!(x.kind, kind);
        assert_eq!(x.link().as_deref(), Some("https://start.ui.xboxlive.com/x"));
        assert_eq!(err.message().id, kind.message_id());
        assert!(e.manager.accounts().is_empty());
        assert!(e.tokens.keys().is_empty(), "no token stored on failed login");
    }
}

#[tokio::test]
async fn login_with_xbox_403_means_app_not_approved() {
    let e = env().await;
    mount_device_success(&e.server, "rt-1").await;
    mount_xbox(&e.server, "msa-access").await;
    Mock::given(method("POST"))
        .and(path("/authentication/login_with_xbox"))
        .respond_with(
            ResponseTemplate::new(403).set_body_string("Invalid app registration, see https://aka.ms/AppRegInfo"),
        )
        .mount(&e.server)
        .await;
    assert!(matches!(device_login(&e).await, Err(AuthError::AppNotApproved)));
}

#[tokio::test]
async fn missing_profile_with_entitlements_is_no_profile() {
    let e = env().await;
    mount_device_success(&e.server, "rt-1").await;
    mount_xbox(&e.server, "msa-access").await;
    Mock::given(method("POST"))
        .and(path("/authentication/login_with_xbox"))
        .respond_with(mc_login("mc-token-1", 86_400))
        .mount(&e.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/entitlements/mcstore"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "items": [{ "name": "game_minecraft" }] })))
        .mount(&e.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/minecraft/profile"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "error": "NOT_FOUND" })))
        .mount(&e.server)
        .await;
    assert!(matches!(device_login(&e).await, Err(AuthError::NoProfile)));
}

#[tokio::test]
async fn bedrock_ownership_follows_the_entitlements() {
    for (items, expected) in [
        (json!([{ "name": "game_minecraft" }, { "name": "game_minecraft_bedrock" }]), Some(true)),
        // An empty list proves nothing (some licenses do not show up).
        (json!([]), None),
    ] {
        let e = env().await;
        mount_device_success(&e.server, "rt-1").await;
        mount_xbox(&e.server, "msa-access").await;
        // Mounted first: it takes precedence over the Java-only list of `mount_minecraft`.
        Mock::given(method("GET"))
            .and(path("/entitlements/mcstore"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "items": items })))
            .mount(&e.server)
            .await;
        mount_minecraft(&e.server, "mc-token-1", 86_400).await;
        let account = device_login(&e).await.unwrap();
        assert_eq!(e.manager.get(&account.id).unwrap().owns_bedrock, expected);
        assert_eq!(e.manager.check_bedrock(&account.id).await.unwrap(), expected);
    }
}

#[tokio::test]
async fn ensure_fresh_refreshes_once_and_rotates_refresh_token() {
    let e = env().await;
    mount_device_success(&e.server, "rt-1").await;
    mount_xbox(&e.server, "msa-access").await;
    mount_xbox(&e.server, "msa-access-2").await;
    // First login gets a token that expires in 60 s (< 5 min margin); the refresh gets a long one.
    Mock::given(method("POST"))
        .and(path("/authentication/login_with_xbox"))
        .respond_with(mc_login("mc-token-short", 60))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&e.server)
        .await;
    mount_minecraft(&e.server, "mc-token-long", 86_400).await;
    Mock::given(method("POST"))
        .and(path("/consumers/oauth2/v2.0/token"))
        .and(body_string_contains("grant_type=refresh_token"))
        .and(body_string_contains("refresh_token=rt-1"))
        .and(body_string_contains("client_id=00000000-test-client"))
        .respond_with(token_ok("msa-access-2", "rt-2"))
        .expect(1)
        .mount(&e.server)
        .await;

    let account = device_login(&e).await.unwrap();
    let id = account.id.clone();
    // Two concurrent callers: the per-account mutex makes only one refresh happen.
    let (a, b) = tokio::join!(e.manager.ensure_fresh(&id), e.manager.ensure_fresh(&id));
    assert_eq!(a.unwrap().access_token.expose(), "mc-token-long");
    assert_eq!(b.unwrap().access_token.expose(), "mc-token-long");
    assert_eq!(e.tokens.get(&format!("hermes:{id}:msa_refresh")).unwrap().unwrap().expose(), "rt-2");
    assert!(!accounts_json(&e).contains("rt-2"));
}

#[tokio::test]
async fn ensure_fresh_invalid_grant_requires_relogin() {
    let e = env().await;
    mount_device_success(&e.server, "rt-1").await;
    mount_xbox(&e.server, "msa-access").await;
    mount_minecraft(&e.server, "mc-token-1", 60).await;
    Mock::given(method("POST"))
        .and(path("/consumers/oauth2/v2.0/token"))
        .and(body_string_contains("grant_type=refresh_token"))
        .respond_with(oauth_err("invalid_grant"))
        .mount(&e.server)
        .await;
    let account = device_login(&e).await.unwrap();
    let err = e.manager.ensure_fresh(&account.id).await.unwrap_err();
    assert!(err.requires_relogin());
    assert_eq!(e.manager.get(&account.id).unwrap().status, AccountStatus::RequiresLogin);
}

#[tokio::test]
async fn relogin_same_profile_deduplicates_and_persists() {
    let e = env().await;
    mount_device_success(&e.server, "rt-1").await;
    mount_xbox(&e.server, "msa-access").await;
    mount_minecraft(&e.server, "mc-token-1", 86_400).await;
    let a = device_login(&e).await.unwrap();
    let b = device_login(&e).await.unwrap();
    assert_eq!(a.id, b.id);
    assert_eq!(e.manager.accounts().len(), 1);

    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let reopened =
        AccountManager::open(&DataDirs::at(e.dir.path()), http, config(&e.server, true), e.tokens.clone()).unwrap();
    assert_eq!(reopened.accounts(), e.manager.accounts());
    assert!(reopened.get(&a.id).unwrap().owns_game);
    // The fixture's entitlements list Java only.
    assert_eq!(reopened.get(&a.id).unwrap().owns_bedrock, Some(false));
}

#[tokio::test]
async fn offline_policy() {
    let e = env().await;
    assert!(matches!(e.manager.add_offline("Steve", false), Err(AuthError::OfflineNotAllowed)));
    assert!(matches!(e.manager.add_offline("x", false), Err(AuthError::InvalidOfflineName)));

    mount_device_success(&e.server, "rt-1").await;
    mount_xbox(&e.server, "msa-access").await;
    mount_minecraft(&e.server, "mc-token-1", 86_400).await;
    let msa = device_login(&e).await.unwrap();

    let off = e.manager.add_offline("Steve", false).unwrap();
    assert_eq!(off.kind, AccountKind::Offline);
    assert_eq!(off.profile.uuid.to_string(), "5627dd98-e6be-3c21-b8a8-e92344183641");
    assert_eq!(e.manager.add_offline("Steve", false).unwrap().id, off.id, "dedup by name");
    assert!(matches!(e.manager.add_offline("odd-name", false), Err(AuthError::InvalidOfflineName)));
    assert!(e.manager.add_offline("odd-name", true).is_ok());
    assert!(matches!(e.manager.ensure_fresh(&off.id).await, Err(AuthError::NotMicrosoft)));
    assert!(e.manager.offline_usable(&off.id));

    e.manager.remove(&msa.id).await.unwrap();
    assert!(e.tokens.keys().is_empty(), "secrets removed with the account");
    assert!(!e.manager.offline_usable(&off.id), "offline accounts disabled, not deleted");
    assert!(e.manager.get(&off.id).is_some());

    // Rule turned off.
    let e = env_with(|s| AuthConfig { offline_requires_owned_microsoft: false, ..config(s, true) }).await;
    assert!(e.manager.add_offline("Alex_123", false).is_ok());
}

#[tokio::test]
async fn move_account_reorders_and_persists() {
    let e = env_with(|s| AuthConfig { offline_requires_owned_microsoft: false, ..config(s, true) }).await;
    let a = e.manager.add_offline("Alpha", false).unwrap();
    let b = e.manager.add_offline("Bravo", false).unwrap();
    let c = e.manager.add_offline("Charlie", false).unwrap();
    let names = |m: &AccountManager| m.accounts().into_iter().map(|r| r.profile.name).collect::<Vec<_>>();
    assert_eq!(names(&e.manager), ["Alpha", "Bravo", "Charlie"]);

    e.manager.move_account(&c.id, 0).unwrap();
    assert_eq!(names(&e.manager), ["Charlie", "Alpha", "Bravo"]);
    e.manager.move_account(&c.id, 99).unwrap();
    assert_eq!(names(&e.manager), ["Alpha", "Bravo", "Charlie"], "clamped to the end");
    e.manager.move_account(&a.id, 1).unwrap();
    assert_eq!(names(&e.manager), ["Bravo", "Alpha", "Charlie"]);
    assert!(matches!(e.manager.move_account("missing", 0), Err(AuthError::AccountNotFound)));
    // The default account does not change with the order.
    assert_eq!(e.manager.default_account().map(|r| r.id), Some(a.id.clone()));

    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let reopened =
        AccountManager::open(&DataDirs::at(e.dir.path()), http, config(&e.server, true), e.tokens.clone()).unwrap();
    assert_eq!(names(&reopened), ["Bravo", "Alpha", "Charlie"], "order survives a restart");
    assert_eq!(reopened.get(&b.id).map(|i| i.profile.name), Some("Bravo".into()));
}

/// Raw-bytes body matcher (`body_string_contains` requires UTF-8, PNG bytes are not).
struct BytesContain(&'static [u8]);

impl wiremock::Match for BytesContain {
    fn matches(&self, request: &wiremock::Request) -> bool {
        request.body.windows(self.0.len()).any(|w| w == self.0)
    }
}

fn skin_png(w: u32, h: u32) -> Vec<u8> {
    use image::ImageEncoder;
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
        .unwrap();
    out
}

#[tokio::test]
async fn skins_and_capes() {
    let e = env().await;
    mount_device_success(&e.server, "rt-1").await;
    mount_xbox(&e.server, "msa-access").await;
    mount_minecraft(&e.server, "mc-token-1", 86_400).await;
    let id = device_login(&e).await.unwrap().id;

    Mock::given(method("POST"))
        .and(path("/minecraft/profile/skins"))
        .and(header("Authorization", "Bearer mc-token-1"))
        .and(header_regex("Content-Type", "^multipart/form-data"))
        .and(BytesContain(b"name=\"variant\"\r\n\r\nslim"))
        .and(BytesContain(b"image/png"))
        .and(BytesContain(b"\x89PNG"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(profile_json("http://textures.minecraft.net/texture/new")),
        )
        .expect(1)
        .mount(&e.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/minecraft/profile/skins"))
        .and(body_partial_json(json!({ "variant": "classic", "url": "https://example.com/skin.png" })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(profile_json("http://textures.minecraft.net/texture/url")),
        )
        .expect(1)
        .mount(&e.server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/minecraft/profile/skins/active"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(profile_json("http://textures.minecraft.net/texture/def")),
        )
        .expect(1)
        .mount(&e.server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/minecraft/profile/capes/active"))
        .and(body_partial_json(json!({ "capeId": "cape-1" })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(profile_json("http://textures.minecraft.net/texture/def")),
        )
        .mount(&e.server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/minecraft/profile/capes/active"))
        .and(body_partial_json(json!({ "capeId": "not-mine" })))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({ "errorMessage": "profile does not own cape" })))
        .mount(&e.server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/minecraft/profile/capes/active"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": PROFILE_ID, "name": "Notch" })))
        .expect(1)
        .mount(&e.server)
        .await;

    let p = e.manager.profile(&id).await.unwrap();
    assert_eq!(p.active_cape().unwrap().alias.as_deref(), Some("Migrator"));

    let p = e.manager.upload_skin(&id, skin_png(64, 64), SkinVariant::Slim).await.unwrap();
    assert!(p.active_skin().unwrap().url.ends_with("/new"));
    assert_eq!(e.manager.get(&id).unwrap().skin_url.as_deref(), Some("http://textures.minecraft.net/texture/new"));

    // Invalid PNG never reaches the server (the multipart mock expects exactly one call).
    let err = e.manager.upload_skin(&id, skin_png(128, 128), SkinVariant::Classic).await.unwrap_err();
    assert!(matches!(err, AuthError::InvalidSkin(SkinProblem::BadDimensions { .. })));

    e.manager.set_skin_url(&id, "https://example.com/skin.png", SkinVariant::Classic).await.unwrap();
    assert!(matches!(
        e.manager.set_skin_url(&id, "file:///etc/passwd", SkinVariant::Classic).await,
        Err(AuthError::InvalidSkin(SkinProblem::BadUrl))
    ));
    e.manager.reset_skin(&id).await.unwrap();
    e.manager.set_cape(&id, "cape-1").await.unwrap();
    assert!(matches!(e.manager.set_cape(&id, "not-mine").await, Err(AuthError::CapeNotOwned)));
    let p = e.manager.hide_cape(&id).await.unwrap();
    assert!(p.active_cape().is_none());
}
