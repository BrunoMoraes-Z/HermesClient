//! Mock data for the UI phase. Isolated on purpose: the domain integration replaces these functions
//! with real sources (instance store, running sessions, job manager) without touching the views.

use gpui_kit::assets::IconName;
use hermes_core::{LoaderKind, SandboxProfile};
use hermes_theme::Rgba;

use crate::model::*;

pub fn groups() -> Vec<Group> {
    [("tech", "Technology"), ("adventure", "Adventure & RPG"), ("vanilla", "Vanilla+"), ("archive", "Archive")]
        .into_iter()
        .map(|(id, name)| Group { id: id.into(), name: name.into(), collapsed: matches!(id, "vanilla" | "archive") })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn inst(
    id: &str,
    name: &str,
    group: &str,
    loader: LoaderKind,
    mc: &str,
    glyph: IconName,
    colors: (u32, u32),
    status: InstanceStatus,
    hours: Option<u64>,
    last_played_days: Option<u32>,
) -> InstanceVm {
    InstanceVm {
        id: id.into(),
        name: name.into(),
        group: group.into(),
        loader,
        bedrock: None,
        loader_version: match loader {
            LoaderKind::Fabric => "0.16.9",
            LoaderKind::Forge => "47.3.0",
            LoaderKind::NeoForge => "21.1.77",
            LoaderKind::Quilt => "0.27.1",
            LoaderKind::Vanilla => "",
        }
        .into(),
        mc_version: mc.into(),
        java: if mc.starts_with("1.21") {
            21
        } else if mc.starts_with("1.20") {
            17
        } else {
            8
        },
        art: InstanceArt { glyph, from: Rgba::hex(colors.0), to: Rgba::hex(colors.1), image: None },
        sandbox_ok: !matches!(status, InstanceStatus::Alerts { .. }),
        status,
        play_secs: hours.map(|h| h * 3600),
        last_played_days,
        last_session_secs: 2 * 3600 + 5 * 60,
        sessions: hours.map(|h| (h / 2).max(1) as u32).unwrap_or(0),
        sandbox: SandboxProfile::Balanced,
        dir: None,
        config: None,
        read_only: false,
        last_played_ts: last_played_days.map(|d| 1_765_000_000 - i64::from(d) * 86_400),
    }
}

/// Screenshot helper: `HERMES_MOCK_SANDBOX=<strict|balanced|off>[,mic][,net-list][,clipboard]`
/// gives the mock Cobblemon instance an editable config with that profile and permission
/// overrides (instance Settings → Sandbox, header chip "+N").
fn mock_sandbox(vm: &mut InstanceVm) {
    use hermes_core::instance::*;
    use hermes_core::sandbox::NetworkPolicy;
    use hermes_core::{InstanceId, Permission};
    let Ok(spec) = std::env::var("HERMES_MOCK_SANDBOX") else { return };
    let mut parts = spec.split(',');
    let profile = match parts.next() {
        Some("strict") => SandboxProfile::Strict,
        Some("off") => SandboxProfile::Off,
        _ => SandboxProfile::Balanced,
    };
    let mut sandbox = SandboxSettings { profile, ..Default::default() };
    for p in parts {
        match p {
            "mic" => sandbox.overrides.microphone = Some(Permission::Allow),
            "net-list" => sandbox.overrides.network = Some(NetworkPolicy::ServerList),
            "clipboard" => sandbox.overrides.clipboard = Some(Permission::Allow),
            _ => {}
        }
    }
    let Some(id) = InstanceId::parse(&vm.id) else { return };
    let cfg = InstanceConfig {
        schema_version: INSTANCE_SCHEMA_VERSION,
        instance: InstanceMeta {
            id,
            name: vm.name.to_string(),
            group: None,
            icon: None,
            created: time::OffsetDateTime::UNIX_EPOCH,
            notes: String::new(),
        },
        game: GameSpec { version: vm.mc_version.to_string(), version_sha1: None },
        loader: LoaderSpec { kind: vm.loader, version: Some(vm.loader_version.to_string()) },
        java: Default::default(),
        window: Default::default(),
        launch: Default::default(),
        source: None,
        sandbox,
        jar_mods: Vec::new(),
        bedrock: None,
    };
    vm.sandbox = profile;
    vm.config = Some(std::sync::Arc::new(cfg));
}

/// `HERMES_MOCK_BEDROCK=1`: two Bedrock shortcuts in their own group (screens 69–72).
pub fn bedrock_instances() -> Vec<InstanceVm> {
    use hermes_core::instance::{BedrockSpec, BedrockTarget};
    let make = |id: &str, name: &str, glyph, colors, hours, days, target| {
        let mut vm = inst(
            id,
            name,
            "bedrock",
            LoaderKind::Vanilla,
            "26.71",
            glyph,
            colors,
            InstanceStatus::Idle,
            Some(hours),
            Some(days),
        );
        vm.bedrock = Some(BedrockSpec { target });
        vm.java = 0;
        vm
    };
    vec![
        make("bedrock", "Bedrock", IconName::Box, (0x3DBE7E, 0x23885A), 18, 0, BedrockTarget::Menu),
        make(
            "bedrock-smp",
            "Friends server",
            IconName::Atom,
            (0x2FC2C8, 0x1A8E99),
            6,
            1,
            BedrockTarget::Server { name: "Friends SMP".into(), host: "play.friends.example".into(), port: 19132 },
        ),
    ]
}

/// The game, worlds and servers the mock Bedrock screens show.
pub fn bedrock_environment(missing: bool) -> (Option<hermes_bedrock::Install>, hermes_bedrock::BedrockData) {
    use hermes_bedrock::{BedrockData, Install, Server, World};
    let install = (!missing).then(|| Install {
        package_version: "1.26.7101.0".into(),
        version: "26.71".into(),
        install_dir: Default::default(),
    });
    let ago = |hours: u64| std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(hours * 3600));
    let worlds = [("Mountain village", 2), ("Test city", 72), ("Lighthouse island", 170), ("Parkour", 340)]
        .into_iter()
        // `HERMES_MOCK_BEDROCK=many`: enough worlds to scroll.
        .cycle()
        .take(if std::env::var("HERMES_MOCK_BEDROCK").is_ok_and(|v| v == "many") { 14 } else { 4 })
        .enumerate()
        .map(|(i, (name, hours))| World {
            id: format!("mock-world-{i}"),
            name: name.into(),
            dir: Default::default(),
            icon: None,
            last_played: ago(hours),
        })
        .collect();
    let servers =
        [("Friends SMP", "play.friends.example"), ("Skyblock", "sky.example.com"), ("Minigames", "mini.example.com")]
            .into_iter()
            .map(|(name, host)| Server { name: name.into(), host: host.into(), port: 19132 })
            .collect();
    let experiences = [("Winter Games", 1), ("Farm Challenge", 96)]
        .into_iter()
        .enumerate()
        .map(|(i, (name, hours))| hermes_bedrock::Experience {
            id: format!("00000000-0000-0000-0000-{i:012}"),
            name: name.into(),
            last_joined: ago(hours),
        })
        .collect();
    (install, BedrockData { root: None, worlds, servers, experiences })
}

