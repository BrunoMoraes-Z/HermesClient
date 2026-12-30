//! Managed runtime installation against a local fake HTTP server, plus safe extraction tests.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hermes_core::NullProgress;
use hermes_java::*;
use hermes_net::{HttpClient, HttpClientConfig};
use sha1::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

fn java_name(base: &str) -> String {
    if cfg!(windows) { format!("{base}.exe") } else { base.to_owned() }
}

fn sha1_hex(b: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(b))
}

fn sha256_hex(b: &[u8]) -> String {
    hex::encode(sha2::Sha256::digest(b))
}

fn installer(base: &str, java_dir: &Path) -> RuntimeInstaller {
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    RuntimeInstaller::new(http, java_dir).with_urls(ProviderUrls {
        mojang_index: format!("{base}/mojang/all.json"),
        adoptium_api: base.to_owned(),
        azul_api: base.to_owned(),
    })
}

fn request() -> RuntimeRequest {
    RuntimeRequest { major: 21, component: Some("java-runtime-delta".into()), os: OsKind::Windows, arch: Arch::X64 }
}

/// Server routes for a Mojang runtime served under `base_placeholder`.
fn mojang_routes(base_placeholder: &str, with_component: bool) -> HashMap<String, Vec<u8>> {
    let java = b"fake java binary".to_vec();
    let modules = vec![7u8; 4096];
    let mut files = serde_json::Map::new();
    files.insert("bin".into(), serde_json::json!({"type": "directory"}));
    files.insert(
        format!("bin/{}", java_name("java")),
        serde_json::json!({"type": "file", "executable": true, "downloads": {
            "raw": {"sha1": sha1_hex(&java), "size": java.len(), "url": format!("{base_placeholder}/files/java")},
            "lzma": {"sha1": "0000000000000000000000000000000000000000", "size": 1, "url": format!("{base_placeholder}/files/java.lzma")}
        }}),
    );
    files.insert(
        "lib/modules".into(),
        serde_json::json!({"type": "file", "executable": false, "downloads": {
            "raw": {"sha1": sha1_hex(&modules), "size": modules.len(), "url": format!("{base_placeholder}/files/modules")}
        }}),
    );
    files.insert("legal/modules-link".into(), serde_json::json!({"type": "link", "target": "../lib/modules"}));
    let manifest = serde_json::to_vec(&serde_json::json!({ "files": files })).unwrap();
    let component = if with_component { "java-runtime-delta" } else { "java-runtime-gamma" };
    let index = serde_json::json!({
        "windows-x64": {
            component: [{
                "availability": {"group": 1, "progress": 100},
                "manifest": {"sha1": sha1_hex(&manifest), "size": manifest.len(), "url": format!("{base_placeholder}/mojang/manifest.json")},
                "version": {"name": "21.0.7", "released": "2025-04-15T00:00:00+00:00"}
            }]
        },
        "gamecore": {}
    });
    HashMap::from([
        ("/mojang/all.json".to_owned(), serde_json::to_vec(&index).unwrap()),
        ("/mojang/manifest.json".to_owned(), manifest),
        ("/files/java".to_owned(), java),
        ("/files/modules".to_owned(), modules),
    ])
}

fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn adoptium_routes(base_placeholder: &str, zip: &[u8], checksum: &str) -> HashMap<String, Vec<u8>> {
    let assets = serde_json::json!([{
        "binary": {
            "architecture": "x64", "image_type": "jre", "os": "windows",
            "package": {"checksum": checksum, "link": format!("{base_placeholder}/files/OpenJDK21U-jre_x64_windows_hotspot_21.0.5_11.zip"),
                        "name": "OpenJDK21U-jre_x64_windows_hotspot_21.0.5_11.zip", "size": zip.len()}
        },
        "release_name": "jdk-21.0.5+11",
        "version": {"semver": "21.0.5+11.0.LTS"}
    }]);
    HashMap::from([
        ("/v3/assets/latest/21/hotspot".to_owned(), serde_json::to_vec(&assets).unwrap()),
        ("/files/OpenJDK21U-jre_x64_windows_hotspot_21.0.5_11.zip".to_owned(), zip.to_vec()),
    ])
}

