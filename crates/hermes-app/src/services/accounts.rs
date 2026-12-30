//! Accounts (`hermes-auth`): list, default account, offline accounts, removal.
//!
//! Login flows (browser/device code) are long-running and interactive: the screen calls
//! `Services::get(cx).accounts` (an `Arc<AccountManager>`) directly through [`crate::rt::spawn`] and
//! then calls [`AccountStore::refresh`].

use std::sync::Arc;

use gpui_kit::Context;
use hermes_auth::{AccountInfo, AccountManager, AccountStatus};
use hermes_core::jobs::UserFacingError;
use hermes_core::{AccountKind, PlayerProfile};

use super::{AppModels, Services, user_error};

pub struct AccountStore {
    pub mock: bool,
    pub accounts: Vec<AccountInfo>,
    /// Id of the default account.
    pub default: Option<String>,
    /// Microsoft login is configured in this build (`HERMES_MSA_CLIENT_ID`).
    pub microsoft_available: bool,
    /// The account registry could not be opened.
    pub unavailable: bool,
}

impl AccountStore {
    pub fn new(mock: bool, cx: &mut Context<Self>) -> Self {
        let mut s = Self { mock, accounts: Vec::new(), default: None, microsoft_available: false, unavailable: false };
        if mock {
            s.accounts = mock_accounts();
            s.default = s.accounts.first().map(|a| a.id.clone());
            s.microsoft_available = true;
        } else {
            s.refresh(cx);
        }
        s
    }

    fn manager(cx: &gpui_kit::App) -> Option<Arc<AccountManager>> {
        Services::get(cx).accounts.clone()
    }

    /// Re-reads the registry (cheap, in memory).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.mock {
            return;
        }
        match Self::manager(cx) {
            Some(m) => {
                self.accounts = m.account_infos();
                self.default = m.default_account().map(|a| a.id);
                self.microsoft_available = m.microsoft_available();
                self.unavailable = false;
            }
            None => self.unavailable = true,
        }
        cx.notify();
    }

    pub fn default_account(&self) -> Option<&AccountInfo> {
        let id = self.default.as_deref()?;
        self.accounts.iter().find(|a| a.id == id)
    }

    /// Makes `id` the default account (the one Play uses everywhere). The change shows at once; the
    /// registry write happens off the UI thread.
    pub fn set_default(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.accounts.iter().any(|a| a.id == id) {
            return;
        }
        self.default = Some(id.to_owned());
        cx.notify();
        if self.mock {
            return;
        }
        let Some(m) = Self::manager(cx) else { return };
        let id = id.to_owned();
        self.run(cx, move || m.set_default(&id).map_err(|e| user_error(&e)));
    }

    /// Adds an offline account (name validated by `hermes-auth`).
    pub fn add_offline(&mut self, name: &str, allow_nonstandard: bool, cx: &mut Context<Self>) {
        self.add_offline_profile(name, allow_nonstandard, false, cx);
    }

    /// Adds an offline profile (an existing profile with the same name is reused) and, with
    /// `make_default`, switches to it.
    pub fn add_offline_profile(
        &mut self,
        name: &str,
        allow_nonstandard: bool,
        make_default: bool,
        cx: &mut Context<Self>,
    ) {
        if self.mock {
            let id = upsert_offline(&mut self.accounts, name);
            if make_default || self.default.is_none() {
                self.default = Some(id);
            }
            cx.notify();
            return;
        }
        let Some(m) = Self::manager(cx) else { return };
        let name = name.to_owned();
        self.run(cx, move || {
            let r = m.add_offline(&name, allow_nonstandard).map_err(|e| user_error(&e))?;
            if make_default {
                m.set_default(&r.id).map_err(|e| user_error(&e))?;
            }
            Ok(())
        });
    }

    /// Moves the account `id` to position `to_index` (the user's order, shown in every account
    /// list). The new order shows at once; the registry write happens off the UI thread.
    pub fn move_account(&mut self, id: &str, to_index: usize, cx: &mut Context<Self>) {
        if !move_in_list(&mut self.accounts, id, to_index) {
            return;
        }
        cx.notify();
        if self.mock {
            return;
        }
        let Some(m) = Self::manager(cx) else { return };
        let id = id.to_owned();
        self.run(cx, move || m.move_account(&id, to_index).map_err(|e| user_error(&e)));
    }

    pub fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(m) = Self::manager(cx) else { return };
        let id = id.to_owned();
        let task = crate::rt::spawn(cx, async move { m.remove(&id).await.map_err(|e| user_error(&e)) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ =
                this.update(cx, |s, cx| s.finish(result.unwrap_or_else(|e| Err(super::errors::internal_error(e))), cx));
        })
        .detach();
    }

    /// Runs a blocking registry call (writes `accounts.json`) off the UI thread.
    fn run(&mut self, cx: &mut Context<Self>, f: impl FnOnce() -> Result<(), UserFacingError> + Send + 'static) {
        let task = crate::rt::spawn_blocking(cx, f);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ =
                this.update(cx, |s, cx| s.finish(result.unwrap_or_else(|e| Err(super::errors::internal_error(e))), cx));
        })
        .detach();
    }

    fn finish(&mut self, result: Result<(), UserFacingError>, cx: &mut Context<Self>) {
        if let Err(e) = result {
            AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&e, cx));
        }
        self.refresh(cx);
    }
}