pub fn instances() -> Vec<InstanceVm> {
    use InstanceStatus::*;
    use LoaderKind::*;
    let mut cobblemon = inst(
        "cobblemon",
        "Cobblemon Official",
        "adventure",
        Fabric,
        "1.21.1",
        IconName::Sparkles,
        (0xF2B33D, 0xC97A1A),
        Alerts { count: 2 },
        Some(41),
        Some(1),
    );
    cobblemon.play_secs = Some(41 * 3600 + 12 * 60);
    cobblemon.sessions = 87;
    mock_sandbox(&mut cobblemon);
    vec![
        inst(
            "create-ab",
            "Create: Above & Beyond",
            "tech",
            Forge,
            "1.16.5",
            IconName::Cog,
            (0xE07B2E, 0xB4521A),
            Running,
            Some(312),
            Some(0),
        ),
        inst(
            "atm10",
            "All the Mods 10",
            "tech",
            NeoForge,
            "1.21.1",
            IconName::Atom,
            (0x4A63E0, 0x2F3FB0),
            UpdateAvailable { version: "2.14".into() },
            Some(87),
            Some(2),
        ),
        inst(
            "gtnh",
            "GregTech: New Horizons",
            "tech",
            Forge,
            "1.7.10",
            IconName::Factory,
            (0x6B7480, 0x454C56),
            Idle,
            Some(10_532),
            Some(3),
        ),
        inst(
            "mekanism",
            "Mekanism Solo",
            "tech",
            NeoForge,
            "1.21.1",
            IconName::Zap,
            (0x2FC2C8, 0x1A8E99),
            Installing { progress: 0.62 },
            None,
            None,
        ),
        inst(
            "bettermc",
            "Better MC [FORGE]",
            "adventure",
            Forge,
            "1.20.1",
            IconName::Swords,
            (0xD9473F, 0xA3261F),
            Idle,
            Some(64),
            Some(1),
        ),
        inst(
            "prominence",
            "Prominence II",
            "adventure",
            Fabric,
            "1.20.1",
            IconName::Castle,
            (0x8A4FD8, 0x5B2BA6),
            Idle,
            Some(5),
            Some(7),
        ),
        cobblemon,
        inst(
            "fo",
            "Fabulously Optimized",
            "vanilla",
            Fabric,
            "1.21.1",
            IconName::Gauge,
            (0x3DBE7E, 0x23885A),
            Idle,
            Some(120),
            Some(10),
        ),
        inst(
            "vanilla",
            "Vanilla 1.21",
            "vanilla",
            Vanilla,
            "1.21.4",
            IconName::Box,
            (0x7DA35A, 0x527538),
            Idle,
            Some(410),
            Some(21),
        ),
        inst(
            "skyfactory",
            "SkyFactory 4",
            "archive",
            Forge,
            "1.12.2",
            IconName::TreePine,
            (0x5BA8E8, 0x2F6FB0),
            Idle,
            Some(2_210),
            Some(400),
        ),
        inst(
            "rlcraft",
            "RLCraft",
            "archive",
            Forge,
            "1.12.2",
            IconName::Skull,
            (0x9C3B3B, 0x5E1E1E),
            Idle,
            Some(1_830),
            Some(380),
        ),
        inst(
            "pixelmon",
            "Pixelmon Reforged",
            "archive",
            Forge,
            "1.16.5",
            IconName::Egg,
            (0xE0559F, 0xA8306E),
            Idle,
            Some(1_420),
            Some(300),
        ),
        inst(
            "enigmatica",
            "Enigmatica 6",
            "archive",
            Forge,
            "1.16.5",
            IconName::FlaskConical,
            (0x4FB0A8, 0x2B7A74),
            Idle,
            Some(3_200),
            Some(200),
        ),
        inst(
            "beta",
            "Beta 1.7.3",
            "archive",
            Vanilla,
            "b1.7.3",
            IconName::Pickaxe,
            (0x8C7355, 0x5E4A33),
            Idle,
            Some(1_356),
            Some(600),
        ),
        inst(
            "classic125",
            "Old School 1.2.5",
            "archive",
            Vanilla,
            "1.2.5",
            IconName::Hammer,
            (0xA0784C, 0x6B4E2E),
            Idle,
            Some(212),
            Some(45),
        ),
    ]
}

