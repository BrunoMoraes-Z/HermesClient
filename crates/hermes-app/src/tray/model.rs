//! Platform-independent tray menu model: what the tray shows, built from the app state. The
//! platform layer only turns [`TrayEntry`] trees into native menus.

use std::cmp::Ordering;

/// Play items listed in the tray before "More…".
pub const MAX_PLAY_ITEMS: usize = 10;
/// Windows truncates tooltips to 128 UTF-16 units (NUL included).
pub const MAX_TOOLTIP_CHARS: usize = 127;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayInstance {
    pub id: String,
    pub name: String,
    /// Unix timestamp of the last session start (`None` = never played).
    pub last_played: Option<i64>,
    pub running: bool,
    /// Can be launched now (not installing, not locked by a job).
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayAccount {
    pub id: String,
    pub name: String,
    pub offline: bool,
}

/// Snapshot of the app state the tray shows. Compared to skip menu rebuilds when nothing changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayState {
    pub instances: Vec<TrayInstance>,
    pub accounts: Vec<TrayAccount>,
    /// Default account id (the one Play uses).
    pub active_account: Option<String>,
    /// Running games: `(instance id, name)`.
    pub running: Vec<(String, String)>,
    /// Running local servers: `(server id, name)`.
    pub servers: Vec<(String, String)>,
    /// Share world session, if any.
    pub share: Option<TrayShare>,
}

/// What the Share world feature is doing (tray item and tooltip).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayShare {
    /// Sharing a world opened to LAN with `peers` guests connected.
    Hosting { peers: usize },
    /// Connected (or connecting) to a friend's world.
    Joined,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    /// Show the launcher window.
    Open,
    /// Launch an instance with the active account.
    Play(String),
    /// Show the launcher on the library (instances beyond [`MAX_PLAY_ITEMS`]).
    More,
    /// Make this account the default.
    UseAccount(String),
    /// Stop a running game.
    Stop(String),
    /// Stop a running local server (gracefully).
    StopServer(String),
    /// Show the Share world screen.
    OpenShare,
    /// Stop sharing / disconnect from the shared world.
    StopShare,
    /// Quit the launcher (confirms when games run).
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEntry {
    Item { label: String, action: TrayAction, enabled: bool },
    Check { label: String, action: TrayAction, checked: bool },
    Submenu { label: String, entries: Vec<TrayEntry> },
    Separator,
}

/// Localized tray strings (Fluent in the app, ids in tests).
pub trait TrayText {
    fn text(&self, id: &str) -> String;
    /// `id` with a `$name` argument.
    fn text_name(&self, id: &str, name: &str) -> String;
}

/// Recently played first (never played last), then by name.
fn recent_first(a: &TrayInstance, b: &TrayInstance) -> Ordering {
    b.last_played.cmp(&a.last_played).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
}

/// The tray's context menu.
pub fn build_menu(state: &TrayState, tx: &dyn TrayText) -> Vec<TrayEntry> {
    let mut menu = vec![
        TrayEntry::Item { label: tx.text("tray-open"), action: TrayAction::Open, enabled: true },
        TrayEntry::Separator,
    ];

    let mut instances: Vec<&TrayInstance> = state.instances.iter().collect();
    instances.sort_by(|a, b| recent_first(a, b));
    let mut play: Vec<TrayEntry> = instances
        .iter()
        .take(MAX_PLAY_ITEMS)
        .map(|i| TrayEntry::Item {
            label: if i.running { tx.text_name("tray-instance-running", &i.name) } else { i.name.clone() },
            action: TrayAction::Play(i.id.clone()),
            enabled: i.available && !i.running,
        })
        .collect();
    if play.is_empty() {
        play.push(TrayEntry::Item { label: tx.text("tray-no-instances"), action: TrayAction::More, enabled: false });
    } else if instances.len() > MAX_PLAY_ITEMS {
        play.push(TrayEntry::Separator);
        play.push(TrayEntry::Item { label: tx.text("tray-more"), action: TrayAction::More, enabled: true });
    }
    menu.push(TrayEntry::Submenu { label: tx.text("tray-play"), entries: play });

    let check = |a: &TrayAccount| TrayEntry::Check {
        label: if a.offline { tx.text_name("tray-account-offline", &a.name) } else { a.name.clone() },
        action: TrayAction::UseAccount(a.id.clone()),
        checked: state.active_account.as_deref() == Some(a.id.as_str()),
    };
    // The user's order (Accounts screen, drag to reorder), like the account switcher.
    let mut accounts: Vec<TrayEntry> = state.accounts.iter().map(check).collect();
    if accounts.is_empty() {
        accounts.push(TrayEntry::Item { label: tx.text("tray-no-accounts"), action: TrayAction::Open, enabled: false });
    }
    menu.push(TrayEntry::Submenu { label: tx.text("tray-account"), entries: accounts });

    if !state.running.is_empty() {
        menu.push(TrayEntry::Separator);
        for (id, name) in &state.running {
            menu.push(TrayEntry::Item {
                label: tx.text_name("tray-stop", name),
                action: TrayAction::Stop(id.clone()),
                enabled: true,
            });
        }
    }
    if !state.servers.is_empty() {
        menu.push(TrayEntry::Separator);
        for (id, name) in &state.servers {
            menu.push(TrayEntry::Item {
                label: tx.text_name("tray-stop-server", name),
                action: TrayAction::StopServer(id.clone()),
                enabled: true,
            });
        }
    }
    if let Some(share) = state.share {
        menu.push(TrayEntry::Separator);
        let (status, stop) = match share {
            TrayShare::Hosting { peers } => (hosting_label(peers, tx), "tray-share-stop"),
            TrayShare::Joined => (tx.text("tray-share-joined"), "tray-share-disconnect"),
        };
        menu.push(TrayEntry::Item { label: status, action: TrayAction::OpenShare, enabled: true });
        menu.push(TrayEntry::Item { label: tx.text(stop), action: TrayAction::StopShare, enabled: true });
    }
    menu.push(TrayEntry::Separator);
    menu.push(TrayEntry::Item { label: tx.text("tray-quit"), action: TrayAction::Quit, enabled: true });
    menu
}