/// Moves the account `id` so it ends up at `to_index` (clamped to the last position), the same rule
/// as `AccountManager::move_account`. Returns `false` when nothing changed.
fn move_in_list(accounts: &mut Vec<AccountInfo>, id: &str, to_index: usize) -> bool {
    let Some(from) = accounts.iter().position(|a| a.id == id) else { return false };
    let to = to_index.min(accounts.len() - 1);
    if from == to {
        return false;
    }
    let item = accounts.remove(from);
    accounts.insert(to, item);
    true
}

fn mock_account(id: &str, name: &str, kind: AccountKind) -> AccountInfo {
    AccountInfo {
        id: id.into(),
        kind,
        profile: PlayerProfile { uuid: hermes_auth::offline_uuid(name), name: name.into() },
        status: AccountStatus::Ok,
        owns_game: kind == AccountKind::Microsoft,
        owns_bedrock: None,
        ownership_checked_at: None,
        token_expires_at: None,
        added_at: time::OffsetDateTime::now_utc(),
        last_used: None,
        skin_url: None,
        skin_variant: None,
    }
}

/// Mock registry: adds an offline account named `name` unless one exists; returns its id (the same
/// rule as `AccountManager::add_offline`).
fn upsert_offline(accounts: &mut Vec<AccountInfo>, name: &str) -> String {
    if let Some(a) = accounts.iter().find(|a| a.kind == AccountKind::Offline && a.profile.name == name) {
        return a.id.clone();
    }
    let id = format!("mock-offline-{}", accounts.len() + 1);
    accounts.push(mock_account(&id, name, AccountKind::Offline));
    id
}

fn mock_accounts() -> Vec<AccountInfo> {
    let mk = mock_account;
    let mut main = mk("mock-1", "Bruno_MC", AccountKind::Microsoft);
    // Original test skin drawn by `ui::skin_art` (mock mode only).
    main.skin_url = Some("mock:skin/courier".into());
    vec![main, mk("mock-2", "brunoAlt", AccountKind::Microsoft), mk("mock-3", "Jogador", AccountKind::Offline)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_reorders_like_the_registry() {
        let mut accounts = mock_accounts();
        let ids = |a: &[AccountInfo]| a.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
        assert!(move_in_list(&mut accounts, "mock-3", 0));
        assert_eq!(ids(&accounts), ["mock-3", "mock-1", "mock-2"]);
        assert!(move_in_list(&mut accounts, "mock-3", 99), "clamped to the end");
        assert_eq!(ids(&accounts), ["mock-1", "mock-2", "mock-3"]);
        assert!(!move_in_list(&mut accounts, "mock-1", 0), "same place");
        assert!(!move_in_list(&mut accounts, "missing", 0));
        assert_eq!(ids(&accounts), ["mock-1", "mock-2", "mock-3"]);
    }

    #[test]
    fn mock_offline_profiles_are_unique_by_name() {
        let mut accounts = mock_accounts();
        let before = accounts.len();
        let id = upsert_offline(&mut accounts, "Steve_2");
        assert_eq!(accounts.len(), before + 1);
        assert_eq!(upsert_offline(&mut accounts, "Steve_2"), id, "the same name reuses the profile");
        assert_eq!(accounts.len(), before + 1);
        // Names are case-sensitive (different offline UUIDs).
        assert_ne!(upsert_offline(&mut accounts, "steve_2"), id);
        // The existing mock offline account is found too.
        assert_eq!(upsert_offline(&mut accounts, "Jogador"), "mock-3");
    }
}