/// Minimal HTTP/1.1 server: routes by path (query ignored), `Connection: close`.
/// `build` receives the base URL so routes can reference each other.
async fn serve_with(build: impl FnOnce(&str) -> HashMap<String, Vec<u8>>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let routes = Arc::new(build(&base));
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let routes = routes.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match sock.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf);
                let target = head.split_whitespace().nth(1).unwrap_or("/");
                let path = target.split('?').next().unwrap_or("/");
                let (status, body) = match routes.get(path) {
                    Some(b) => ("200 OK", b.clone()),
                    None => ("404 Not Found", b"not found".to_vec()),
                };
                let header =
                    format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = sock.write_all(header.as_bytes()).await;
                let _ = sock.write_all(&body).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    base
}

fn leftovers(java_dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(java_dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name().is_some_and(|n| {
                        let n = n.to_string_lossy();
                        n.starts_with(".staging") || n.starts_with(".old") || n.starts_with(".flatten")
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn installs_mojang_runtime() {
    let tmp = tempfile::tempdir().unwrap();
    let java_dir = tmp.path().join("java");
    let base = serve_with(|b| mojang_routes(b, true)).await;
    let inst = installer(&base, &java_dir);
    let rt = inst.install(&request(), &NullProgress, &CancellationToken::new()).await.unwrap();
    assert_eq!(rt.dir, java_dir.join("mojang-21-windows-x64"));
    assert_eq!(rt.meta.provider, RuntimeProvider::Mojang);
    assert_eq!(rt.meta.version_name, "21.0.7");
    assert_eq!(rt.meta.component.as_deref(), Some("java-runtime-delta"));
    assert!(rt.java_bin.is_file());
    assert_eq!(std::fs::read(rt.dir.join("lib/modules")).unwrap().len(), 4096);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert!(std::fs::metadata(&rt.java_bin).unwrap().permissions().mode() & 0o111 != 0);
        assert!(rt.dir.join("legal/modules-link").symlink_metadata().unwrap().file_type().is_symlink());
    }
    assert!(leftovers(&java_dir).is_empty());

    let managed = list_managed(&java_dir);
    assert_eq!(managed.len(), 1);
    let cands = discover_candidates(&DiscoverOptions { managed_dir: Some(java_dir.clone()), ..Default::default() });
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].source, JavaSource::Managed);

    // Reinstall replaces atomically.
    let again = inst.install(&request(), &NullProgress, &CancellationToken::new()).await.unwrap();
    assert_eq!(again.dir, rt.dir);
    assert!(leftovers(&java_dir).is_empty());
}

#[tokio::test]
async fn falls_back_to_adoptium() {
    let tmp = tempfile::tempdir().unwrap();
    let java_dir = tmp.path().join("java");
    let java = format!("jdk-21.0.5+11-jre/bin/{}", java_name("java"));
    let zip = build_zip(&[(&java, b"fake"), ("jdk-21.0.5+11-jre/release", b"JAVA_VERSION=\"21.0.5\"\n")]);
    let checksum = sha256_hex(&zip);
    let base = serve_with(|b| {
        let mut r = mojang_routes(b, false); // Mojang lacks java-runtime-delta
        r.extend(adoptium_routes(b, &zip, &checksum));
        r
    })
    .await;
    let rt = installer(&base, &java_dir).install(&request(), &NullProgress, &CancellationToken::new()).await.unwrap();
    assert_eq!(rt.meta.provider, RuntimeProvider::Adoptium);
    assert_eq!(rt.meta.version_name, "jdk-21.0.5+11");
    assert_eq!(rt.dir, java_dir.join("adoptium-21-windows-x64"));
    // The wrapper folder was flattened.
    assert_eq!(rt.home, rt.dir);
    assert_eq!(read_release(&rt.home).and_then(|r| r.major()), Some(21));
    assert!(leftovers(&java_dir).is_empty());
    assert!(!java_dir.join(".downloads/OpenJDK21U-jre_x64_windows_hotspot_21.0.5_11.zip").exists());
}

fn azul_routes(base_placeholder: &str, zip: &[u8]) -> HashMap<String, Vec<u8>> {
    let name = "zulu21.0.5-ca-jre21.0.5-win_x64.zip";
    let listed = serde_json::json!([{"package_uuid": "abc-123"}]);
    let details = serde_json::json!({
        "name": name, "download_url": format!("{base_placeholder}/files/{name}"),
        // The real API reports a few bytes less for some packages.
        "sha256_hash": sha256_hex(zip), "size": zip.len() - 13, "java_version": [21, 0, 5]
    });
    HashMap::from([
        ("/metadata/v1/zulu/packages/".to_owned(), serde_json::to_vec(&listed).unwrap()),
        ("/metadata/v1/zulu/packages/abc-123".to_owned(), serde_json::to_vec(&details).unwrap()),
        (format!("/files/{name}"), zip.to_vec()),
    ])
}

#[tokio::test]
async fn installs_chosen_distribution_without_replacing_mojang() {
    let tmp = tempfile::tempdir().unwrap();
    let java_dir = tmp.path().join("java");
    let java = format!("zulu-jre/bin/{}", java_name("java"));
    let zip = build_zip(&[(&java, b"fake")]);
    let base = serve_with(|b| {
        let mut r = mojang_routes(b, true);
        r.extend(azul_routes(b, &zip));
        r
    })
    .await;
    let inst = installer(&base, &java_dir);
    let cancel = CancellationToken::new();
    let rt = inst.install_from(RuntimeProvider::Azul, &request(), &NullProgress, &cancel).await.unwrap();
    assert_eq!(rt.dir, java_dir.join("azul-21-windows-x64"));
    assert_eq!(rt.meta.version_name, "21.0.5");
    inst.install_from(RuntimeProvider::Mojang, &request(), &NullProgress, &cancel).await.unwrap();
    // By name Azul sorts first; for launching, Mojang does.
    assert_eq!(list_managed(&java_dir)[0].1.provider, RuntimeProvider::Azul);
    assert_eq!(list_managed_preferred(&java_dir)[0].1.provider, RuntimeProvider::Mojang);
}

#[tokio::test]
async fn rejects_bad_checksum() {
    let tmp = tempfile::tempdir().unwrap();
    let java_dir = tmp.path().join("java");
    let zip = build_zip(&[("bin/java", b"fake")]);
    let wrong = "0".repeat(64);
    let base = serve_with(|b| adoptium_routes(b, &zip, &wrong)).await;
    let err = installer(&base, &java_dir)
        .install_adoptium(&request(), &NullProgress, &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err, JavaError::Net(hermes_net::NetError::HashMismatch { .. })), "{err:?}");
    assert!(!java_dir.join("adoptium-21-windows-x64").exists());
}

