//! Offline tests over real metadata fixtures (`tests/fixtures/`).

use hermes_meta::assets::AssetLayout;
use hermes_meta::loaders;
use hermes_meta::version::Arguments;
use hermes_meta::*;

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()))
}

fn version(name: &str) -> VersionJson {
    VersionJson::parse(&fixture(&format!("{name}.json"))).unwrap()
}

fn ctx(os: OsName, arch: Arch) -> RuleContext {
    RuleContext::new(os, arch)
}

fn paths(libs: &[ResolvedLibrary]) -> Vec<&str> {
    libs.iter().map(|l| l.path.as_str()).collect()
}

#[test]
fn all_fixtures_parse() {
    for id in ["26.3", "1.21.1", "1.12.2", "1.7.10", "1.6.4", "b1.7.3"] {
        let v = version(id);
        assert_eq!(v.id, id);
        assert!(v.main_class.is_some());
        assert!(!v.libraries.is_empty());
    }
}

#[test]
fn manifest_order_not_id_parsing() {
    let m: VersionManifest = serde_json::from_slice(&fixture("version_manifest_v2.json")).unwrap();
    assert_eq!(m.latest.release, "26.3");
    assert_eq!(m.latest_release().unwrap().kind, VersionType::Release);
    assert_eq!(m.get("b1.7.3").unwrap().kind, VersionType::OldBeta);
    assert_eq!(m.get("a1.0.4").unwrap().kind, VersionType::OldAlpha);
    assert_eq!(m.get("26.4-rc-2").unwrap().kind, VersionType::Snapshot);

    // 26.3 is newer than 1.21.1 even though "1.21.1" > "26.3" would never be inferred by us.
    assert_eq!(m.is_newer("26.3", "1.21.1"), Some(true));
    assert_eq!(m.is_newer("1.12.2", "26.1"), Some(false));
    assert_eq!(m.is_newer("26.4-rc-2", "26.3"), Some(true));
    assert_eq!(m.compare("26.3", "unknown"), None);

    let mut ids = vec![
        "1.7.10",
        "zzz-not-in-manifest",
        "26.1",
        "b1.7.3",
        "26.4-rc-2",
        "1.21.1",
    ];
    m.sort_newest_first(&mut ids);
    assert_eq!(
        ids,
        [
            "26.4-rc-2",
            "26.1",
            "1.21.1",
            "1.7.10",
            "b1.7.3",
            "zzz-not-in-manifest"
        ]
    );

    let releases: Vec<&str> = m
        .filter(&[VersionType::Release])
        .map(|v| v.id.as_str())
        .collect();
    assert_eq!(
        releases,
        ["26.3", "26.1", "1.21.1", "1.12.2", "1.7.10", "1.6.4"]
    );

    // Sorting by releaseTime agrees with the manifest order.
    let mut by_time = m.clone();
    by_time.sort_by_release_time();
    assert_eq!(by_time.versions, m.versions);
}

#[test]
fn java_major() {
    assert_eq!(required_java_major(&version("26.3")), 25);
    assert_eq!(required_java_major(&version("1.21.1")), 21);
    assert_eq!(required_java_major(&version("1.12.2")), 8);
    // 1.6.4 has no javaVersion field.
    assert!(version("1.6.4").java_version.is_none());
    assert_eq!(required_java_major(&version("1.6.4")), 8);
}