/// "Sharing your world (N connected)": the tray text API only passes a `$name` string, so the
/// singular has its own id.
fn hosting_label(peers: usize, tx: &dyn TrayText) -> String {
    if peers == 1 { tx.text("tray-share-hosting-one") } else { tx.text_name("tray-share-hosting", &peers.to_string()) }
}

/// Tooltip: the app name, plus the running games.
pub fn tooltip(state: &TrayState, tx: &dyn TrayText) -> String {
    let mut tip = tx.text("app-title");
    for (_, name) in &state.running {
        tip.push('\n');
        tip.push_str(&tx.text_name("tray-tooltip-playing", name));
    }
    for (_, name) in &state.servers {
        tip.push('\n');
        tip.push_str(&tx.text_name("tray-tooltip-server", name));
    }
    match state.share {
        Some(TrayShare::Hosting { peers }) => {
            tip.push('\n');
            tip.push_str(&hosting_label(peers, tx));
        }
        Some(TrayShare::Joined) => {
            tip.push('\n');
            tip.push_str(&tx.text("tray-share-joined"));
        }
        None => {}
    }
    if tip.chars().count() > MAX_TOOLTIP_CHARS {
        tip = tip.chars().take(MAX_TOOLTIP_CHARS - 1).collect::<String>() + "…";
    }
    tip
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Labels are the ids (`id(name)` with an argument).
    struct Ids;

    impl TrayText for Ids {
        fn text(&self, id: &str) -> String {
            id.to_owned()
        }
        fn text_name(&self, id: &str, name: &str) -> String {
            format!("{id}({name})")
        }
    }

    fn inst(id: &str, last: Option<i64>) -> TrayInstance {
        TrayInstance { id: id.into(), name: id.to_uppercase(), last_played: last, running: false, available: true }
    }

    fn submenu<'a>(menu: &'a [TrayEntry], label: &str) -> &'a [TrayEntry] {
        menu.iter()
            .find_map(|e| match e {
                TrayEntry::Submenu { label: l, entries } if l == label => Some(entries.as_slice()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no submenu {label}"))
    }

    #[test]
    fn play_lists_recent_instances_first_and_limits_with_more() {
        let mut instances: Vec<_> = (0..12).map(|i| inst(&format!("i{i:02}"), Some(i))).collect();
        instances.push(inst("never", None));
        instances[3].running = true;
        instances[4].available = false;
        let state = TrayState { instances, ..Default::default() };
        let menu = build_menu(&state, &Ids);
        let play = submenu(&menu, "tray-play");
        assert_eq!(play.len(), MAX_PLAY_ITEMS + 2, "10 instances, a separator and More…");
        let actions: Vec<_> = play
            .iter()
            .filter_map(|e| match e {
                TrayEntry::Item { action: TrayAction::Play(id), enabled, label } => {
                    Some((id.as_str(), *enabled, label))
                }
                _ => None,
            })
            .collect();
        assert_eq!(actions[0].0, "i11", "most recently played first");
        assert_eq!(actions[9].0, "i02");
        assert!(!actions.iter().any(|a| a.0 == "never"), "beyond the limit");
        let running = actions.iter().find(|a| a.0 == "i03").unwrap();
        assert!(!running.1, "a running instance cannot be launched again");
        assert_eq!(running.2, "tray-instance-running(I03)");
        assert!(!actions.iter().find(|a| a.0 == "i04").unwrap().1, "installing/locked");
        assert_eq!(
            play.last(),
            Some(&TrayEntry::Item { label: "tray-more".into(), action: TrayAction::More, enabled: true })
        );
    }

    #[test]
    fn never_played_instances_sort_by_name_after_played_ones() {
        let mut b = inst("b", None);
        b.name = "beta".into();
        let mut a = inst("a", None);
        a.name = "Alpha".into();
        let state = TrayState { instances: vec![b, a, inst("p", Some(5))], ..Default::default() };
        let menu = build_menu(&state, &Ids);
        let ids: Vec<_> = submenu(&menu, "tray-play")
            .iter()
            .filter_map(|e| match e {
                TrayEntry::Item { action: TrayAction::Play(id), .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["p", "a", "b"]);
    }

    #[test]
    fn accounts_follow_the_user_order_and_check_the_active_one() {
        let state = TrayState {
            accounts: vec![
                TrayAccount { id: "o1".into(), name: "Steve".into(), offline: true },
                TrayAccount { id: "m1".into(), name: "Alex".into(), offline: false },
            ],
            active_account: Some("o1".into()),
            ..Default::default()
        };
        let menu = build_menu(&state, &Ids);
        assert_eq!(
            submenu(&menu, "tray-account"),
            [
                TrayEntry::Check {
                    label: "tray-account-offline(Steve)".into(),
                    action: TrayAction::UseAccount("o1".into()),
                    checked: true
                },
                TrayEntry::Check { label: "Alex".into(), action: TrayAction::UseAccount("m1".into()), checked: false },
            ]
        );
    }

    #[test]
    fn empty_state_has_disabled_placeholders_and_no_stop_items() {
        let menu = build_menu(&TrayState::default(), &Ids);
        assert!(matches!(&submenu(&menu, "tray-play")[0], TrayEntry::Item { enabled: false, .. }));
        assert!(matches!(&submenu(&menu, "tray-account")[0], TrayEntry::Item { enabled: false, .. }));
        assert!(!menu.iter().any(|e| matches!(e, TrayEntry::Item { action: TrayAction::Stop(_), .. })));
        assert_eq!(
            menu.first(),
            Some(&TrayEntry::Item { label: "tray-open".into(), action: TrayAction::Open, enabled: true })
        );
        assert_eq!(
            menu.last(),
            Some(&TrayEntry::Item { label: "tray-quit".into(), action: TrayAction::Quit, enabled: true })
        );
    }

    #[test]
    fn running_games_get_stop_items_and_show_in_the_tooltip() {
        let state = TrayState { running: vec![("cab".into(), "Create: Above & Beyond".into())], ..Default::default() };
        let menu = build_menu(&state, &Ids);
        assert!(menu.contains(&TrayEntry::Item {
            label: "tray-stop(Create: Above & Beyond)".into(),
            action: TrayAction::Stop("cab".into()),
            enabled: true
        }));
        assert_eq!(tooltip(&state, &Ids), "app-title\ntray-tooltip-playing(Create: Above & Beyond)");
        assert_eq!(tooltip(&TrayState::default(), &Ids), "app-title");
    }

    #[test]
    fn running_servers_get_stop_items_and_show_in_the_tooltip() {
        let state = TrayState {
            running: vec![("cab".into(), "Create".into())],
            servers: vec![("survival-familia".into(), "Survival".into())],
            ..Default::default()
        };
        let menu = build_menu(&state, &Ids);
        assert!(menu.contains(&TrayEntry::Item {
            label: "tray-stop-server(Survival)".into(),
            action: TrayAction::StopServer("survival-familia".into()),
            enabled: true
        }));
        assert_eq!(tooltip(&state, &Ids), "app-title\ntray-tooltip-playing(Create)\ntray-tooltip-server(Survival)");
        // Quit stays the last entry.
        assert!(matches!(menu.last(), Some(TrayEntry::Item { action: TrayAction::Quit, .. })));
    }

    #[test]
    fn long_tooltips_are_truncated_for_windows() {
        let running = (0..10).map(|i| (format!("i{i}"), "A very long modpack name".repeat(2))).collect();
        let tip = tooltip(&TrayState { running, ..Default::default() }, &Ids);
        assert_eq!(tip.chars().count(), MAX_TOOLTIP_CHARS);
        assert!(tip.ends_with('…'));
    }

    #[test]
    fn share_world_items_and_tooltip() {
        let state = TrayState { share: Some(TrayShare::Hosting { peers: 2 }), ..Default::default() };
        let menu = build_menu(&state, &Ids);
        assert!(menu.contains(&TrayEntry::Item {
            label: "tray-share-hosting(2)".into(),
            action: TrayAction::OpenShare,
            enabled: true
        }));
        assert!(menu.contains(&TrayEntry::Item {
            label: "tray-share-stop".into(),
            action: TrayAction::StopShare,
            enabled: true
        }));
        assert_eq!(tooltip(&state, &Ids), "app-title\ntray-share-hosting(2)");
        let one = TrayState { share: Some(TrayShare::Hosting { peers: 1 }), ..Default::default() };
        assert_eq!(tooltip(&one, &Ids), "app-title\ntray-share-hosting-one");
        let joined = build_menu(&TrayState { share: Some(TrayShare::Joined), ..Default::default() }, &Ids);
        assert!(joined.contains(&TrayEntry::Item {
            label: "tray-share-disconnect".into(),
            action: TrayAction::StopShare,
            enabled: true
        }));
        assert!(
            !build_menu(&TrayState::default(), &Ids)
                .iter()
                .any(|e| matches!(e, TrayEntry::Item { action: TrayAction::StopShare, .. }))
        );
    }
}
