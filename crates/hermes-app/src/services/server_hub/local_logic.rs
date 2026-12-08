//! Pure view-model logic of the local servers (unit-tested): console parsing for players, TPS
//! and startup progress, probable crash causes, free ports, memory recommendations, the Aikar
//! flags preset, the wizard's type cards.

use std::time::{Duration, Instant};

use hermes_local_servers::ServerKind;

// ---------------------------------------------------------------------------
// Console parsing

/// Something a console line tells about the server.
#[derive(Debug, Clone, PartialEq)]
pub enum ConsoleFact {
    Joined(String),
    Left(String),
    /// `list` reply: online names (and the max).
    Players {
        names: Vec<String>,
        max: u32,
    },
    /// Paper `tps`: average of the last minute.
    Tps(f32),
    /// `Preparing spawn area: 62%`.
    Progress(u8),
}

fn player_name(s: &str) -> Option<String> {
    let n = s.trim();
    (!n.is_empty() && n.len() <= 32 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then(|| n.to_owned())
}

/// Reads one console line (formatting already stripped).
pub fn console_fact(plain: &str) -> Option<ConsoleFact> {
    // Recent vanilla servers prefix command replies with `System chat: `.
    let line = plain.trim();
    let line = line.strip_prefix("System chat: ").unwrap_or(line);
    if let Some(name) = line.strip_suffix(" joined the game") {
        return player_name(name).map(ConsoleFact::Joined);
    }
    if let Some(name) = line.strip_suffix(" left the game") {
        return player_name(name).map(ConsoleFact::Left);
    }
    if let Some(rest) = line.strip_prefix("TPS from last 1m, 5m, 15m:") {
        let first = rest.split(',').next()?.trim().trim_start_matches('*');
        return first.parse::<f32>().ok().map(|v| ConsoleFact::Tps(v.min(20.)));
    }
    if let Some(p) = super::logic::parse_player_list(line) {
        return Some(ConsoleFact::Players { names: p.names, max: p.max });
    }
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("preparing spawn area:") || lower.starts_with("preparing start region") {
        let digits: String =
            line.rsplit(':').next()?.chars().filter(|c| c.is_ascii_digit()).take(3).collect::<String>();
        return digits.parse::<u8>().ok().filter(|p| *p <= 100).map(ConsoleFact::Progress);
    }
    None
}

/// Applies a join/leave/list fact to the online players.
pub fn apply_players(players: &mut Vec<String>, fact: &ConsoleFact) {
    match fact {
        ConsoleFact::Joined(n) => {
            if !players.contains(n) {
                players.push(n.clone());
            }
        }
        ConsoleFact::Left(n) => players.retain(|p| p != n),
        ConsoleFact::Players { names, .. } => *players = names.clone(),
        _ => {}
    }
}

/// Server kinds that answer `tps` (polled quietly while running).
pub fn has_tps_command(kind: ServerKind) -> bool {
    matches!(kind, ServerKind::Paper | ServerKind::Purpur)
}

// ---------------------------------------------------------------------------
// Crash causes

/// What most likely made the server stop, from the last console lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrashCause {
    /// A plugin failed while enabling or ticking (`Error occurred while enabling X v1.0`).
    Plugin(String),
    /// A mod failed to load (`Mod X requires Y`, mod loading errors).
    Mods,
    /// `java.lang.OutOfMemoryError`.
    OutOfMemory,
    /// Compiled for a newer Java (`UnsupportedClassVersionError`).
    JavaTooOld,
    /// `**** FAILED TO BIND TO PORT!`.
    PortInUse,
    /// `You need to agree to the EULA`.
    Eula,
    /// The world is locked or damaged (`session.lock`, level.dat errors).
    World,
}

impl CrashCause {
    /// Fluent ids of the title and the explanation.
    pub fn ids(&self) -> (&'static str, &'static str) {
        match self {
            CrashCause::Plugin(_) => ("local-cause-plugin", "local-cause-plugin-desc"),
            CrashCause::Mods => ("local-cause-mods", "local-cause-mods-desc"),
            CrashCause::OutOfMemory => ("local-cause-memory", "local-cause-memory-desc"),
            CrashCause::JavaTooOld => ("local-cause-java", "local-cause-java-desc"),
            CrashCause::PortInUse => ("local-cause-port", "local-cause-port-desc"),
            CrashCause::Eula => ("local-cause-eula", "local-cause-eula-desc"),
            CrashCause::World => ("local-cause-world", "local-cause-world-desc"),
        }
    }
}

