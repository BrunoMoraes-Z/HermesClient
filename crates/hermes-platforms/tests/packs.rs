//! `.mrpack` and CurseForge zip parsing: valid packs and malicious archives.

use std::io::{Cursor, Write};

use hermes_core::LoaderKind;
use hermes_platforms::curseforge::{CfProject, apply_manual};
use hermes_platforms::pack::{
    self, MrpackOptions, OpenedPack, PackError, PackFormat, PackLimits, parse_curseforge_pack, parse_mrpack,
};
use hermes_platforms::{
    FileHashes, Platform, ProjectDetails, ProjectType, ProjectVersion, ReleaseChannel, SideSupport, VersionFile,
};
use zip::write::SimpleFileOptions;

const SHA1: &str = "bcdbf37d9494e405cba210d7a80ed58e756297b5";
const SHA512: &str = "81c64f9c2d3402dfa43ee54d8f5a054f5243bfb08984e3addcab9fe885073c79c43c1c8c41e8f30b625d26a656f82a8e5f370bbbbf222ff1c08f4b324edb7ea4";

fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        if name.ends_with('/') {
            w.add_directory(*name, SimpleFileOptions::default()).unwrap();
        } else {
            w.start_file(*name, SimpleFileOptions::default()).unwrap();
            w.write_all(data).unwrap();
        }
    }
    w.finish().unwrap().into_inner()
}

fn index(files: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "formatVersion": 1,
        "game": "minecraft",
        "versionId": "1.2.0",
        "name": "Test Pack",
        "summary": "A pack",
        "files": files,
        "dependencies": { "minecraft": "1.20.1", "fabric-loader": "0.15.11" }
    }))
    .unwrap()
}

fn mr_file(path: &str, url: &str, client: &str) -> serde_json::Value {
    serde_json::json!({
        "path": path,
        "hashes": { "sha1": SHA1, "sha512": SHA512 },
        "env": { "client": client, "server": "required" },
        "downloads": [url],
        "fileSize": 971552
    })
}

fn valid_mrpack() -> Vec<u8> {
    let idx = index(serde_json::json!([
        mr_file("mods/sodium.jar", "https://cdn.modrinth.com/data/AANobbMI/versions/OihdIimA/sodium.jar", "required"),
        mr_file("mods/optional.jar", "https://github.com/o/r/releases/download/v1/optional.jar", "optional"),
        mr_file("mods/server-only.jar", "https://cdn.modrinth.com/data/x/server-only.jar", "unsupported"),
    ]));
    zip_bytes(&[
        ("modrinth.index.json", &idx),
        ("overrides/", b""),
        ("overrides/config/a.toml", b"base"),
        ("overrides/options.txt", b"base-options"),
        ("client-overrides/options.txt", b"client-options"),
        ("server-overrides/server.properties", b"x"),
    ])
}

#[test]
fn valid_mrpack_produces_plan() {
    let (plan, mut archive) =
        parse_mrpack(Cursor::new(valid_mrpack()), PackLimits::default(), &MrpackOptions::default()).unwrap();
    assert_eq!(plan.format, PackFormat::Modrinth);
    assert_eq!(plan.name, "Test Pack");
    assert_eq!(plan.version.as_deref(), Some("1.2.0"));
    assert_eq!(plan.game_version, "1.20.1");
    assert_eq!(plan.loader, LoaderKind::Fabric);
    assert_eq!(plan.loader_version.as_deref(), Some("0.15.11"));
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);

    // env.client = unsupported is skipped; optional is kept and flagged.
    let paths: Vec<_> = plan.downloads.iter().map(|d| d.dest_rel.as_str()).collect();
    assert_eq!(paths, vec!["mods/sodium.jar", "mods/optional.jar"]);
    assert!(!plan.downloads[0].optional);
    assert!(plan.downloads[1].optional && plan.downloads[1].enabled_by_default);
    assert_eq!(plan.downloads[0].hashes.sha512.as_deref(), Some(SHA512));

    let root = std::path::Path::new("instance");
    let spec = plan.downloads[0].to_download_spec(root).unwrap();
    assert_eq!(spec.dest, root.join("mods").join("sodium.jar"));
    assert_eq!(spec.hash, Some(hermes_net::Hash::Sha512(SHA512.into())));
    assert_eq!(spec.size, Some(971_552));

    // client-overrides wins over overrides; server-overrides is ignored.
    let overrides: Vec<_> = plan.overrides.iter().map(|o| (o.zip_path.as_str(), o.dest_rel.as_str())).collect();
    assert_eq!(
        overrides,
        vec![("overrides/config/a.toml", "config/a.toml"), ("client-overrides/options.txt", "options.txt")]
    );

    let dir = tempfile::tempdir().unwrap();
    let written = archive.extract_overrides(&plan.overrides, dir.path()).unwrap();
    assert_eq!(written, (b"base".len() + b"client-options".len()) as u64);
    assert_eq!(std::fs::read(dir.path().join("options.txt")).unwrap(), b"client-options");
    assert_eq!(std::fs::read(dir.path().join("config/a.toml")).unwrap(), b"base");
}