#[test]
fn fabric_merge_over_vanilla() {
    let vanilla = version("1.21.1");
    let fabric = version("fabric-loader-0.16.10-1.21.1");
    assert_eq!(fabric.inherits_from.as_deref(), Some("1.21.1"));

    let merged = resolve_inheritance(fabric.clone(), |id| {
        assert_eq!(id, "1.21.1");
        Ok(vanilla.clone())
    })
    .unwrap();

    assert_eq!(merged.id, "fabric-loader-0.16.10-1.21.1");
    assert_eq!(merged.inherits_from, None);
    assert_eq!(
        merged.main_class.as_deref(),
        Some("net.fabricmc.loader.impl.launch.knot.KnotClient")
    );
    assert_eq!(merged.asset_index_id(), "17");
    assert_eq!(required_java_major(&merged), 21);
    assert!(merged.logging.is_some());
    assert!(merged.client_download().is_some());

    // Loader libraries first, then vanilla.
    assert_eq!(
        merged.libraries.len(),
        fabric.libraries.len() + vanilla.libraries.len()
    );
    assert_eq!(merged.libraries[0].name, "org.ow2.asm:asm:9.7.1");
    assert_eq!(
        merged.libraries[fabric.libraries.len()].name,
        vanilla.libraries[0].name
    );

    // JVM arguments: vanilla then Fabric.
    let c = ctx(OsName::Windows, Arch::X86_64);
    let jvm = merged.jvm_arguments(&c);
    let cp = jvm.iter().position(|a| a == "${classpath}").unwrap();
    let fabric_flag = jvm
        .iter()
        .position(|a| a == "-XX:+UnlockDiagnosticVMOptions")
        .unwrap();
    assert!(fabric_flag > cp);
    assert!(merged.provides_jvm_arguments());
    assert_eq!(merged.game_arguments(&c), vanilla.game_arguments(&c));

    // Resolved Fabric library goes through the Fabric Maven with its published hash.
    let libs = resolve_libraries(&merged, &c).unwrap();
    let asm = libs
        .iter()
        .find(|l| l.name == "org.ow2.asm:asm:9.7.1")
        .unwrap();
    assert_eq!(
        asm.url.as_deref(),
        Some("https://maven.fabricmc.net/org/ow2/asm/asm/9.7.1/asm-9.7.1.jar")
    );
    assert_eq!(
        asm.sha1.as_deref(),
        Some("f0ed132a49244b042cd0e15702ab9f2ce3cc8436")
    );
    assert!(asm.on_classpath && !asm.is_native);
}

#[test]
fn quilt_merge_over_vanilla() {
    let vanilla = version("1.21.1");
    let quilt = version("quilt-loader-0.27.1-1.21.1");
    let merged = merge_inherited(vanilla, quilt);
    assert_eq!(
        merged.main_class.as_deref(),
        Some("org.quiltmc.loader.impl.launch.knot.KnotClient")
    );
    let libs = resolve_libraries(&merged, &ctx(OsName::Linux, Arch::X86_64)).unwrap();
    let json5 = libs
        .iter()
        .find(|l| l.name.starts_with("org.quiltmc:quilt-json5:"))
        .unwrap();
    assert!(
        json5
            .url
            .as_deref()
            .unwrap()
            .starts_with("https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-json5/")
    );
    assert_eq!(json5.sha1, None); // Quilt profiles publish no hashes: TOFU in hermes-launch.
}

#[test]
fn child_library_replaces_parent_by_group_artifact() {
    let vanilla = version("1.21.1");
    let child: VersionJson = serde_json::from_str(
        r#"{"id":"custom","inheritsFrom":"1.21.1","libraries":[{"name":"org.lwjgl:lwjgl:3.3.4","url":"https://example.invalid/"}]}"#,
    )
    .unwrap();
    let merged = merge_inherited(vanilla, child);
    let lwjgl: Vec<&str> = merged
        .libraries
        .iter()
        .map(|l| l.name.as_str())
        .filter(|n| n.starts_with("org.lwjgl:lwjgl:"))
        .collect();
    // The plain artifact was replaced; natives (different classifier key) are kept.
    assert_eq!(lwjgl[0], "org.lwjgl:lwjgl:3.3.4");
    assert!(!lwjgl.contains(&"org.lwjgl:lwjgl:3.3.3"));
    assert!(lwjgl.contains(&"org.lwjgl:lwjgl:3.3.3:natives-windows"));
}

