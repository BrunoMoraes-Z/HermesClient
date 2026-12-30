//! Xbox Live → XSTS → `login_with_xbox` → entitlements → profile (docs/03 §1.4) and the
//! skins/capes API (docs/03 §2.1).

use hermes_core::SecretString;
use hermes_net::{HttpClient, NetError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::config::Endpoints;
use crate::error::{AuthError, Result, SkinProblem, XboxError};
use crate::progress::{LoginProgress, LoginStep};

// ---------------------------------------------------------------------------------------------
// Public profile types
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SkinVariant {
    #[serde(rename = "CLASSIC", alias = "classic")]
    Classic,
    #[serde(rename = "SLIM", alias = "slim")]
    Slim,
}

impl SkinVariant {
    /// Form used when sending (`classic`/`slim`, lowercase).
    pub fn as_api_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Slim => "slim",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TextureState {
    Active,
    Inactive,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skin {
    pub id: String,
    pub state: TextureState,
    pub url: String,
    #[serde(default)]
    pub variant: Option<SkinVariant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cape {
    pub id: String,
    pub state: TextureState,
    pub url: String,
    #[serde(default)]
    pub alias: Option<String>,
}

/// Java profile (`GET /minecraft/profile`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinecraftProfile {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub skins: Vec<Skin>,
    #[serde(default)]
    pub capes: Vec<Cape>,
}

impl MinecraftProfile {
    pub fn active_skin(&self) -> Option<&Skin> {
        self.skins.iter().find(|s| s.state == TextureState::Active)
    }
    pub fn active_cape(&self) -> Option<&Cape> {
        self.capes.iter().find(|c| c.state == TextureState::Active)
    }
    pub fn player_profile(&self) -> hermes_core::PlayerProfile {
        hermes_core::PlayerProfile { uuid: self.id, name: self.name.clone() }
    }
}

// ---------------------------------------------------------------------------------------------
// Login chain
// ---------------------------------------------------------------------------------------------

pub(crate) struct McLogin {
    pub access_token: SecretString,
    pub expires_at: OffsetDateTime,
    pub profile: MinecraftProfile,
    pub owns_game: bool,
    /// Bedrock Edition ownership according to the entitlements (`None` = they say nothing).
    pub owns_bedrock: Option<bool>,
}

#[derive(Deserialize)]
struct XboxTokenResponse {
    #[serde(rename = "Token")]
    token: SecretString,
    #[serde(rename = "DisplayClaims")]
    display_claims: DisplayClaims,
}

#[derive(Deserialize)]
struct DisplayClaims {
    xui: Vec<Xui>,
}

#[derive(Deserialize)]
struct Xui {
    uhs: String,
}

impl XboxTokenResponse {
    fn uhs(&self) -> Result<&str> {
        self.display_claims
            .xui
            .first()
            .map(|x| x.uhs.as_str())
            .ok_or_else(|| AuthError::InvalidResponse("Xbox Live returned no user hash".into()))
    }
}

#[derive(Deserialize)]
struct XErrBody {
    #[serde(rename = "XErr")]
    xerr: u64,
    #[serde(rename = "Redirect", default)]
    redirect: Option<String>,
}

fn xbox_error(e: NetError) -> AuthError {
    if let NetError::Status { body, .. } = &e
        && let Ok(b) = serde_json::from_str::<XErrBody>(body)
    {
        let err = XboxError::new(b.xerr, b.redirect.filter(|r| !r.is_empty()));
        tracing::warn!(xerr = err.xerr, hex = %format!("{:#X}", err.xerr), "XSTS refused the login");
        return AuthError::Xbox(err);
    }
    AuthError::Net(e)
}

fn mc_error(e: NetError) -> AuthError {
    match &e {
        NetError::Status { status: 429, .. } => AuthError::RateLimited,
        NetError::Status { status: 401, .. } => AuthError::ReloginRequired,
        _ => AuthError::Net(e),
    }
}

const JSON_HEADERS: [(&str, &str); 1] = [("Accept", "application/json")];

/// Runs the whole chain starting from the MSA access token.
pub(crate) async fn login_chain(
    http: &HttpClient,
    ep: &Endpoints,
    msa_access_token: &SecretString,
    progress: &dyn LoginProgress,
) -> Result<McLogin> {
    progress.step(LoginStep::XboxLive);
    let rps = format!("d={}", msa_access_token.expose());
    let body = json!({
        "Properties": { "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": rps },
        "RelyingParty": "http://auth.xboxlive.com",
        "TokenType": "JWT"
    });
    drop(rps);
    let xbl: XboxTokenResponse =
        http.post_json(&ep.xbl_authenticate, &body, &JSON_HEADERS).await.map_err(xbox_error)?;
    drop(body);
    let xbl_uhs = xbl.uhs()?.to_owned();

    let body = json!({
        "Properties": { "SandboxId": "RETAIL", "UserTokens": [xbl.token.expose()] },
        "RelyingParty": "rp://api.minecraftservices.com/",
        "TokenType": "JWT"
    });
    let xsts: XboxTokenResponse = http.post_json(&ep.xsts_authorize, &body, &JSON_HEADERS).await.map_err(xbox_error)?;
    drop(body);
    let uhs = xsts.uhs()?;
    if uhs != xbl_uhs {
        return Err(AuthError::InvalidResponse("XSTS user hash differs from Xbox Live".into()));
    }

    progress.step(LoginStep::Minecraft);
    #[derive(Deserialize)]
    struct McLoginResponse {
        access_token: SecretString,
        expires_in: i64,
    }
    let body = json!({ "identityToken": format!("XBL3.0 x={uhs};{}", xsts.token.expose()) });
    let mc: McLoginResponse =
        http.post_json(&ep.mc("/authentication/login_with_xbox"), &body, &JSON_HEADERS).await.map_err(|e| match e {
            NetError::Status { status: 403, .. } => AuthError::AppNotApproved,
            other => mc_error(other),
        })?;
    drop(body);
    let expires_at = OffsetDateTime::now_utc() + time::Duration::seconds(mc.expires_in.clamp(60, 7 * 86_400));

    let owned = entitlements(http, ep, &mc.access_token).await?;

    progress.step(LoginStep::Profile);
    let profile = match fetch_profile(http, ep, &mc.access_token).await {
        Ok(p) => p,
        Err(AuthError::Net(NetError::Status { status: 404, .. })) => {
            return Err(if owned.any { AuthError::NoProfile } else { AuthError::NoGame });
        }
        Err(e) => return Err(e),
    };
    // An existing profile is the most reliable ownership signal (Game Pass may have no entitlements).
    Ok(McLogin { access_token: mc.access_token, expires_at, profile, owns_game: true, owns_bedrock: owned.bedrock })
}

/// What `/entitlements/mcstore` says about the account.
pub(crate) struct Owned {
    /// The list is not empty.
    pub any: bool,
    /// Bedrock Edition. `None` when the list is empty (some licenses, e.g. Game Pass, may not
    /// show up there, so an empty list proves nothing).
    pub bedrock: Option<bool>,
}

/// Item names of a Bedrock Edition license, as documented by the community (docs/03 §1.4).
const BEDROCK_ITEMS: [&str; 2] = ["product_minecraft_bedrock", "game_minecraft_bedrock"];

pub(crate) async fn entitlements(http: &HttpClient, ep: &Endpoints, token: &SecretString) -> Result<Owned> {
    #[derive(Deserialize)]
    struct Entitlements {
        #[serde(default)]
        items: Vec<serde_json::Value>,
    }
    let auth = bearer(token);
    let e: Entitlements = http
        .get_json_with_headers(&ep.mc("/entitlements/mcstore"), &[("Authorization", &auth), JSON_HEADERS[0]])
        .await
        .map_err(mc_error)?;
    let bedrock = (!e.items.is_empty()).then(|| {
        e.items.iter().any(|i| i.get("name").and_then(|n| n.as_str()).is_some_and(|n| BEDROCK_ITEMS.contains(&n)))
    });
    Ok(Owned { any: !e.items.is_empty(), bedrock })
}

fn bearer(token: &SecretString) -> String {
    format!("Bearer {}", token.expose())
}

pub(crate) async fn fetch_profile(http: &HttpClient, ep: &Endpoints, token: &SecretString) -> Result<MinecraftProfile> {
    let auth = bearer(token);
    http.get_json_with_headers(&ep.mc("/minecraft/profile"), &[("Authorization", &auth), JSON_HEADERS[0]])
        .await
        .map_err(|e| match e {
            NetError::Status { status: 404, .. } => AuthError::Net(e),
            other => mc_error(other),
        })
}

// ---------------------------------------------------------------------------------------------
// Skins and capes
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum ProfileOp {
    Skin,
    Cape,
}

#[derive(Deserialize)]
struct ServiceError {
    #[serde(rename = "errorMessage", default)]
    error_message: Option<String>,
}

async fn send_profile_request(
    http: &HttpClient,
    req: reqwest::RequestBuilder,
    url: &str,
    op: ProfileOp,
) -> Result<MinecraftProfile> {
    let resp = req
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| AuthError::Net(NetError::Request { url: url.to_owned(), source: e }))?;
    let status = resp.status().as_u16();
    let limit = http.config().max_body_bytes.min(4 * 1024 * 1024);
    if resp.content_length().is_some_and(|l| l > limit) {
        return Err(AuthError::Net(NetError::TooLarge { url: url.to_owned(), limit }));
    }
    let bytes = resp.bytes().await.map_err(|e| AuthError::Net(NetError::Request { url: url.to_owned(), source: e }))?;
    if bytes.len() as u64 > limit {
        return Err(AuthError::Net(NetError::TooLarge { url: url.to_owned(), limit }));
    }
    if !(200..300).contains(&status) {
        let message = serde_json::from_slice::<ServiceError>(&bytes).ok().and_then(|e| e.error_message);
        return Err(match (status, op) {
            (400, ProfileOp::Cape) => AuthError::CapeNotOwned,
            (400, ProfileOp::Skin) => AuthError::InvalidSkin(SkinProblem::Rejected(message.unwrap_or_default())),
            _ => mc_error(NetError::Status {
                url: url.to_owned(),
                status,
                body: String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).into_owned(),
            }),
        });
    }
    serde_json::from_slice(&bytes).map_err(|e| AuthError::Net(NetError::Decode { url: url.to_owned(), source: e }))
}

pub(crate) async fn upload_skin(
    http: &HttpClient,
    ep: &Endpoints,
    token: &SecretString,
    png: Vec<u8>,
    variant: SkinVariant,
) -> Result<MinecraftProfile> {
    let url = ep.mc("/minecraft/profile/skins");
    let part = reqwest::multipart::Part::bytes(png)
        .file_name("skin.png")
        .mime_str("image/png")
        .map_err(|e| AuthError::InvalidResponse(e.to_string()))?;
    let form = reqwest::multipart::Form::new().text("variant", variant.as_api_str()).part("file", part);
    let req = http.raw().post(&url).bearer_auth(token.expose()).multipart(form);
    send_profile_request(http, req, &url, ProfileOp::Skin).await
}

pub(crate) async fn set_skin_url(
    http: &HttpClient,
    ep: &Endpoints,
    token: &SecretString,
    skin_url: &str,
    variant: SkinVariant,
) -> Result<MinecraftProfile> {
    let parsed = url::Url::parse(skin_url).map_err(|_| AuthError::InvalidSkin(SkinProblem::BadUrl))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AuthError::InvalidSkin(SkinProblem::BadUrl));
    }
    let url = ep.mc("/minecraft/profile/skins");
    let req = http
        .raw()
        .post(&url)
        .bearer_auth(token.expose())
        .json(&json!({ "variant": variant.as_api_str(), "url": parsed.as_str() }));
    send_profile_request(http, req, &url, ProfileOp::Skin).await
}