#[test]
fn zip_slip_entry_is_rejected() {
    for evil in ["overrides/../../evil.bat", "../evil.jar", "/abs/evil", "C:/Windows/evil.dll", "overrides\\..\\..\\x"]
    {
        let bytes = zip_bytes(&[("modrinth.index.json", &index(serde_json::json!([]))), (evil, b"pwned")]);
        let err = parse_mrpack(Cursor::new(bytes), PackLimits::default(), &MrpackOptions::default()).unwrap_err();
        assert!(matches!(err, PackError::UnsafePath { .. }), "{evil}: {err:?}");
    }
}

#[test]
fn traversal_in_index_path_is_rejected() {
    for evil in ["../../.bashrc", "/etc/cron.d/x", "C:\\Users\\x\\evil.exe", "mods/../../x.jar"] {
        let idx = index(serde_json::json!([mr_file(evil, "https://cdn.modrinth.com/data/a/b.jar", "required")]));
        let bytes = zip_bytes(&[("modrinth.index.json", &idx)]);
        let err = parse_mrpack(Cursor::new(bytes), PackLimits::default(), &MrpackOptions::default()).unwrap_err();
        assert!(matches!(err, PackError::UnsafePath { .. }), "{evil}: {err:?}");
    }
}

#[test]
fn symlink_entry_is_rejected() {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    w.start_file("modrinth.index.json", SimpleFileOptions::default()).unwrap();
    w.write_all(&index(serde_json::json!([]))).unwrap();
    w.add_symlink("overrides/mods", "/etc", SimpleFileOptions::default()).unwrap();
    let bytes = w.finish().unwrap().into_inner();
    let err = parse_mrpack(Cursor::new(bytes), PackLimits::default(), &MrpackOptions::default()).unwrap_err();
    assert!(matches!(err, PackError::Symlink(_)), "{err:?}");
}

#[test]
fn disallowed_download_domain_is_rejected_unless_overridden() {
    let idx = index(serde_json::json!([mr_file("mods/x.jar", "https://evil.example.com/x.jar", "required")]));
    let bytes = zip_bytes(&[("modrinth.index.json", &idx)]);
    let err = parse_mrpack(Cursor::new(bytes.clone()), PackLimits::default(), &MrpackOptions::default()).unwrap_err();
    assert!(matches!(err, PackError::DisallowedDomain { .. }), "{err:?}");

    let opts = MrpackOptions { allow_other_domains: true, ..MrpackOptions::default() };
    let (plan, _) = parse_mrpack(Cursor::new(bytes), PackLimits::default(), &opts).unwrap();
    assert_eq!(plan.downloads[0].urls, vec!["https://evil.example.com/x.jar"]);
    assert_eq!(plan.warnings[0].id, "platforms-pack-warn-untrusted-domain");
}

#[test]
fn missing_hash_and_bad_format_are_rejected() {
    let idx = serde_json::to_vec(&serde_json::json!({
        "formatVersion": 1, "game": "minecraft", "name": "x",
        "files": [{ "path": "mods/a.jar", "hashes": { "sha1": "nothex" }, "downloads": ["https://cdn.modrinth.com/a.jar"] }],
        "dependencies": { "minecraft": "1.20.1" }
    }))
    .unwrap();
    let err = parse_mrpack(
        Cursor::new(zip_bytes(&[("modrinth.index.json", &idx)])),
        PackLimits::default(),
        &MrpackOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err, PackError::InvalidManifest { .. }), "{err:?}");

    let idx = serde_json::to_vec(&serde_json::json!({ "formatVersion": 2, "game": "minecraft", "dependencies": {} }))
        .unwrap();
    let err = parse_mrpack(
        Cursor::new(zip_bytes(&[("modrinth.index.json", &idx)])),
        PackLimits::default(),
        &MrpackOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err, PackError::Unsupported(_)), "{err:?}");

    let err =
        parse_mrpack(Cursor::new(b"not a zip".to_vec()), PackLimits::default(), &MrpackOptions::default()).unwrap_err();
    assert!(matches!(err, PackError::Zip(_)));
}

