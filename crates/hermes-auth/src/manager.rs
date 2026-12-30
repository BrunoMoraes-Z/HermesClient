//! `AccountManager`: account registry (metadata in `<data>/accounts.json`, no tokens), login,
//! token renewal and skin/cape operations.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use hermes_core::{AccountKind, AccountRef, Locale, PlayerProfile, SecretString};
use hermes_net::HttpClient;
use hermes_store::DataDirs;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;

use crate::config::AuthConfig;
use crate::error::{AuthError, Result};
use crate::minecraft::{self, McLogin, MinecraftProfile, SkinVariant};
use crate::oauth::{BrowserLogin, DeviceLogin, MsaGrant, OAuthCtx};
use crate::offline::{is_valid_offline_name, offline_uuid};
use crate::progress::{LoginProgress, LoginStep, NoProgress};
use crate::skin::validate_skin_png;
use crate::token_store::{TokenStore, mc_token_key, refresh_key};

const FILE_NAME: &str = "accounts.json";
const FILE_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccountStatus {
    Ok,
    /// Refresh token invalid/revoked: the user must log in again.
    RequiresLogin,
    /// The Microsoft account does not own the game (or lost the license).
    NoGame,
}

/// Persisted account metadata. **Never** contains tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountInfo {
    pub id: String,
    pub kind: AccountKind,
    pub profile: PlayerProfile,
    pub status: AccountStatus,
    /// Game ownership verified at least once (Microsoft accounts only).
    #[serde(default)]
    pub owns_game: bool,
    /// Bedrock Edition ownership (`None` = not checked, or the services do not say).
    #[serde(default)]
    pub owns_bedrock: Option<bool>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub ownership_checked_at: Option<OffsetDateTime>,
    /// Expiry of the Minecraft token kept in the token store.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub token_expires_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339")]
    pub added_at: OffsetDateTime,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub last_used: Option<OffsetDateTime>,
    #[serde(default)]
    pub skin_url: Option<String>,
    #[serde(default)]
    pub skin_variant: Option<SkinVariant>,
}