#[tokio::test]
async fn rejects_traversal_in_mojang_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let java_dir = tmp.path().join("java");
    let base = serve_with(|b| {
        let manifest =
            serde_json::to_vec(&serde_json::json!({"files": {"../../evil": {"type": "directory"}}})).unwrap();
        let index = serde_json::json!({"windows-x64": {"java-runtime-delta": [{
            "manifest": {"sha1": sha1_hex(&manifest), "size": manifest.len(), "url": format!("{b}/m.json")},
            "version": {"name": "21.0.7"}}]}});
        HashMap::from([
            ("/mojang/all.json".to_owned(), serde_json::to_vec(&index).unwrap()),
            ("/m.json".to_owned(), manifest),
        ])
    })
    .await;
    let err = installer(&base, &java_dir)
        .install_mojang(&request(), &NullProgress, &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err, JavaError::UnsafePath(_)), "{err:?}");
}

#[tokio::test]
async fn cancelled_install_stops() {
    let tmp = tempfile::tempdir().unwrap();
    let base = serve_with(|b| mojang_routes(b, true)).await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = installer(&base, &tmp.path().join("java")).install(&request(), &NullProgress, &cancel).await.unwrap_err();
    assert!(matches!(err, JavaError::Cancelled), "{err:?}");
}

// ---- Extraction ----

#[test]
fn zip_slip_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("evil.zip");
    std::fs::write(&archive, build_zip(&[("ok.txt", b"ok"), ("../evil.txt", b"evil")])).unwrap();
    let dest = tmp.path().join("out");
    let err = extract_zip(&archive, &dest, ExtractLimits::default()).unwrap_err();
    assert!(matches!(err, JavaError::UnsafePath(_)), "{err:?}");
    assert!(!tmp.path().join("evil.txt").exists());
}