#[test]
fn limits_are_enforced() {
    let bytes = valid_mrpack();
    let limits = PackLimits { max_entries: 3, ..PackLimits::default() };
    assert!(matches!(
        parse_mrpack(Cursor::new(bytes.clone()), limits, &MrpackOptions::default()).unwrap_err(),
        PackError::TooManyEntries { .. }
    ));
    let limits = PackLimits { max_total_uncompressed: 100, ..PackLimits::default() };
    assert!(matches!(
        parse_mrpack(Cursor::new(bytes.clone()), limits, &MrpackOptions::default()).unwrap_err(),
        PackError::TooLarge { .. }
    ));
    let limits = PackLimits { max_files: 1, ..PackLimits::default() };
    assert!(matches!(
        parse_mrpack(Cursor::new(bytes), limits, &MrpackOptions::default()).unwrap_err(),
        PackError::TooManyEntries { .. }
    ));
}

fn cf_manifest(overrides: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "minecraft": { "version": "1.20.1", "modLoaders": [ { "id": "forge-47.2.0", "primary": true } ] },
        "manifestType": "minecraftModpack", "manifestVersion": 1,
        "name": "CF Pack", "version": "1.0.0", "author": "someone",
        "files": [
            { "projectID": 238222, "fileID": 4712345, "required": true },
            { "projectID": 500, "fileID": 600, "required": false },
            { "projectID": 700, "fileID": 800, "required": true },
            { "projectID": 900, "fileID": 901, "required": true }
        ],
        "overrides": overrides
    }))
    .unwrap()
}

fn cf_version(mod_id: &str, file_id: &str, name: &str, url: Option<&str>) -> ProjectVersion {
    ProjectVersion {
        platform: Platform::CurseForge,
        id: file_id.into(),
        project_id: mod_id.into(),
        name: name.into(),
        version_number: name.into(),
        channel: ReleaseChannel::Release,
        game_versions: vec!["1.20.1".into()],
        loaders: vec!["forge".into()],
        date: String::new(),
        files: vec![VersionFile {
            url: url.map(Into::into),
            filename: name.into(),
            size: Some(10),
            hashes: FileHashes { sha1: Some("aa".repeat(20)), ..FileHashes::default() },
            primary: true,
            manual: None,
        }],
        dependencies: vec![],
        changelog: None,
    }
}

fn cf_project(id: &str, class_id: u32, website: &str, allow: Option<bool>) -> CfProject {
    CfProject {
        class_id: Some(class_id),
        details: ProjectDetails {
            platform: Platform::CurseForge,
            id: id.into(),
            slug: id.into(),
            title: id.into(),
            description: String::new(),
            body: None,
            project_type: ProjectType::from_curseforge_class(class_id),
            authors: vec![],
            icon_url: None,
            gallery: vec![],
            categories: vec![],
            game_versions: vec![],
            loaders: vec![],
            downloads: 0,
            follows: 0,
            license: None,
            client_side: SideSupport::Unknown,
            server_side: SideSupport::Unknown,
            page_url: website.into(),
            source_url: None,
            issues_url: None,
            wiki_url: None,
            allow_distribution: allow,
            date_updated: None,
        },
    }
}