pub fn summary() -> LibrarySummary {
    LibrarySummary { disk_gb: Some(38.2) }
}

#[allow(clippy::too_many_arguments)]
fn m(
    name: &str,
    author: Option<&str>,
    version: Option<&str>,
    source: ContentSource,
    status: ContentStatus,
    enabled: bool,
    glyph: IconName,
    color: u32,
) -> ModVm {
    ModVm {
        file_name: format!("{}.jar", name.to_lowercase().replace(' ', "-")),
        path: None,
        sha1: None,
        sha512: None,
        size: 0,
        update: (status == ContentStatus::UpdateAvailable).then(|| ModUpdate {
            version_number: match name {
                "Fabric API" => "0.116.1+1.21.1",
                "Iris Shaders" => "1.8.4",
                _ => "latest",
            }
            .into(),
            version_id: String::new(),
            file_name: String::new(),
            url: String::new(),
            sha1: None,
            sha512: None,
            size: 0,
        }),
        name: name.into(),
        author: author.map(Into::into),
        version: version.map(Into::into),
        source,
        status,
        enabled,
        glyph,
        color: Rgba::hex(color),
        icon: mock_icon(name),
        kind: hermes_instance::content::ContentKind::Mod,
        formats: if source == ContentSource::Local {
            Vec::new()
        } else {
            vec![hermes_instance::content::ModFormat::Fabric]
        },
    }
}