#[test]
fn inheritance_cycle_is_detected() {
    let a: VersionJson = serde_json::from_str(r#"{"id":"a","inheritsFrom":"b"}"#).unwrap();
    let b: VersionJson = serde_json::from_str(r#"{"id":"b","inheritsFrom":"a"}"#).unwrap();
    let err = resolve_inheritance(a.clone(), |id| {
        Ok(if id == "a" { a.clone() } else { b.clone() })
    })
    .unwrap_err();
    assert!(matches!(err, MetaError::InheritanceCycle(_)));
}

#[test]
fn lwjgl3_rules_per_os() {
    let v = version("1.21.1");

    let win = resolve_libraries(&v, &ctx(OsName::Windows, Arch::X86_64)).unwrap();
    let p = paths(&win);
    assert!(p.contains(&"org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar"));
    assert!(!p.contains(&"org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows-x86.jar"));
    assert!(!p.contains(&"org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows-arm64.jar"));
    assert!(
        !p.iter()
            .any(|p| p.contains("natives-linux") || p.contains("natives-macos"))
    );
    assert!(!p.iter().any(|p| p.contains("java-objc-bridge")));
    let native = win
        .iter()
        .find(|l| l.path.ends_with("lwjgl-3.3.3-natives-windows.jar"))
        .unwrap();
    assert!(native.is_native && native.on_classpath);
    assert!(native.sha1.is_some() && native.url.is_some());

    let win_arm = resolve_libraries(&v, &ctx(OsName::Windows, Arch::Aarch64)).unwrap();
    assert!(
        paths(&win_arm).contains(&"org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows-arm64.jar")
    );

    let linux = resolve_libraries(&v, &ctx(OsName::Linux, Arch::X86_64)).unwrap();
    let p = paths(&linux);
    assert!(p.contains(&"org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-linux.jar"));
    assert!(p.iter().any(|p| p.contains("netty-transport-native-epoll")));
    assert!(!p.iter().any(|p| p.contains("natives-windows")));

    let mac = resolve_libraries(&v, &ctx(OsName::Osx, Arch::Aarch64)).unwrap();
    let p = paths(&mac);
    assert!(p.iter().any(|p| p.contains("java-objc-bridge")));
    assert!(p.contains(&"org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-macos-arm64.jar"));

    // Every resolved path is unique.
    let mut sorted = paths(&linux);
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), linux.len());
}

#[test]
fn lwjgl2_classic_natives_1_12_2() {
    let v = version("1.12.2");
    let win = resolve_libraries(&v, &ctx(OsName::Windows, Arch::X86_64)).unwrap();
    let platform = win
        .iter()
        .find(|l| l.path == "org/lwjgl/lwjgl/lwjgl-platform/2.9.4-nightly-20150209/lwjgl-platform-2.9.4-nightly-20150209-natives-windows.jar")
        .expect("lwjgl-platform natives-windows");
    assert!(platform.is_native);
    assert!(!platform.on_classpath);
    assert_eq!(platform.extract_excludes, ["META-INF/"]);
    assert!(platform.sha1.is_some());
    assert!(
        platform
            .url
            .as_deref()
            .unwrap()
            .starts_with("https://libraries.minecraft.net/")
    );

    let jinput = win
        .iter()
        .find(|l| l.path.contains("jinput-platform") && l.path.ends_with("natives-windows.jar"))
        .unwrap();
    assert!(jinput.is_native && !jinput.on_classpath);

    // Plain LWJGL 2.9.4 on the classpath, 2.9.2 (osx-only) absent.
    assert!(
        win.iter()
            .any(|l| l.name == "org.lwjgl.lwjgl:lwjgl:2.9.4-nightly-20150209" && l.on_classpath)
    );
    assert!(!win.iter().any(|l| l.name.contains("2.9.2-nightly")));
    // No other-OS natives.
    assert!(
        !win.iter()
            .any(|l| l.path.contains("natives-osx") || l.path.contains("natives-linux"))
    );

    // macOS uses the 2.9.2 nightly.
    let mac = resolve_libraries(&v, &ctx(OsName::Osx, Arch::X86_64)).unwrap();
    assert!(mac.iter().any(|l| {
        l.path
            .ends_with("lwjgl-platform-2.9.2-nightly-20140822-natives-osx.jar")
            && l.is_native
    }));
    assert!(!mac.iter().any(|l| l.name.contains("2.9.4-nightly")));

    // text2speech has no osx native: only its main artifact remains on macOS.
    assert!(
        !mac.iter()
            .any(|l| l.path.contains("text2speech") && l.is_native)
    );
}