/// Plugin name of `Error occurred while enabling OldCombat v1.0.2 (Is it up to date?)` /
/// `Could not load 'plugins/X.jar'` / `[X] ... generated an exception`.
fn failing_plugin(line: &str) -> Option<String> {
    let name_of = |s: &str| {
        let n: String = s.split_whitespace().next()?.chars().filter(|c| !matches!(c, '\'' | '"')).collect();
        (!n.is_empty() && n.len() <= 64).then_some(n)
    };
    if let Some((_, rest)) = line.split_once("Error occurred while enabling ") {
        return name_of(rest);
    }
    if let Some((_, rest)) = line.split_once("Error occurred while disabling ") {
        return name_of(rest);
    }
    if let Some((_, rest)) = line.split_once("Could not load 'plugins") {
        let file = rest.trim_start_matches(['/', '\\']).split('\'').next()?;
        let stem = file.trim_end_matches(".jar");
        return (!stem.is_empty()).then(|| stem.to_owned());
    }
    None
}

/// The probable cause of a crash from the last console lines (newest last).
pub fn crash_cause(tail: &[String]) -> Option<CrashCause> {
    let has = |needle: &str| tail.iter().any(|l| l.contains(needle));
    if has("You need to agree to the EULA") {
        return Some(CrashCause::Eula);
    }
    if has("FAILED TO BIND TO PORT") || has("Address already in use") {
        return Some(CrashCause::PortInUse);
    }
    if has("java.lang.OutOfMemoryError") {
        return Some(CrashCause::OutOfMemory);
    }
    if has("UnsupportedClassVersionError") || has("has been compiled by a more recent version of the Java Runtime") {
        return Some(CrashCause::JavaTooOld);
    }
    if let Some(p) = tail.iter().rev().find_map(|l| failing_plugin(l)) {
        return Some(CrashCause::Plugin(p));
    }
    if has("ModLoadingException")
        || has("Missing or unsupported mandatory dependencies")
        || has("Incompatible mods found")
        || has("Mod resolution failed")
    {
        return Some(CrashCause::Mods);
    }
    if has("session.lock") || has("Failed to load level") {
        return Some(CrashCause::World);
    }
    None
}

// ---------------------------------------------------------------------------
// Auto-restart

/// Crash restarts allowed within [`RESTART_WINDOW`] before the auto-restart pauses.
pub const MAX_AUTO_RESTARTS: usize = 3;
pub const RESTART_WINDOW: Duration = Duration::from_secs(10 * 60);

/// Whether another automatic restart is allowed (`attempts`: times of the previous ones).
pub fn may_auto_restart(attempts: &[Instant], now: Instant) -> bool {
    attempts.iter().filter(|t| now.saturating_duration_since(**t) < RESTART_WINDOW).count() < MAX_AUTO_RESTARTS
}

// ---------------------------------------------------------------------------
// Ports

pub const DEFAULT_PORT: u16 = 25565;

/// First port from `start` (inclusive, up to 65535) that is neither `taken` by another local
/// server nor reported busy by `busy`.
pub fn next_free_port(start: u16, taken: &[u16], busy: impl Fn(u16) -> bool) -> Option<u16> {
    (start.max(1024)..=u16::MAX).take(2000).find(|p| !taken.contains(p) && !busy(*p))
}

/// Ports of several local servers that collide (the home shows "1 port in conflict").
pub fn conflicting_ports(ports: &[u16]) -> Vec<u16> {
    let mut seen = std::collections::BTreeMap::<u16, usize>::new();
    for p in ports {
        *seen.entry(*p).or_default() += 1;
    }
    seen.into_iter().filter(|(_, n)| *n > 1).map(|(p, _)| p).collect()
}

/// A typed port: 1024–65535.
pub fn parse_port(s: &str) -> Option<u16> {
    s.trim().parse::<u16>().ok().filter(|p| *p >= 1024)
}

// ---------------------------------------------------------------------------
// Memory

/// Recommended `-Xmx` range in GB for a server kind and player count.
pub fn recommended_memory_gb(kind: ServerKind, max_players: u32) -> (u32, u32) {
    let modded = kind.mod_loader().is_some();
    let base = match (modded, max_players) {
        (true, _) => (4, 8),
        (false, 0..=10) => (2, 4),
        (false, 11..=30) => (3, 6),
        (false, _) => (4, 8),
    };
    if kind.is_hybrid() { (base.0.max(6), base.1.max(10)) } else { base }
}