/// Real project ids of the mock mods (their icons load with `HERMES_MOCK_ICONS=1`).
fn mock_icon(name: &str) -> crate::model::ContentIconSource {
    use crate::model::ContentIconSource as I;
    match name {
        "Cobblemon" => I::Modrinth("MdwFAVRL".into()),
        "Fabric API" => I::Modrinth("P7dR8mSH".into()),
        "Sodium" => I::Modrinth("AANobbMI".into()),
        "Iris Shaders" => I::Modrinth("YL57xq9U".into()),
        "Jade" => I::CurseForge(324717),
        "Xaero's Minimap" => I::CurseForge(263420),
        _ => I::File,
    }
}

/// A mod "installed" from Discover in mock mode.
pub fn installed_mod(name: &str, author: &str) -> ModVm {
    let author = (!author.is_empty()).then_some(author);
    m(name, author, Some("latest"), ContentSource::Modrinth, ContentStatus::Verified, true, IconName::Puzzle, 0x3DBE7E)
}

pub fn mods() -> Vec<ModVm> {
    use ContentSource::*;
    use ContentStatus::*;
    vec![
        m(
            "Cobblemon",
            Some("The Cobblemon Team"),
            Some("1.6.1"),
            Modrinth,
            Verified,
            true,
            IconName::Sparkles,
            0xF2B33D,
        ),
        m(
            "Fabric API",
            Some("modmuss50"),
            Some("0.115.0+1.21.1"),
            Modrinth,
            UpdateAvailable,
            true,
            IconName::Box,
            0xD9B48A,
        ),
        m("Sodium", Some("jellysquid3"), Some("0.6.5"), Modrinth, Verified, true, IconName::Gauge, 0x3DBE7E),
        m("Iris Shaders", Some("coderbot"), Some("1.8.1"), Modrinth, UpdateAvailable, true, IconName::Sun, 0x8B6CF0),
        m("Jade", Some("Snownee"), Some("15.8.3"), CurseForge, Verified, true, IconName::Search, 0x4F6CF0),
        m("Xaero's Minimap", Some("xaero96"), Some("24.6.1"), CurseForge, Verified, false, IconName::Map, 0x2F9C95),
        m("coolmod-1.0.jar", None, None, Local, Unverified, true, IconName::Square, 0x7A8494),
    ]
}

/// Jar mods of the mock legacy instances (Content → Jar mods). `HERMES_MOCK_JARMODS=mismatch`
/// swaps the 1.2.5 instance's ModLoader for a 1.2.4 build (screenshots of the warning).
pub fn jar_mods(instance_id: &str) -> Vec<crate::services::jarmods::JarModVm> {
    use crate::services::jarmods::{JarModOrigin, JarModStatus, JarModVm};
    use hermes_launch::legacy::modloader::JarModKind;
    if instance_id != "classic125" {
        return Vec::new();
    }
    let mismatch = std::env::var("HERMES_MOCK_JARMODS").is_ok_and(|v| v == "mismatch");
    let row = |file: &str,
               kind: JarModKind,
               version: Option<&str>,
               status: JarModStatus,
               origin: JarModOrigin,
               enabled: bool,
               before: bool,
               size: u64| JarModVm {
        path: format!("jarmods/{file}"),
        file_name: file.into(),
        enabled,
        before_loader: before,
        origin,
        kind: Some(kind),
        version: version.map(Into::into),
        status,
        size,
        abs: None,
    };
    let modloader = if mismatch {
        row(
            "ModLoader 1.2.4.zip",
            JarModKind::ModLoader,
            Some("1.2.4"),
            JarModStatus::Mismatch { built_for: "1.2.4".into() },
            JarModOrigin::User,
            true,
            true,
            77_412,
        )
    } else {
        row(
            "ModLoader 1.2.5.zip",
            JarModKind::ModLoader,
            Some("1.2.5"),
            JarModStatus::Verified,
            JarModOrigin::User,
            true,
            true,
            78_015,
        )
    };
    vec![
        modloader,
        row(
            "Rei's Minimap v3.2_05.zip",
            JarModKind::Other,
            None,
            JarModStatus::Ok,
            JarModOrigin::User,
            true,
            false,
            221_304,
        ),
        row(
            "TooManyItems 2012-04-07.zip",
            JarModKind::Other,
            None,
            JarModStatus::Ok,
            JarModOrigin::User,
            false,
            false,
            96_880,
        ),
        row(
            "OptiFine_1.2.5_HD_C7.zip",
            JarModKind::Other,
            None,
            JarModStatus::Ok,
            JarModOrigin::Imported,
            true,
            false,
            652_118,
        ),
    ]
}

