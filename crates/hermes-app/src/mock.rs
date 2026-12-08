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
    };
    vm.sandbox = profile;
    vm.config = Some(std::sync::Arc::new(cfg));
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