/// Default `-Xmx` in MB for a new server.
pub fn default_memory_mb(kind: ServerKind, max_players: u32, total_gb: Option<u32>) -> u32 {
    let (lo, hi) = recommended_memory_gb(kind, max_players);
    let pick = (lo + hi) / 2;
    let cap = total_gb.map(|t| (t / 2).max(1)).unwrap_or(pick);
    pick.min(cap).max(1) * 1024
}

/// Upper end of the memory slider (GB): half of the PC's RAM, at least 4, at most 32.
pub fn memory_slider_max_gb(total_gb: Option<u32>) -> u32 {
    total_gb.map(|t| (t / 2).clamp(4, 32)).unwrap_or(16)
}

/// Aikar's flags (G1GC tuning for Minecraft servers; from the PaperMC documentation).
pub fn aikar_flags(max_memory_mb: u32) -> Vec<String> {
    let big = max_memory_mb >= 12 * 1024;
    let mut v: Vec<String> = [
        "-XX:+UseG1GC",
        "-XX:+ParallelRefProcEnabled",
        "-XX:MaxGCPauseMillis=200",
        "-XX:+UnlockExperimentalVMOptions",
        "-XX:+DisableExplicitGC",
        "-XX:+AlwaysPreTouch",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let (new_size, max_new, region, reserve, ihop) =
        if big { ("40", "50", "16M", "15", "20") } else { ("30", "40", "8M", "20", "15") };
    v.extend([
        format!("-XX:G1NewSizePercent={new_size}"),
        format!("-XX:G1MaxNewSizePercent={max_new}"),
        format!("-XX:G1HeapRegionSize={region}"),
        format!("-XX:G1ReservePercent={reserve}"),
        "-XX:G1HeapWastePercent=5".into(),
        "-XX:G1MixedGCCountTarget=4".into(),
        format!("-XX:InitiatingHeapOccupancyPercent={ihop}"),
        "-XX:G1MixedGCLiveThresholdPercent=90".into(),
        "-XX:G1RSetUpdatingPauseTimePercent=5".into(),
        "-XX:SurvivorRatio=32".into(),
        "-XX:+PerfDisableSharedMem".into(),
        "-XX:MaxTenuringThreshold=1".into(),
    ]);
    v
}

/// Splits the JVM arguments field (whitespace separated, quotes kept together).
pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in s.chars() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => quote = Some(ch),
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

// ---------------------------------------------------------------------------
// Wizard

/// A card of the "Which server type?" step. `Hybrid` opens a second choice (Arclight, Mohist...).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeCard {
    Kind(ServerKind),
    Hybrid,
    Import,
}

impl TypeCard {
    /// The nine cards of frame 39, in grid order.
    pub const ALL: [TypeCard; 9] = [
        TypeCard::Kind(ServerKind::Paper),
        TypeCard::Kind(ServerKind::Purpur),
        TypeCard::Kind(ServerKind::Folia),
        TypeCard::Kind(ServerKind::Vanilla),
        TypeCard::Kind(ServerKind::Fabric),
        TypeCard::Kind(ServerKind::NeoForge),
        TypeCard::Kind(ServerKind::Forge),
        TypeCard::Hybrid,
        TypeCard::Import,
    ];

    /// Fluent id of the description.
    pub fn desc_id(self) -> &'static str {
        match self {
            TypeCard::Kind(ServerKind::Paper) => "local-type-paper-desc",
            TypeCard::Kind(ServerKind::Purpur) => "local-type-purpur-desc",
            TypeCard::Kind(ServerKind::Folia) => "local-type-folia-desc",
            TypeCard::Kind(ServerKind::Vanilla) => "local-type-vanilla-desc",
            TypeCard::Kind(ServerKind::Fabric) => "local-type-fabric-desc",
            TypeCard::Kind(ServerKind::NeoForge) => "local-type-neoforge-desc",
            TypeCard::Kind(ServerKind::Forge) => "local-type-forge-desc",
            TypeCard::Kind(_) | TypeCard::Hybrid => "local-type-hybrid-desc",
            TypeCard::Import => "local-type-import-desc",
        }
    }
}

/// Hybrid kinds offered behind the "Hybrid" card.
pub const HYBRIDS: [ServerKind; 9] = [
    ServerKind::ArclightNeoForge,
    ServerKind::ArclightForge,
    ServerKind::ArclightFabric,
    ServerKind::Mohist,
    ServerKind::Youer,
    ServerKind::Banner,
    ServerKind::Magma,
    ServerKind::Crucible,
    ServerKind::Thermos,
];