/// Pending manual downloads of the mock instances (Content → "Missing files" banner; Play on
/// Cobblemon shows the launch guard).
pub fn pending_manual() -> std::collections::HashMap<String, Vec<crate::services::manual::PendingFile>> {
    use crate::services::manual::PendingFile;
    use hermes_platforms::{FileHashes, ManualDownload, Platform};
    let file =
        |title: &str, slug: &str, project: &str, file_id: &str, name: &str, dest: &str, size: u64, required: bool| {
            PendingFile::new(
                ManualDownload {
                    platform: Platform::CurseForge,
                    page_url: format!("https://www.curseforge.com/minecraft/{slug}/download/{file_id}"),
                    file_name: name.into(),
                    project_id: project.into(),
                    file_id: file_id.into(),
                    size: Some(size),
                    hashes: FileHashes { sha1: Some("0".repeat(40)), murmur2: Some(1), ..FileHashes::default() },
                    dest_rel: Some(format!("{dest}/{name}")),
                },
                Some(title.into()),
                required,
            )
        };
    let mut map = std::collections::HashMap::new();
    map.insert(
        "cobblemon".to_owned(),
        vec![
            file(
                "Xaero's World Map",
                "mc-mods/xaeros-world-map",
                "317780",
                "5658219",
                "XaerosWorldMap_1.39.2_Fabric_1.21.jar",
                "mods",
                1_284_311,
                true,
            ),
            file(
                "Cobblemon Additions",
                "mc-mods/cobblemon-additions",
                "1028456",
                "5811094",
                "cobblemon-additions-2.3.0.jar",
                "mods",
                412_908,
                true,
            ),
            file(
                "Cobblemon Pastel Pack",
                "texture-packs/cobblemon-pastel",
                "1094471",
                "5790333",
                "Cobblemon-Pastel-1.3.zip",
                "resourcepacks",
                8_902_114,
                false,
            ),
        ],
    );
    map
}

/// Log lines of the mock running session (Logs tab).
pub fn log_lines() -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    vec![
        ("12:41:02", "INFO", "main", "Setting user: Bruno_MC"),
        ("12:41:03", "INFO", "main", "Loading Minecraft 1.21.1 with Fabric Loader 0.16.9"),
        (
            "12:41:04",
            "INFO",
            "FabricLoader",
            "Loading 142 mods: cobblemon 1.6.1, fabric-api 0.115.0, sodium 0.6.5, ...",
        ),
        ("12:41:07", "WARN", "Sodium", "Detected outdated graphics driver (NVIDIA 531.18). Consider updating."),
        (
            "12:41:09",
            "SANDBOX",
            "broker",
            "Mediated request: open URL https://cobblemon.com/wiki (allowed by the user)",
        ),
        ("12:41:12", "INFO", "Render thread", "Backend library: LWJGL version 3.3.3"),
        (
            "12:41:15",
            "SANDBOX",
            "policy",
            "Blocked: read of %LOCALAPPDATA%\\Google\\Chrome\\User Data\\Default\\Cookies by coolmod-1.0.jar",
        ),
        ("12:41:15", "ERROR", "coolmod", "java.nio.file.AccessDeniedException: C:\\Users\\...\\Cookies"),
        ("12:41:18", "INFO", "Render thread", "Created: 2048x1024x4 minecraft:textures/atlas/blocks.png-atlas"),
        ("12:41:22", "INFO", "Server thread", "Preparing level \"Mundo Cobblemon\""),
        ("12:41:25", "INFO", "Render thread", "Connecting to play.cobblebr.com.br, 25565"),
    ]
}