#[test]
fn curseforge_pack_plan() {
    let bytes = zip_bytes(&[
        ("manifest.json", &cf_manifest("overrides")),
        ("modlist.html", b"<html/>"),
        ("overrides/config/forge.toml", b"cfg"),
    ]);
    let (pack, mut archive) = parse_curseforge_pack(Cursor::new(bytes.clone()), PackLimits::default()).unwrap();
    assert_eq!(pack.file_ids(), vec![4712345, 600, 800, 901]);

    let files = vec![
        cf_version("238222", "4712345", "jei.jar", Some("https://edge.forgecdn.net/files/4712/345/jei.jar")),
        // Resource pack whose author forbids distribution (URL present but allowModDistribution = false).
        cf_version("500", "600", "faithful.zip", Some("https://edge.forgecdn.net/files/0/600/faithful.zip")),
        // Blocked mod: downloadUrl == null.
        cf_version("700", "800", "blocked.jar", None),
    ];
    let projects = vec![
        cf_project("238222", 6, "https://www.curseforge.com/minecraft/mc-mods/jei", Some(true)),
        cf_project("500", 12, "https://www.curseforge.com/minecraft/texture-packs/faithful", Some(false)),
        cf_project("700", 6, "https://www.curseforge.com/minecraft/mc-mods/blocked", None),
    ];
    let plan = pack.plan(&files, &projects).unwrap();
    assert_eq!(plan.format, PackFormat::CurseForge);
    assert_eq!(plan.game_version, "1.20.1");
    assert_eq!(plan.loader, LoaderKind::Forge);
    assert_eq!(plan.loader_version.as_deref(), Some("47.2.0"));
    assert_eq!(plan.author.as_deref(), Some("someone"));

    assert_eq!(plan.downloads.len(), 1);
    assert_eq!(plan.downloads[0].dest_rel, "mods/jei.jar");
    assert_eq!(plan.downloads[0].source.as_ref().unwrap().project_id, "238222");

    let manual: Vec<_> = plan.manual.iter().map(|m| (m.page_url.as_str(), m.dest_rel.as_deref().unwrap())).collect();
    assert_eq!(
        manual,
        vec![
            ("https://www.curseforge.com/minecraft/texture-packs/faithful/download/600", "resourcepacks/faithful.zip"),
            ("https://www.curseforge.com/minecraft/mc-mods/blocked/download/800", "mods/blocked.jar"),
        ]
    );
    let warn_ids: Vec<_> = plan.warnings.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(warn_ids, vec!["platforms-pack-warn-file-not-found", "platforms-pack-warn-manual-downloads"]);

    assert_eq!(plan.overrides.len(), 1);
    assert_eq!(plan.overrides[0].dest_rel, "config/forge.toml");
    let dir = tempfile::tempdir().unwrap();
    archive.extract_overrides(&plan.overrides, dir.path()).unwrap();
    assert_eq!(std::fs::read(dir.path().join("config/forge.toml")).unwrap(), b"cfg");

    // Generic entry point detects the format.
    match pack::open_pack(Cursor::new(bytes), PackLimits::default(), &MrpackOptions::default()).unwrap() {
        OpenedPack::CurseForge { pack: p, .. } => assert_eq!(p, pack),
        OpenedPack::Modrinth { .. } => panic!("wrong format"),
    }
}

#[test]
fn curseforge_pack_rejects_unsafe_overrides_dir_and_file_names() {
    let bytes = zip_bytes(&[("manifest.json", &cf_manifest("../outside"))]);
    assert!(matches!(
        parse_curseforge_pack(Cursor::new(bytes), PackLimits::default()).unwrap_err(),
        PackError::UnsafePath { .. }
    ));

    let bytes = zip_bytes(&[("manifest.json", &cf_manifest("overrides"))]);
    let (pack, _) = parse_curseforge_pack(Cursor::new(bytes), PackLimits::default()).unwrap();
    let files = vec![cf_version("238222", "4712345", "../../evil.jar", Some("https://edge.forgecdn.net/x.jar"))];
    let projects = vec![cf_project("238222", 6, "https://www.curseforge.com/minecraft/mc-mods/jei", Some(true))];
    assert!(matches!(pack.plan(&files, &projects).unwrap_err(), PackError::UnsafePath { .. }));
}

#[test]
fn apply_manual_uses_project_page() {
    let mut v = cf_version("1", "2", "a.jar", None);
    apply_manual(&mut v, None);
    assert_eq!(v.files[0].manual.as_ref().unwrap().page_url, "https://www.curseforge.com/projects/1");
}

#[test]
fn unknown_archive_is_rejected() {
    let bytes = zip_bytes(&[("readme.txt", b"hi")]);
    assert!(matches!(
        pack::open_pack(Cursor::new(bytes), PackLimits::default(), &MrpackOptions::default()).err(),
        Some(PackError::UnknownFormat)
    ));
}