#[test]
fn arch_placeholder_in_natives_1_7_10() {
    let v = version("1.7.10");
    let win64 = resolve_libraries(&v, &ctx(OsName::Windows, Arch::X86_64)).unwrap();
    assert!(win64.iter().any(|l| {
        l.path
            .ends_with("twitch-platform-5.16-natives-windows-64.jar")
            && l.is_native
    }));
    let win32 = resolve_libraries(&v, &ctx(OsName::Windows, Arch::X86)).unwrap();
    assert!(win32.iter().any(|l| {
        l.path
            .ends_with("twitch-platform-5.16-natives-windows-32.jar")
    }));
    // twitch-platform is disallowed on Linux.
    let linux = resolve_libraries(&v, &ctx(OsName::Linux, Arch::X86_64)).unwrap();
    assert!(!linux.iter().any(|l| l.path.contains("twitch-platform")));
}

#[test]
fn old_mac_os_version_rule_b1_7_3() {
    let v = version("b1.7.3");
    let modern_mac =
        resolve_libraries(&v, &ctx(OsName::Osx, Arch::X86_64).with_os_version("14.2")).unwrap();
    assert!(
        modern_mac
            .iter()
            .any(|l| l.name == "org.lwjgl.lwjgl:lwjgl:2.9.0")
    );
    let leopard = resolve_libraries(
        &v,
        &ctx(OsName::Osx, Arch::X86_64).with_os_version("10.5.8"),
    )
    .unwrap();
    assert!(
        leopard
            .iter()
            .any(|l| l.name == "org.lwjgl.lwjgl:lwjgl:2.9.1-nightly-20130708-debug3")
    );
    assert!(
        !leopard
            .iter()
            .any(|l| l.name == "org.lwjgl.lwjgl:lwjgl:2.9.0")
    );
}

#[test]
fn legacy_vs_new_arguments() {
    let c = ctx(OsName::Windows, Arch::X86_64);

    let old = version("1.12.2");
    assert!(old.is_legacy_arguments());
    assert!(!old.provides_jvm_arguments());
    assert!(old.jvm_arguments(&c).is_empty());
    let game = old.game_arguments(&c);
    assert_eq!(game[0], "--username");
    assert_eq!(game[1], "${auth_player_name}");
    assert!(game.contains(&"${assets_index_name}".to_owned()));

    let beta = version("b1.7.3");
    assert_eq!(
        beta.game_arguments(&c),
        [
            "${auth_player_name}",
            "${auth_session}",
            "--gameDir",
            "${game_directory}",
            "--assetsDir",
            "${game_assets}"
        ]
    );
    assert_eq!(
        beta.main_class.as_deref(),
        Some("net.minecraft.launchwrapper.Launch")
    );

    let new = version("26.3");
    assert!(!new.is_legacy_arguments());
    assert!(new.provides_jvm_arguments());
    let game = new.game_arguments(&c);
    assert!(!game.contains(&"--demo".to_owned()));
    assert!(!game.contains(&"--width".to_owned()));
    let with_res = c.clone().with_features(Features {
        has_custom_resolution: true,
        is_demo_user: true,
        ..Default::default()
    });
    let game = new.game_arguments(&with_res);
    assert!(game.contains(&"--demo".to_owned()));
    let w = game.iter().position(|a| a == "--width").unwrap();
    assert_eq!(game[w + 1], "${resolution_width}");

    let jvm = new.jvm_arguments(&c);
    assert!(jvm.iter().any(|a| a.starts_with("-XX:HeapDumpPath=")));
    assert!(!jvm.contains(&"-XstartOnFirstThread".to_owned()));
    assert!(!jvm.contains(&"-Xss1M".to_owned()));
    assert!(jvm.contains(&"-Djava.library.path=${natives_directory}/java".to_owned()));
    let mac_jvm = new.jvm_arguments(&ctx(OsName::Osx, Arch::Aarch64));
    assert!(mac_jvm.contains(&"-XstartOnFirstThread".to_owned()));
    let x86_jvm = new.jvm_arguments(&ctx(OsName::Windows, Arch::X86));
    assert!(x86_jvm.contains(&"-Xss1M".to_owned()));
}