pub(crate) async fn reset_skin(http: &HttpClient, ep: &Endpoints, token: &SecretString) -> Result<MinecraftProfile> {
    let url = ep.mc("/minecraft/profile/skins/active");
    let req = http.raw().delete(&url).bearer_auth(token.expose());
    send_profile_request(http, req, &url, ProfileOp::Skin).await
}

pub(crate) async fn set_cape(
    http: &HttpClient,
    ep: &Endpoints,
    token: &SecretString,
    cape_id: &str,
) -> Result<MinecraftProfile> {
    let url = ep.mc("/minecraft/profile/capes/active");
    let req = http.raw().put(&url).bearer_auth(token.expose()).json(&json!({ "capeId": cape_id }));
    send_profile_request(http, req, &url, ProfileOp::Cape).await
}

pub(crate) async fn hide_cape(http: &HttpClient, ep: &Endpoints, token: &SecretString) -> Result<MinecraftProfile> {
    let url = ep.mc("/minecraft/profile/capes/active");
    let req = http.raw().delete(&url).bearer_auth(token.expose());
    send_profile_request(http, req, &url, ProfileOp::Cape).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_parses_api_shape() {
        let p: MinecraftProfile = serde_json::from_str(
            r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch",
            "skins":[{"id":"s1","state":"ACTIVE","url":"http://textures.minecraft.net/texture/ab","variant":"CLASSIC"}],
            "capes":[{"id":"c1","state":"INACTIVE","url":"http://textures.minecraft.net/texture/cd","alias":"Migrator"}]}"#,
        )
        .unwrap();
        assert_eq!(p.id.to_string(), "069a79f4-44e9-4726-a5be-fca90e38aaf5");
        assert_eq!(p.active_skin().unwrap().variant, Some(SkinVariant::Classic));
        assert!(p.active_cape().is_none());
        assert_eq!(SkinVariant::Slim.as_api_str(), "slim");
    }
}