#[test]
fn zip_limits_are_enforced() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("big.zip");
    std::fs::write(&archive, build_zip(&[("a.bin", &[0u8; 10_000]), ("b.bin", &[0u8; 10_000])])).unwrap();
    let small_file = ExtractLimits { max_file_bytes: 5_000, ..Default::default() };
    assert!(matches!(extract_zip(&archive, &tmp.path().join("o1"), small_file), Err(JavaError::LimitExceeded(_))));
    let small_total = ExtractLimits { max_total_bytes: 15_000, ..Default::default() };
    assert!(matches!(extract_zip(&archive, &tmp.path().join("o2"), small_total), Err(JavaError::LimitExceeded(_))));
    let few_entries = ExtractLimits { max_entries: 1, ..Default::default() };
    assert!(matches!(extract_zip(&archive, &tmp.path().join("o3"), few_entries), Err(JavaError::LimitExceeded(_))));
    let stats = extract_zip(&archive, &tmp.path().join("o4"), ExtractLimits::default()).unwrap();
    assert_eq!((stats.files, stats.bytes), (2, 20_000));
}

fn build_tar_gz(build: impl FnOnce(&mut tar::Builder<flate2::write::GzEncoder<Vec<u8>>>)) -> Vec<u8> {
    let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut b = tar::Builder::new(enc);
    build(&mut b);
    b.into_inner().unwrap().finish().unwrap()
}

fn add_file(b: &mut tar::Builder<flate2::write::GzEncoder<Vec<u8>>>, path: &str, data: &[u8], mode: u32) {
    let mut h = tar::Header::new_gnu();
    h.set_size(data.len() as u64);
    h.set_mode(mode);
    h.set_entry_type(tar::EntryType::Regular);
    b.append_data(&mut h, path, data).unwrap();
}

#[test]
fn tar_gz_extracts_with_links() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("jre.tar.gz");
    let data = build_tar_gz(|b| {
        add_file(b, "jdk-21-jre/bin/java", b"fake", 0o755);
        add_file(b, "jdk-21-jre/lib/libjvm.so", b"lib", 0o644);
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        b.append_link(&mut h, "jdk-21-jre/lib/alias.so", "libjvm.so").unwrap();
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Link);
        h.set_size(0);
        b.append_link(&mut h, "jdk-21-jre/lib/hard.so", "jdk-21-jre/lib/libjvm.so").unwrap();
    });
    std::fs::write(&archive, data).unwrap();
    let dest = tmp.path().join("out");
    let stats = extract_tar_gz(&archive, &dest, ExtractLimits::default()).unwrap();
    assert_eq!(stats.files, 3);
    assert_eq!(std::fs::read(dest.join("jdk-21-jre/lib/hard.so")).unwrap(), b"lib");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(stats.symlinks, 1);
        assert!(std::fs::metadata(dest.join("jdk-21-jre/bin/java")).unwrap().permissions().mode() & 0o111 != 0);
    }
}

#[test]
fn tar_gz_rejects_escaping_symlink() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("evil.tar.gz");
    let data = build_tar_gz(|b| {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        b.append_link(&mut h, "lib/evil", "../../../etc/passwd").unwrap();
    });
    std::fs::write(&archive, data).unwrap();
    let err = extract_tar_gz(&archive, &tmp.path().join("out"), ExtractLimits::default()).unwrap_err();
    assert!(matches!(err, JavaError::UnsafePath(_)), "{err:?}");
}

// ---- Local JVM (opt-in: `cargo test -- --ignored`, needs JAVA_HOME) ----

#[tokio::test]
#[ignore = "needs a local Java in JAVA_HOME"]
async fn probes_local_java() {
    let home = PathBuf::from(std::env::var_os("JAVA_HOME").expect("JAVA_HOME"));
    let bin = home.join("bin").join(java_name("java"));
    let r = probe_java(&bin, PROBE_TIMEOUT).await.unwrap();
    assert!(r.major >= 8);
    let ok = validate_jvm_args(&bin, &["-Xmx512m".to_owned()]).await.unwrap();
    assert!(ok.is_empty(), "{ok:?}");
    let bad = validate_jvm_args(&bin, &["-XX:+DefinitelyNotAFlag".to_owned()]).await.unwrap();
    assert_eq!(bad[0].problem, FlagProblem::Unrecognized);

    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("detected.json");
    let opts = DiscoverOptions::from_env(tmp.path().join("java"));
    let first = detect_installs(&opts, &cache).await;
    assert!(!first.is_empty());
    assert!(cache.is_file());
    let second = detect_installs(&opts, &cache).await;
    assert_eq!(first, second);
}