#[test]
fn serde_roundtrip_of_merged_version() {
    let merged = merge_inherited(version("1.21.1"), version("fabric-loader-0.16.10-1.21.1"));
    let text = serde_json::to_string(&merged).unwrap();
    let back: VersionJson = serde_json::from_str(&text).unwrap();
    assert_eq!(back, merged);
    let _: Option<&Arguments> = back.arguments.as_ref();
}

#[test]
fn asset_index_layouts() {
    let pre16 = AssetIndex::parse(&fixture("assets_pre-1.6.json")).unwrap();
    assert_eq!(pre16.layout(), AssetLayout::MapToResources);
    let legacy = AssetIndex::parse(&fixture("assets_legacy.json")).unwrap();
    assert_eq!(legacy.layout(), AssetLayout::Virtual);
    let modern = AssetIndex::parse(&fixture("assets_1.7.10.json")).unwrap();
    assert_eq!(modern.layout(), AssetLayout::Modern);

    let obj = modern.objects.get("icons/icon_16x16.png").unwrap();
    assert_eq!(
        obj.object_path(),
        "bd/bdf48ef6b5d0d23bbb02e17d04865216179f510a"
    );
    assert_eq!(
        obj.url(),
        "https://resources.download.minecraft.net/bd/bdf48ef6b5d0d23bbb02e17d04865216179f510a"
    );
    assert!(modern.total_size() > 0);

    assert_eq!(version("b1.7.3").asset_index_id(), "pre-1.6");
    assert_eq!(version("1.6.4").asset_index_id(), "legacy");
    assert_eq!(version("1.7.10").asset_index_id(), "1.7.10");

    // Path traversal in a materializing layout is rejected.
    let evil = br#"{"virtual":true,"objects":{"../../evil.txt":{"hash":"0d000710b71ca9aafabd8f587768431d0b560b32","size":1}}}"#;
    assert!(matches!(
        AssetIndex::parse(evil),
        Err(MetaError::UnsafePath(_))
    ));
    let bad_hash = br#"{"objects":{"a":{"hash":"zz","size":1}}}"#;
    assert!(AssetIndex::parse(bad_hash).is_err());
}

#[test]
fn unsafe_library_path_is_rejected() {
    let v: VersionJson = serde_json::from_str(
        r#"{"id":"x","libraries":[{"name":"a:b:1","downloads":{"artifact":{"path":"../../etc/x.jar","url":"https://e.invalid/x.jar"}}}]}"#,
    )
    .unwrap();
    assert!(matches!(
        resolve_libraries(&v, &RuleContext::current()),
        Err(MetaError::UnsafePath(_))
    ));
}