impl AccountInfo {
    pub fn to_ref(&self) -> AccountRef {
        AccountRef { id: self.id.clone(), kind: self.kind, profile: self.profile.clone() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AccountsFile {
    version: u32,
    #[serde(default)]
    default: Option<String>,
    #[serde(default)]
    accounts: Vec<AccountInfo>,
}

impl Default for AccountsFile {
    fn default() -> Self {
        Self { version: FILE_VERSION, default: None, accounts: Vec::new() }
    }
}

/// Credentials ready to launch the game with a Microsoft account.
#[derive(Debug, Clone)]
pub struct MinecraftSession {
    pub profile: PlayerProfile,
    pub access_token: SecretString,
    pub expires_at: OffsetDateTime,
}

pub struct AccountManager {
    path: PathBuf,
    ctx: OAuthCtx,
    tokens: Arc<dyn TokenStore>,
    data: Mutex<AccountsFile>,
    /// One refresh per account at a time (the MSA refresh token rotates on every use).
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl std::fmt::Debug for AccountManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountManager").field("path", &self.path).finish_non_exhaustive()
    }
}

/// Moves `items[from]` so it ends up at index `to` (clamped to the last index). Out-of-range `from`
/// leaves the list unchanged.
pub(crate) fn move_item<T>(items: &mut Vec<T>, from: usize, to: usize) {
    if from >= items.len() {
        return;
    }
    let item = items.remove(from);
    let to = to.min(items.len());
    items.insert(to, item);
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // No critical section leaves the state half-updated; keep going after a foreign panic.
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl AccountManager {
    /// Opens (or starts empty) the registry at `<data>/accounts.json`.
    pub fn open(dirs: &DataDirs, http: HttpClient, cfg: AuthConfig, tokens: Arc<dyn TokenStore>) -> Result<Self> {
        let path = dirs.root.join(FILE_NAME);
        let data =
            if path.is_file() { hermes_store::read_json::<AccountsFile>(&path)? } else { AccountsFile::default() };
        Ok(Self {
            path,
            ctx: OAuthCtx { http, cfg: Arc::new(cfg) },
            tokens,
            data: Mutex::new(data),
            locks: Mutex::new(HashMap::new()),
        })
    }

    pub fn config(&self) -> &AuthConfig {
        &self.ctx.cfg
    }

    /// `false` when this build has no client ID (Microsoft login unavailable).
    pub fn microsoft_available(&self) -> bool {
        self.ctx.cfg.microsoft_available()
    }

    // ----------------------------------------------------------------------------- queries

    pub fn accounts(&self) -> Vec<AccountRef> {
        lock(&self.data).accounts.iter().map(AccountInfo::to_ref).collect()
    }

    pub fn account_infos(&self) -> Vec<AccountInfo> {
        lock(&self.data).accounts.clone()
    }

    pub fn get(&self, id: &str) -> Option<AccountInfo> {
        lock(&self.data).accounts.iter().find(|a| a.id == id).cloned()
    }

    pub fn default_account(&self) -> Option<AccountRef> {
        let data = lock(&self.data);
        let id = data.default.as_deref()?;
        data.accounts.iter().find(|a| a.id == id).map(AccountInfo::to_ref)
    }

    pub fn set_default(&self, id: &str) -> Result<()> {
        self.update(|data| {
            if !data.accounts.iter().any(|a| a.id == id) {
                return Err(AuthError::AccountNotFound);
            }
            data.default = Some(id.to_owned());
            Ok(())
        })
    }

    /// Records account usage ("recently used" ordering).
    pub fn mark_used(&self, id: &str) -> Result<()> {
        self.update_account(id, |a| a.last_used = Some(OffsetDateTime::now_utc()))
    }

    /// Offline policy: at least one Microsoft account owns the game (or the rule is off).
    pub fn offline_allowed(&self) -> bool {
        !self.ctx.cfg.offline_requires_owned_microsoft
            || lock(&self.data).accounts.iter().any(|a| a.kind == AccountKind::Microsoft && a.owns_game)
    }

    /// Can an existing offline account be used now? (It is disabled, not deleted, when the last
    /// Microsoft account owning the game is removed.)
    pub fn offline_usable(&self, id: &str) -> bool {
        self.get(id).is_some_and(|a| a.kind == AccountKind::Offline) && self.offline_allowed()
    }

    // ----------------------------------------------------------------------------- Microsoft login

    /// Browser login, step 1: the app opens `authorize_url()` in the system browser.
    /// `locale` picks the language of the page shown in the browser after the redirect.
    pub async fn begin_browser_login(&self, locale: Locale) -> Result<BrowserLogin> {
        self.ctx.begin_browser(locale).await
    }

    /// Step 2: waits for the browser and runs the Xbox/Minecraft chain.
    pub async fn login_with_browser(
        &self,
        login: BrowserLogin,
        progress: &dyn LoginProgress,
        cancel: CancellationToken,
    ) -> Result<AccountRef> {
        progress.step(LoginStep::Browser);
        let grant = login.wait(cancel.clone()).await?;
        self.add_microsoft(grant, progress, cancel).await
    }

    /// Device code: the UI shows `user_code`/`verification_uri` from [`DeviceLogin`].
    pub async fn begin_device_login(&self) -> Result<DeviceLogin> {
        self.ctx.begin_device().await
    }

    pub async fn login_with_device(
        &self,
        login: DeviceLogin,
        progress: &dyn LoginProgress,
        cancel: CancellationToken,
    ) -> Result<AccountRef> {
        progress.step(LoginStep::Browser);
        let grant = login.wait(cancel.clone()).await?;
        self.add_microsoft(grant, progress, cancel).await
    }

    /// Completes a login: Xbox → Minecraft → profile chain, deduplicates by profile UUID and
    /// saves the tokens in the token store.
    pub async fn add_microsoft(
        &self,
        grant: MsaGrant,
        progress: &dyn LoginProgress,
        cancel: CancellationToken,
    ) -> Result<AccountRef> {
        let refresh = grant
            .refresh_token
            .clone()
            .ok_or_else(|| AuthError::InvalidResponse("Microsoft returned no refresh token".into()))?;
        let chain = minecraft::login_chain(&self.ctx.http, &self.ctx.cfg.endpoints, &grant.access_token, progress);
        let mc = tokio::select! {
            _ = cancel.cancelled() => return Err(AuthError::Cancelled),
            r = chain => r?,
        };
        let existing = lock(&self.data)
            .accounts
            .iter()
            .find(|a| a.kind == AccountKind::Microsoft && a.profile.uuid == mc.profile.id)
            .map(|a| a.id.clone());
        let id = existing.unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
        let account_lock = self.account_lock(&id);
        let _guard = account_lock.lock().await;
        self.tokens.set(&refresh_key(&id), &refresh)?;
        let now = OffsetDateTime::now_utc();
        let info = self.store_login(&id, mc, now)?;
        tracing::info!(account = %info.id, player = %info.profile.name, "Microsoft account added/updated");
        progress.step(LoginStep::Done);
        Ok(info.to_ref())
    }

    /// Stores the Minecraft token and updates/inserts the account metadata.
    fn store_login(&self, id: &str, mc: McLogin, now: OffsetDateTime) -> Result<AccountInfo> {
        self.tokens.set(&mc_token_key(id), &mc.access_token)?;
        let skin = mc.profile.active_skin().cloned();
        self.update(|data| {
            let info = match data.accounts.iter_mut().find(|a| a.id == id) {
                Some(a) => a,
                None => {
                    data.accounts.push(AccountInfo {
                        id: id.to_owned(),
                        kind: AccountKind::Microsoft,
                        profile: mc.profile.player_profile(),
                        status: AccountStatus::Ok,
                        owns_game: false,
                        owns_bedrock: None,
                        ownership_checked_at: None,
                        token_expires_at: None,
                        added_at: now,
                        last_used: None,
                        skin_url: None,
                        skin_variant: None,
                    });
                    data.accounts.last_mut().ok_or(AuthError::AccountNotFound)?
                }
            };
            info.profile = mc.profile.player_profile();
            info.status = AccountStatus::Ok;
            info.owns_game = mc.owns_game;
            info.owns_bedrock = mc.owns_bedrock;
            info.ownership_checked_at = Some(now);
            info.token_expires_at = Some(mc.expires_at);
            info.skin_url = skin.as_ref().map(|s| s.url.clone());
            info.skin_variant = skin.as_ref().and_then(|s| s.variant);
            let info = info.clone();
            if data.default.is_none() {
                data.default = Some(id.to_owned());
            }
            Ok(info)
        })
    }

    // ----------------------------------------------------------------------------- lifecycle

    /// Ensures a Minecraft token valid for at least `refresh_margin`, renewing through the
    /// whole chain when needed.
    pub async fn ensure_fresh(&self, id: &str) -> Result<MinecraftSession> {
        self.ensure_fresh_with_progress(id, &NoProgress).await
    }

    /// Asks the services whether this Microsoft account owns Bedrock Edition and remembers the
    /// answer. Accounts added before Hermes knew about Bedrock have none yet.
    pub async fn check_bedrock(&self, id: &str) -> Result<Option<bool>> {
        let session = self.ensure_fresh(id).await?;
        let owned = minecraft::entitlements(&self.ctx.http, &self.ctx.cfg.endpoints, &session.access_token).await?;
        self.update_account(id, |a| a.owns_bedrock = owned.bedrock)?;
        Ok(owned.bedrock)
    }

    pub async fn ensure_fresh_with_progress(&self, id: &str, progress: &dyn LoginProgress) -> Result<MinecraftSession> {
        let account_lock = self.account_lock(id);
        let _guard = account_lock.lock().await;

        let info = self.get(id).ok_or(AuthError::AccountNotFound)?;
        if info.kind != AccountKind::Microsoft {
            return Err(AuthError::NotMicrosoft);
        }
        let now = OffsetDateTime::now_utc();
        if let Some(expires_at) = info.token_expires_at
            && expires_at - now > self.ctx.cfg.refresh_margin
            && let Some(token) = self.tokens.get(&mc_token_key(id))?
        {
            return Ok(MinecraftSession { profile: info.profile, access_token: token, expires_at });
        }

        self.ctx.cfg.require_client_id()?;
        let Some(refresh) = self.tokens.get(&refresh_key(id))? else {
            self.set_status(id, AccountStatus::RequiresLogin)?;
            return Err(AuthError::ReloginRequired);
        };
        tracing::debug!(account = %id, "renewing Microsoft session");
        progress.step(LoginStep::Browser);
        let grant = match self.ctx.refresh(&refresh).await {
            Ok(g) => g,
            Err(AuthError::ReloginRequired) => {
                self.set_status(id, AccountStatus::RequiresLogin)?;
                return Err(AuthError::ReloginRequired);
            }
            Err(e) => return Err(e),
        };
        // Rotation: the old token is already spent; persist the new one before anything else.
        if let Some(new_refresh) = &grant.refresh_token {
            self.tokens.set(&refresh_key(id), new_refresh)?;
        }
        let mc = match minecraft::login_chain(&self.ctx.http, &self.ctx.cfg.endpoints, &grant.access_token, progress)
            .await
        {
            Ok(mc) => mc,
            Err(e @ (AuthError::NoGame | AuthError::NoProfile)) => {
                self.update_account(id, |a| {
                    a.status = AccountStatus::NoGame;
                    a.owns_game = matches!(e, AuthError::NoProfile);
                    a.ownership_checked_at = Some(now);
                })?;
                return Err(e);
            }
            Err(AuthError::ReloginRequired) => {
                self.set_status(id, AccountStatus::RequiresLogin)?;
                return Err(AuthError::ReloginRequired);
            }
            Err(e) => return Err(e),
        };
        let access_token = mc.access_token.clone();
        let info = self.store_login(id, mc, now)?;
        progress.step(LoginStep::Done);
        Ok(MinecraftSession { profile: info.profile, access_token, expires_at: info.token_expires_at.unwrap_or(now) })
    }

    // ----------------------------------------------------------------------------- offline

    /// Adds an offline account. `allow_nonstandard` (advanced option) accepts names outside
    /// `^[A-Za-z0-9_]{3,16}$` as long as they have 1 to 16 visible characters.
    pub fn add_offline(&self, name: &str, allow_nonstandard: bool) -> Result<AccountRef> {
        let valid = if allow_nonstandard {
            (1..=16).contains(&name.chars().count()) && name.chars().all(|c| !c.is_whitespace() && !c.is_control())
        } else {
            is_valid_offline_name(name)
        };
        if !valid {
            return Err(AuthError::InvalidOfflineName);
        }
        if !self.offline_allowed() {
            return Err(AuthError::OfflineNotAllowed);
        }
        let profile = PlayerProfile { uuid: offline_uuid(name), name: name.to_owned() };
        self.update(|data| {
            if let Some(a) = data.accounts.iter().find(|a| a.kind == AccountKind::Offline && a.profile.name == name) {
                return Ok(a.to_ref());
            }
            let info = AccountInfo {
                id: uuid::Uuid::new_v4().simple().to_string(),
                kind: AccountKind::Offline,
                profile,
                status: AccountStatus::Ok,
                owns_game: false,
                owns_bedrock: None,
                ownership_checked_at: None,
                token_expires_at: None,
                added_at: OffsetDateTime::now_utc(),
                last_used: None,
                skin_url: None,
                skin_variant: None,
            };
            let r = info.to_ref();
            data.accounts.push(info);
            if data.default.is_none() {
                data.default = Some(r.id.clone());
            }
            Ok(r)
        })
    }

    /// Moves the account `id` so it ends up at position `to_index` of the list (clamped to the last
    /// position) and persists the new order. The registry order is the order the user sees in every
    /// account list.
    pub fn move_account(&self, id: &str, to_index: usize) -> Result<()> {
        {
            let data = lock(&self.data);
            let from = data.accounts.iter().position(|a| a.id == id).ok_or(AuthError::AccountNotFound)?;
            if from == to_index.min(data.accounts.len().saturating_sub(1)) {
                return Ok(());
            }
        }
        self.update(|data| {
            let from = data.accounts.iter().position(|a| a.id == id).ok_or(AuthError::AccountNotFound)?;
            move_item(&mut data.accounts, from, to_index);
            Ok(())
        })
    }

    /// Removes the account and deletes its secrets from the token store.
    pub async fn remove(&self, id: &str) -> Result<()> {
        let account_lock = self.account_lock(id);
        let _guard = account_lock.lock().await;
        self.update(|data| {
            let before = data.accounts.len();
            data.accounts.retain(|a| a.id != id);
            if data.accounts.len() == before {
                return Err(AuthError::AccountNotFound);
            }
            if data.default.as_deref() == Some(id) {
                data.default = data.accounts.first().map(|a| a.id.clone());
            }
            Ok(())
        })?;
        self.tokens.delete(&refresh_key(id))?;
        self.tokens.delete(&mc_token_key(id))?;
        lock(&self.locks).remove(id);
        Ok(())
    }

    // ----------------------------------------------------------------------------- skins and capes

    /// Current profile (skins and capes).
    pub async fn profile(&self, id: &str) -> Result<MinecraftProfile> {
        let s = self.ensure_fresh(id).await?;
        let p = minecraft::fetch_profile(&self.ctx.http, &self.ctx.cfg.endpoints, &s.access_token).await?;
        self.apply_profile(id, &p)?;
        Ok(p)
    }

    /// Changes the skin by uploading a PNG (validated locally first).
    pub async fn upload_skin(&self, id: &str, png: Vec<u8>, variant: SkinVariant) -> Result<MinecraftProfile> {
        validate_skin_png(&png)?;
        let s = self.ensure_fresh(id).await?;
        let p = minecraft::upload_skin(&self.ctx.http, &self.ctx.cfg.endpoints, &s.access_token, png, variant).await?;
        self.apply_profile(id, &p)?;
        Ok(p)
    }

    /// Changes the skin from a public URL (must be reachable by Mojang servers).
    pub async fn set_skin_url(&self, id: &str, url: &str, variant: SkinVariant) -> Result<MinecraftProfile> {
        let s = self.ensure_fresh(id).await?;
        let p = minecraft::set_skin_url(&self.ctx.http, &self.ctx.cfg.endpoints, &s.access_token, url, variant).await?;
        self.apply_profile(id, &p)?;
        Ok(p)
    }

    /// Resets to the default skin.
    pub async fn reset_skin(&self, id: &str) -> Result<MinecraftProfile> {
        let s = self.ensure_fresh(id).await?;
        let p = minecraft::reset_skin(&self.ctx.http, &self.ctx.cfg.endpoints, &s.access_token).await?;
        self.apply_profile(id, &p)?;
        Ok(p)
    }

    pub async fn set_cape(&self, id: &str, cape_id: &str) -> Result<MinecraftProfile> {
        let s = self.ensure_fresh(id).await?;
        let p = minecraft::set_cape(&self.ctx.http, &self.ctx.cfg.endpoints, &s.access_token, cape_id).await?;
        self.apply_profile(id, &p)?;
        Ok(p)
    }

    pub async fn hide_cape(&self, id: &str) -> Result<MinecraftProfile> {
        let s = self.ensure_fresh(id).await?;
        let p = minecraft::hide_cape(&self.ctx.http, &self.ctx.cfg.endpoints, &s.access_token).await?;
        self.apply_profile(id, &p)?;
        Ok(p)
    }

    fn apply_profile(&self, id: &str, p: &MinecraftProfile) -> Result<()> {
        let skin = p.active_skin().cloned();
        self.update_account(id, |a| {
            a.profile.name = p.name.clone();
            a.skin_url = skin.as_ref().map(|s| s.url.clone());
            a.skin_variant = skin.as_ref().and_then(|s| s.variant);
        })
    }

    // ----------------------------------------------------------------------------- internal

    fn account_lock(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.locks).entry(id.to_owned()).or_default().clone()
    }

    fn set_status(&self, id: &str, status: AccountStatus) -> Result<()> {
        self.update_account(id, |a| a.status = status)
    }

    fn update_account(&self, id: &str, f: impl FnOnce(&mut AccountInfo)) -> Result<()> {
        self.update(|data| {
            let a = data.accounts.iter_mut().find(|a| a.id == id).ok_or(AuthError::AccountNotFound)?;
            f(a);
            Ok(())
        })
    }

    /// Applies the change and persists it; on write failure the in-memory state is unchanged.
    fn update<T>(&self, f: impl FnOnce(&mut AccountsFile) -> Result<T>) -> Result<T> {
        let mut data = lock(&self.data);
        let mut next = data.clone();
        let out = f(&mut next)?;
        hermes_store::write_json(&self.path, &next)?;
        *data = next;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::move_item;

    #[test]
    fn move_item_moves_down_up_and_clamps() {
        let mut v = vec!['a', 'b', 'c', 'd'];
        move_item(&mut v, 0, 2);
        assert_eq!(v, ['b', 'c', 'a', 'd']);
        move_item(&mut v, 3, 0);
        assert_eq!(v, ['d', 'b', 'c', 'a']);
        move_item(&mut v, 1, 99);
        assert_eq!(v, ['d', 'c', 'a', 'b'], "past the end means last");
        move_item(&mut v, 2, 2);
        assert_eq!(v, ['d', 'c', 'a', 'b'], "same index is a no-op");
        move_item(&mut v, 9, 0);
        assert_eq!(v, ['d', 'c', 'a', 'b'], "unknown source is ignored");
        let mut empty: Vec<char> = Vec::new();
        move_item(&mut empty, 0, 0);
        assert!(empty.is_empty());
    }
}