/// Whether the catalog of a kind lists snapshots (only Vanilla publishes server jars for them).
pub fn supports_snapshots(kind: ServerKind) -> bool {
    kind == ServerKind::Vanilla
}

/// Moves the selection in a grid of `cols` columns with the arrow keys.
pub fn grid_move(index: usize, len: usize, cols: usize, key: &str) -> usize {
    if len == 0 {
        return 0;
    }
    let next = match key {
        "left" => index.checked_sub(1),
        "right" => Some(index + 1),
        "up" => index.checked_sub(cols),
        "down" => Some(index + cols),
        _ => None,
    };
    next.filter(|n| *n < len).unwrap_or(index)
}

/// Groups game versions under their minor line (`1.21`, `1.20`) for the first `recent_groups`
/// lines; everything older lands in one "older" group (`None`).
pub fn version_group(id: &str, recent: &[String]) -> Option<String> {
    let line = minor_line(id)?;
    recent.contains(&line).then_some(line)
}

/// `1.21` of `1.21.4`; `26.1` of `26.1.2`; `None` for snapshots.
pub fn minor_line(id: &str) -> Option<String> {
    let mut parts = id.split('.');
    let a = parts.next()?;
    let b = parts.next()?;
    let b: String = b.chars().take_while(|c| c.is_ascii_digit()).collect();
    (a.chars().all(|c| c.is_ascii_digit()) && !b.is_empty()).then(|| format!("{a}.{b}"))
}

/// The typed name matches exactly (delete confirmation).
pub fn name_confirmed(typed: &str, name: &str) -> bool {
    typed.trim() == name.trim() && !name.trim().is_empty()
}