#[test]
fn loader_lists_from_fixtures() {
    let fabric = loaders::parse_fabric_loaders(&fixture("fabric_loaders_1.21.1.json")).unwrap();
    assert_eq!(fabric[0].version, "0.20.1");
    assert!(fabric[0].stable);
    assert!(!fabric[1].stable);

    let quilt = loaders::parse_quilt_loaders(&fixture("quilt_loaders_1.21.1.json")).unwrap();
    assert_eq!(quilt[0].version, "0.24.0");
    assert!(quilt[0].stable);
    assert!(
        quilt
            .iter()
            .any(|v| v.version.contains("beta") && !v.stable)
    );

    let xml = String::from_utf8(fixture("forge_maven-metadata.xml")).unwrap();
    let promos = fixture("forge_promotions_slim.json");
    let forge = loaders::parse_forge_versions(&xml, Some(&promos), "1.20.1").unwrap();
    assert_eq!(forge[0].maven_version, "1.20.1-47.3.39");
    assert_eq!(forge[0].version, "47.3.39");
    assert!(forge.iter().all(|v| v.maven_version.starts_with("1.20.1-")));
    let forge_1122 = loaders::parse_forge_versions(&xml, Some(&promos), "1.12.2").unwrap();
    assert!(!forge_1122.is_empty());
    let forge_263 = loaders::parse_forge_versions(&xml, Some(&promos), "26.3").unwrap();
    assert!(
        forge_263
            .iter()
            .any(|v| v.version == "66.1.9" && v.latest && v.recommended)
    );
    let old = loaders::parse_forge_versions(&xml, None, "1.7.10").unwrap();
    assert!(old.iter().all(|v| !v.version.contains('-')));

    let neo = fixture("neoforge_versions.json");
    let n211 = loaders::parse_neoforge_versions(&neo, "1.21.1").unwrap();
    assert_eq!(n211[0].version, "21.1.268");
    assert!(n211.iter().all(|v| v.version.starts_with("21.1.")));
    let n263 = loaders::parse_neoforge_versions(&neo, "26.3").unwrap();
    assert_eq!(n263[0].version, "26.3.0.119");
    assert!(
        n263.iter()
            .any(|v| v.version == "26.3.0.0-beta" && !v.stable)
    );
    let n261 = loaders::parse_neoforge_versions(&neo, "26.1").unwrap();
    assert!(n261.iter().all(|v| v.version.starts_with("26.1.0.")));
    assert!(
        loaders::parse_neoforge_versions(&neo, "26.4-rc-2")
            .unwrap()
            .is_empty()
    );
    let legacy = loaders::parse_neoforge_legacy_versions(
        &fixture("neoforge_legacy_forge_versions.json"),
        "1.20.1",
    )
    .unwrap();
    assert_eq!(legacy[0].maven_version, "1.20.1-47.1.106");
    assert_eq!(legacy[0].version, "47.1.106");
}

#[test]
fn errors_are_localizable() {
    use hermes_core::Localize;
    let m = MetaError::UnknownVersion("26.9".into()).message();
    assert_eq!(m.id, "meta-version-not-found");
    assert_eq!(
        VersionType::OldBeta.label().id,
        "meta-version-type-old-beta"
    );

    // Every id emitted by the crate exists in both locales.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
    let en = std::fs::read_to_string(root.join("en-US/hermes-meta.ftl")).unwrap();
    let pt = std::fs::read_to_string(root.join("pt-BR/hermes-meta.ftl")).unwrap();
    let ids = |s: &str| -> Vec<String> {
        s.lines()
            .filter_map(|l| l.split_once(" = ").map(|(k, _)| k.trim().to_owned()))
            .filter(|k| !k.starts_with('#'))
            .collect()
    };
    assert_eq!(ids(&en), ids(&pt));
    for id in [
        "meta-network-error",
        "meta-version-not-found",
        "meta-hash-mismatch",
        "meta-offline-not-cached",
        m.id.as_str(),
    ] {
        assert!(ids(&en).iter().any(|k| k == id), "missing {id}");
    }
}