/// Versions of the "All the Mods 10" modpack (mock update dialog), newest first.
pub fn pack_versions() -> Vec<hermes_platforms::ProjectVersion> {
    use hermes_platforms::{Platform, ProjectVersion, ReleaseChannel};
    let v = |id: &str, number: &str, ch: ReleaseChannel, date: &str, changelog: Option<&str>| ProjectVersion {
        platform: Platform::CurseForge,
        id: id.into(),
        project_id: "925200".into(),
        name: format!("All the Mods 10-{number}"),
        version_number: number.into(),
        channel: ch,
        game_versions: vec!["1.21.1".into()],
        loaders: vec!["neoforge".into()],
        date: date.into(),
        files: Vec::new(),
        dependencies: Vec::new(),
        changelog: changelog.map(Into::into),
    };
    vec![
        v("6400003", "2.15-beta", ReleaseChannel::Beta, "2026-12-05T18:20:00Z", None),
        v(
            "6400002",
            "2.14",
            ReleaseChannel::Release,
            "2026-11-28T12:00:00Z",
            Some(
                "## 2.14\n- Updated Create to 6.0.8 and Mekanism to 10.7.15\n- Added Sophisticated Storage in Motion\n- Removed Building Gadgets 2 (now part of the base pack)\n- Rebalanced Allthemodium tool tiers\n- Fixed a crash when opening the quest book on servers",
            ),
        ),
        v("6400001", "2.13", ReleaseChannel::Release, "2026-11-02T09:30:00Z", None),
        v("6400000", "2.12", ReleaseChannel::Release, "2026-10-10T09:30:00Z", None),
    ]
}

/// The update shown on the "All the Mods 10" card and instance page.
pub fn pack_update() -> crate::services::pack_updates::PackUpdateInfo {
    let latest =
        pack_versions().into_iter().find(|v| v.version_number == "2.14").unwrap_or_else(|| pack_versions().remove(0));
    crate::services::pack_updates::PackUpdateInfo { current: Some("2.13".into()), latest }
}

/// Dry-run result of the mock update (2.13 → 2.14).
pub fn pack_analysis() -> crate::services::pack_apply::Analysis {
    crate::services::pack_apply::Analysis {
        summary: hermes_instance::modpack::UpdateSummary {
            mods_added: vec!["sophisticatedstorageinmotion-1.21.1-0.10.4.jar".into()],
            mods_updated: vec![
                "create-1.21.1-6.0.8.jar".into(),
                "Mekanism-1.21.1-10.7.15.81.jar".into(),
                "allthemodium-1.21.1-2.9.0.jar".into(),
                "ftbquests-neoforge-2101.1.14.jar".into(),
            ],
            mods_removed: vec!["buildinggadgets2-1.3.8.jar".into()],
            files_added: 3,
            files_changed: 41,
            files_removed: 2,
            conflicts: vec!["config/jei/jei-client.ini".into(), "options.txt".into()],
            kept_modified: Vec::new(),
        },
        loader_change: Some(crate::services::loader_change::GameLoaderChange {
            game_version: "1.21.1".into(),
            loader: LoaderKind::NeoForge,
            loader_version: Some("21.1.180".into()),
        }),
        download_bytes: 187_400_000,
        manual: 0,
        reconstructed: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_instance_belongs_to_a_known_group() {
        let groups = groups();
        for i in instances() {
            assert!(groups.iter().any(|g| g.id == i.group), "{}", i.id);
            assert!(i.dir.is_none());
        }
        assert_eq!(instances().len(), 15);
    }
}