/// `C:\Users\bruno\Hermes\servers\survival-familia` → `…\servers\survival-familia`.
pub fn short_dir(path: &std::path::Path) -> String {
    let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let sep = std::path::MAIN_SEPARATOR;
    if parts.len() <= 2 {
        return path.display().to_string();
    }
    format!("…{sep}{}{sep}{}", parts[parts.len() - 2], parts[parts.len() - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_facts() {
        assert_eq!(console_fact("Bruno_MC joined the game"), Some(ConsoleFact::Joined("Bruno_MC".into())));
        assert_eq!(console_fact("Ana_Bia left the game"), Some(ConsoleFact::Left("Ana_Bia".into())));
        assert_eq!(console_fact("<x> I joined the game"), None, "chat is not a join");
        assert_eq!(console_fact("TPS from last 1m, 5m, 15m: 19.8, 20.0, *20.0"), Some(ConsoleFact::Tps(19.8)));
        assert_eq!(console_fact("TPS from last 1m, 5m, 15m: *20.1, 20.0, 20.0"), Some(ConsoleFact::Tps(20.)));
        assert_eq!(console_fact("Preparing spawn area: 62%"), Some(ConsoleFact::Progress(62)));
        assert_eq!(
            console_fact("There are 2 of a max of 10 players online: Bruno_MC, Ana_Bia"),
            Some(ConsoleFact::Players { names: vec!["Bruno_MC".into(), "Ana_Bia".into()], max: 10 })
        );
        assert_eq!(console_fact("Done (6.874s)! For help, type \"help\""), None);
        assert_eq!(
            console_fact("System chat: There are 0 of a max of 10 players online: "),
            Some(ConsoleFact::Players { names: vec![], max: 10 })
        );
        let mut p = Vec::new();
        apply_players(&mut p, &ConsoleFact::Joined("a".into()));
        apply_players(&mut p, &ConsoleFact::Joined("b".into()));
        apply_players(&mut p, &ConsoleFact::Joined("a".into()));
        apply_players(&mut p, &ConsoleFact::Left("a".into()));
        assert_eq!(p, vec!["b".to_owned()]);
    }

    #[test]
    fn crash_causes() {
        let lines = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            crash_cause(&lines(&[
                "[OldCombat] Enabling OldCombat v1.0.2",
                "Error occurred while enabling OldCombat v1.0.2 (Is it up to date?)",
                "java.lang.UnsupportedOperationException: Folia does not support BukkitScheduler",
            ])),
            Some(CrashCause::Plugin("OldCombat".into()))
        );
        assert_eq!(
            crash_cause(&lines(&["Could not load 'plugins/Broken.jar' in folder 'plugins'"])),
            Some(CrashCause::Plugin("Broken".into()))
        );
        assert_eq!(
            crash_cause(&lines(&["java.lang.OutOfMemoryError: Java heap space"])),
            Some(CrashCause::OutOfMemory)
        );
        assert_eq!(crash_cause(&lines(&["**** FAILED TO BIND TO PORT!"])), Some(CrashCause::PortInUse));
        assert_eq!(
            crash_cause(&lines(&["java.lang.UnsupportedClassVersionError: net/minecraft/..."])),
            Some(CrashCause::JavaTooOld)
        );
        assert_eq!(
            crash_cause(&lines(&["You need to agree to the EULA in order to run the server."])),
            Some(CrashCause::Eula)
        );
        assert_eq!(crash_cause(&lines(&["Stopping server"])), None);
    }

    #[test]
    fn auto_restart_pauses_after_three_in_ten_minutes() {
        let now = Instant::now() + Duration::from_secs(3600);
        assert!(may_auto_restart(&[], now));
        let recent = [now - Duration::from_secs(60), now - Duration::from_secs(120)];
        assert!(may_auto_restart(&recent, now));
        let three = [now - Duration::from_secs(60), now - Duration::from_secs(120), now - Duration::from_secs(180)];
        assert!(!may_auto_restart(&three, now));
        let old = [now - Duration::from_secs(60), now - Duration::from_secs(120), now - Duration::from_secs(700)];
        assert!(may_auto_restart(&old, now), "attempts older than the window do not count");
    }

    #[test]
    fn ports() {
        assert_eq!(next_free_port(25565, &[25565, 25566], |_| false), Some(25567));
        assert_eq!(next_free_port(25565, &[], |p| p == 25565), Some(25566));
        assert_eq!(next_free_port(80, &[], |_| false), Some(1024));
        assert_eq!(conflicting_ports(&[25565, 25566, 25565]), vec![25565]);
        assert_eq!(parse_port("25570"), Some(25570));
        assert_eq!(parse_port("80"), None);
        assert_eq!(parse_port("x"), None);
    }

    #[test]
    fn memory_and_flags() {
        assert_eq!(recommended_memory_gb(ServerKind::Paper, 10), (2, 4));
        assert_eq!(recommended_memory_gb(ServerKind::NeoForge, 10), (4, 8));
        assert_eq!(recommended_memory_gb(ServerKind::Mohist, 10), (6, 10));
        assert_eq!(default_memory_mb(ServerKind::Paper, 10, Some(32)), 3 * 1024);
        assert_eq!(default_memory_mb(ServerKind::NeoForge, 10, Some(8)), 4 * 1024, "capped at half the RAM");
        assert_eq!(memory_slider_max_gb(Some(32)), 16);
        assert_eq!(memory_slider_max_gb(Some(4)), 4);
        let flags = aikar_flags(4096);
        assert!(flags.contains(&"-XX:+UseG1GC".to_owned()));
        assert!(flags.contains(&"-XX:G1NewSizePercent=30".to_owned()));
        assert!(aikar_flags(16384).contains(&"-XX:G1NewSizePercent=40".to_owned()));
        assert_eq!(split_args(" -Xss1M  \"-Dx=a b\" -Dy "), vec!["-Xss1M", "-Dx=a b", "-Dy"]);
    }

    #[test]
    fn wizard_helpers() {
        assert_eq!(grid_move(0, 9, 3, "right"), 1);
        assert_eq!(grid_move(0, 9, 3, "left"), 0);
        assert_eq!(grid_move(1, 9, 3, "down"), 4);
        assert_eq!(grid_move(7, 9, 3, "down"), 7);
        assert_eq!(grid_move(4, 9, 3, "up"), 1);
        assert_eq!(minor_line("1.21.4").as_deref(), Some("1.21"));
        assert_eq!(minor_line("1.21").as_deref(), Some("1.21"));
        assert_eq!(minor_line("26.1.2").as_deref(), Some("26.1"));
        assert_eq!(minor_line("25w03a"), None);
        let recent = vec!["1.21".to_owned(), "1.20".to_owned()];
        assert_eq!(version_group("1.20.6", &recent).as_deref(), Some("1.20"));
        assert_eq!(version_group("1.19.4", &recent), None);
        assert!(supports_snapshots(ServerKind::Vanilla) && !supports_snapshots(ServerKind::Paper));
        assert!(name_confirmed("Survival Família", "Survival Família"));
        assert!(!name_confirmed("Survival Famil", "Survival Família"));
        assert!(TypeCard::ALL.contains(&TypeCard::Import));
    }

    #[test]
    fn short_dirs() {
        let p = std::path::Path::new("C:/Users/bruno/Hermes/servers/survival-familia");
        let s = short_dir(p);
        assert!(s.starts_with('…') && s.ends_with("survival-familia") && s.contains("servers"));
    }
}
