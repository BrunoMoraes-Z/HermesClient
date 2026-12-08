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
    let microsoft: Vec<TrayEntry> = state.accounts.iter().filter(|a| !a.offline).map(check).collect();
    let offline: Vec<TrayEntry> = state.accounts.iter().filter(|a| a.offline).map(check).collect();
    let mut accounts = microsoft;
    if !accounts.is_empty() && !offline.is_empty() {
        accounts.push(TrayEntry::Separator);
    }
    accounts.extend(offline);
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
    menu.push(TrayEntry::Separator);
    menu.push(TrayEntry::Item { label: tx.text("tray-quit"), action: TrayAction::Quit, enabled: true });
    menu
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
    fn accounts_group_microsoft_then_offline_and_check_the_active_one() {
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
                TrayEntry::Check { label: "Alex".into(), action: TrayAction::UseAccount("m1".into()), checked: false },
                TrayEntry::Separator,
                TrayEntry::Check {
                    label: "tray-account-offline(Steve)".into(),
                    action: TrayAction::UseAccount("o1".into()),
                    checked: true
                },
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
}
