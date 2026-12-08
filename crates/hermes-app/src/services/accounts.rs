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

    pub fn set_default(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.mock {
            self.default = Some(id.to_owned());
            cx.notify();
            return;
        }
        let Some(m) = Self::manager(cx) else { return };
        let id = id.to_owned();
        self.run(cx, move || m.set_default(&id).map_err(|e| user_error(&e)));
    }

    /// Adds an offline account (name validated by `hermes-auth`).
    pub fn add_offline(&mut self, name: &str, allow_nonstandard: bool, cx: &mut Context<Self>) {
        let Some(m) = Self::manager(cx) else { return };
        let name = name.to_owned();
        self.run(cx, move || m.add_offline(&name, allow_nonstandard).map(|_| ()).map_err(|e| user_error(&e)));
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

fn mock_accounts() -> Vec<AccountInfo> {
    let now = time::OffsetDateTime::now_utc();
    let mk = |id: &str, name: &str, kind: AccountKind| AccountInfo {
        id: id.into(),
        kind,
        profile: PlayerProfile { uuid: hermes_auth::offline_uuid(name), name: name.into() },
        status: AccountStatus::Ok,
        owns_game: kind == AccountKind::Microsoft,
        ownership_checked_at: None,
        token_expires_at: None,
        added_at: now,
        last_used: None,
        skin_url: None,
        skin_variant: None,
    };
    vec![
        mk("mock-1", "Bruno_MC", AccountKind::Microsoft),
        mk("mock-2", "brunoAlt", AccountKind::Microsoft),
        mk("mock-3", "Jogador", AccountKind::Offline),
    ]
}
