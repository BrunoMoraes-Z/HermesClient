//! Real end-to-end tests (internet, Java). Skipped unless `HERMES_E2E=1`.
//!
//! - `live_catalog_matrix`: resolves one build per server kind against the real APIs.
//! - `vanilla_server_lifecycle`: creates a Vanilla server on a temporary data root, accepts the
//!   EULA, starts it, waits for `Done (`, sends `list`, stops it gracefully.
//!   `HERMES_E2E_KIND=<slug>` (`paper`, `fabric`, `purpur`, `thermos`...) and `HERMES_E2E_GAME`
//!   pick another server; `HERMES_E2E_ISOLATION=app-container` runs it
//!   in the AppContainer.
//! - `live_curseforge_plugins`: needs `HERMES_CURSEFORGE_API_KEY` (never printed).

use std::time::Duration;

use hermes_core::NullProgress;
use hermes_core::instance::JavaMode;
use hermes_local_servers::install::Installer;
use hermes_local_servers::java::select_runtime;
use hermes_local_servers::process::{ServerEvent, ServerManager, start_command};
use hermes_local_servers::sources::{ContentSources, ContentType};
use hermes_local_servers::{Catalog, NewServer, ServerIsolation, ServerJava, ServerKind, ServerRepo};
use hermes_meta::MetaClient;
use hermes_net::{Downloader, HttpCache, HttpClient, HttpClientConfig};
use hermes_store::DataDirs;
use tokio_util::sync::CancellationToken;

fn enabled() -> bool {
    std::env::var("HERMES_E2E").is_ok_and(|v| v == "1")
}

fn catalog(dirs: &DataDirs) -> (HttpClient, Catalog) {
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let meta = MetaClient::new(http.clone(), dirs.clone());
    (http.clone(), Catalog::new(HttpCache::new(http, dirs.http_cache()), meta))
}

#[tokio::test(flavor = "multi_thread")]
async fn live_catalog_matrix() {
    if !enabled() {
        eprintln!("skipped (HERMES_E2E=1 to run)");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let dirs = DataDirs::at(dir.path());
    let (_, cat) = catalog(&dirs);
    for kind in ServerKind::ALL {
        let versions = match cat.game_versions(kind, false).await {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{kind:?}: versions FAILED: {e}");
                continue;
            }
        };
        let ids: Vec<&str> = versions.iter().map(|v| v.id.as_str()).collect();
        let newest = ids.first().copied().unwrap_or("-");
        let oldest = ids.last().copied().unwrap_or("-");
        let mut resolved = Vec::new();
        for game in [ids.first(), ids.last()].into_iter().flatten() {
            match cat.resolve(kind, game, None).await {
                Ok(r) => {
                    resolved.push(format!("{game}: build {} java {} {:?}", r.build, r.java_major, plan_kind(&r.plan)))
                }
                Err(e) => resolved.push(format!("{game}: FAILED {e}")),
            }
        }
        eprintln!("{kind:?}: {} versions ({oldest} .. {newest}); {}", ids.len(), resolved.join("; "));
    }
}

fn plan_kind(p: &hermes_local_servers::InstallPlan) -> String {
    use hermes_local_servers::InstallPlan as P;
    match p {
        P::Jar { jar } => format!("jar {:?}", jar.integrity),
        P::JarWithLibraries { jar, .. } => format!("jar+libs {:?}", jar.integrity),
        P::FabricLauncher { launcher, .. } => format!("fabric {:?}", launcher.integrity),
        P::ForgeInstaller { installer, .. } => format!("installer {:?}", installer.integrity),
        P::ForgeJarMod { universal, .. } => format!("jarmod {:?}", universal.integrity),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn vanilla_server_lifecycle() {
    if !enabled() {
        eprintln!("skipped (HERMES_E2E=1 to run)");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let dirs = DataDirs::at(dir.path());
    let (http, cat) = catalog(&dirs);
    let kind = std::env::var("HERMES_E2E_KIND")
        .ok()
        .and_then(|k| ServerKind::ALL.into_iter().find(|s| s.slug() == k))
        .unwrap_or(ServerKind::Vanilla);
    let game = std::env::var("HERMES_E2E_GAME").unwrap_or_else(|_| "1.21.4".into());
    let repo = ServerRepo::new(&dirs);
    let mut cfg = repo
        .create(NewServer {
            name: "E2E".into(),
            kind,
            game_version: game.clone(),
            build: None,
            port: 0,
            java: ServerJava { mode: JavaMode::Auto, min_memory_mb: 512, max_memory_mb: 1536, ..ServerJava::default() },
        })
        .unwrap();
    // A free port.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut props = repo.properties(&cfg.id).unwrap();
    props.set("server-port", &port.to_string());
    props.set("online-mode", "false");
    props.set("generate-structures", "false");
    repo.save_properties(&cfg.id, &props).unwrap();
    if std::env::var("HERMES_E2E_ISOLATION").is_ok_and(|v| v == "app-container") {
        cfg.isolation = ServerIsolation::AppContainer;
    }
    let cancel = CancellationToken::new();
    let resolved = cat.resolve(kind, &game, None).await.unwrap();
    eprintln!("resolved {:?} build {} java {}", kind, resolved.build, resolved.java_major);
    let runtime =
        select_runtime(&dirs, &http, &cfg.java, resolved.java_major, resolved.java8_only, &NullProgress, &cancel)
            .await
            .unwrap();
    eprintln!("java {} at {}", runtime.major, runtime.java.display());
    let installer = Installer::new(dirs.clone(), Downloader::new(http.clone(), 4));
    let server_dir = repo.dir(&cfg.id);
    cfg.port = port;
    installer.install(&mut cfg, &server_dir, &resolved, Some(&runtime), &NullProgress, &cancel).await.unwrap();
    repo.save(&cfg).unwrap();

    let eula = hermes_local_servers::eula::eula_required(&game, cat.release_time(&game).await.as_deref());
    if eula {
        assert!(matches!(
            start_command(&cfg, &server_dir, &runtime, &dirs.root, eula),
            Err(hermes_local_servers::LocalServerError::EulaNotAccepted)
        ));
    }
    let cfg = repo.accept_eula(&cfg.id).unwrap();
    let req = start_command(&cfg, &server_dir, &runtime, &dirs.root, eula).unwrap();
    let mgr = ServerManager::new();
    let server = mgr.start(&cfg.id, req, &server_dir).unwrap();
    eprintln!("isolation {:?} caps {:?}", server.report().isolation, server.report().capabilities);
    let mut rx = server.take_events().unwrap();
    let ready = wait_for(&mut rx, |e| matches!(e, ServerEvent::Ready { .. })).await;
    eprintln!("ready: {ready:?}");
    let sample = server.sample().unwrap();
    eprintln!("sample: {sample:?}");
    server.send_command("list").await.unwrap();
    wait_for(&mut rx, |e| matches!(e, ServerEvent::Log(l) if l.plain().contains("players online"))).await;
    let report = server.stop(Duration::from_secs(60)).await;
    eprintln!(
        "exit: code {} killed {} crashed {} uptime {:?}",
        report.code, report.killed, report.crashed, report.uptime
    );
    assert!(!report.killed && !report.crashed && report.was_ready);
    assert!(server_dir.join("world").join("level.dat").is_file());
}

async fn wait_for(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<ServerEvent>,
    pred: fn(&ServerEvent) -> bool,
) -> ServerEvent {
    loop {
        let e = tokio::time::timeout(Duration::from_secs(300), rx.recv()).await.expect("timeout").expect("closed");
        if let ServerEvent::Log(l) = &e {
            eprintln!("[{:?}] {}", l.level, l.plain());
        }
        if let ServerEvent::Exited(r) = &e {
            panic!("server exited early: {r:?}");
        }
        if pred(&e) {
            return e;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn live_curseforge_plugins() {
    let Ok(key) = std::env::var("HERMES_CURSEFORGE_API_KEY") else {
        eprintln!("skipped (no HERMES_CURSEFORGE_API_KEY)");
        return;
    };
    if !enabled() {
        eprintln!("skipped (HERMES_E2E=1 to run)");
        return;
    }
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let src = ContentSources::new(http)
        .with_curseforge(hermes_local_servers::sources::CURSEFORGE_API, hermes_core::SecretString::new(key));
    let hits =
        src.search_curseforge("worldedit", ContentType::Plugin, ServerKind::Paper, "1.21.4", 0, 5).await.unwrap();
    assert!(!hits.is_empty());
    let v = src.curseforge_versions(&hits[0].id, ContentType::Plugin, ServerKind::Paper, "1.21.4").await.unwrap();
    eprintln!(
        "{}: {} files; first {:?} manual={}",
        hits[0].title,
        v.len(),
        v.first().map(|f| &f.file_name),
        v.first().is_some_and(|f| f.manual_download)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn live_legacy_forge_resolution() {
    if !enabled() {
        eprintln!("skipped (HERMES_E2E=1 to run)");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let dirs = DataDirs::at(dir.path());
    let (_, cat) = catalog(&dirs);
    for game in ["1.5.2", "1.6.4", "1.7.2", "1.7.10", "1.12.2"] {
        let r = cat.resolve(ServerKind::Forge, game, None).await;
        eprintln!("Forge {game}: {:?}", r.map(|r| (r.build, r.java_major, r.java8_only, plan_kind(&r.plan))));
    }
}

/// Forge through the sandboxed installer (`--installServer` in the AppContainer), then start
/// and stop. `HERMES_E2E_FORGE_GAME` (default `1.20.1`).
#[tokio::test(flavor = "multi_thread")]
async fn forge_server_install_and_start() {
    if !enabled() || std::env::var("HERMES_E2E_FORGE").is_err() {
        eprintln!("skipped (HERMES_E2E=1 HERMES_E2E_FORGE=1 to run)");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let dirs = DataDirs::at(dir.path());
    let (http, cat) = catalog(&dirs);
    let game = std::env::var("HERMES_E2E_FORGE_GAME").unwrap_or_else(|_| "1.20.1".into());
    let repo = ServerRepo::new(&dirs);
    let mut cfg = repo
        .create(NewServer {
            name: "Forge E2E".into(),
            kind: ServerKind::Forge,
            game_version: game.clone(),
            build: None,
            port: 0,
            java: ServerJava {
                mode: JavaMode::Auto,
                min_memory_mb: 1024,
                max_memory_mb: 3072,
                ..ServerJava::default()
            },
        })
        .unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut props = repo.properties(&cfg.id).unwrap();
    props.set("server-port", &port.to_string());
    props.set("online-mode", "false");
    repo.save_properties(&cfg.id, &props).unwrap();
    let cancel = CancellationToken::new();
    let resolved = cat.resolve(ServerKind::Forge, &game, None).await.unwrap();
    let runtime =
        select_runtime(&dirs, &http, &cfg.java, resolved.java_major, resolved.java8_only, &NullProgress, &cancel)
            .await
            .unwrap();
    eprintln!("Forge {} with Java {} ({})", resolved.build, runtime.major, runtime.java.display());
    let installer = Installer::new(dirs.clone(), Downloader::new(http.clone(), 4));
    let server_dir = repo.dir(&cfg.id);
    let t = std::time::Instant::now();
    if let Err(e) = installer.install(&mut cfg, &server_dir, &resolved, Some(&runtime), &NullProgress, &cancel).await {
        if let hermes_local_servers::LocalServerError::InstallerFailed { log_tail, .. } = &e {
            eprintln!("{log_tail}");
        }
        panic!("install failed: {e}");
    }
    eprintln!("installed in {:?}: {:?}", t.elapsed(), cfg.launch);
    repo.save(&cfg).unwrap();
    let cfg = repo.accept_eula(&cfg.id).unwrap();
    let req = start_command(&cfg, &server_dir, &runtime, &dirs.root, true).unwrap();
    let mgr = ServerManager::new();
    let server = mgr.start(&cfg.id, req, &server_dir).unwrap();
    let mut rx = server.take_events().unwrap();
    wait_for(&mut rx, |e| matches!(e, ServerEvent::Ready { .. })).await;
    let report = server.stop(Duration::from_secs(90)).await;
    eprintln!("exit {report:?}");
    assert!(!report.killed && !report.crashed);
}

/// Installs a Modrinth plugin with a required dependency (ViaBackwards → ViaVersion) into a
/// temporary server folder, as the Plugins tab does: resolve, download hash verified, move in.
#[tokio::test(flavor = "multi_thread")]
async fn live_modrinth_plugin_with_dependency() {
    use hermes_local_servers::content::{self, ContentFolder};
    use hermes_local_servers::deps::{self, InstalledServerContent, ServerTarget};
    use hermes_local_servers::sources::Source;
    if !enabled() {
        eprintln!("skipped (HERMES_E2E=1 to run)");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let srv = tmp.path().join("srv");
    std::fs::create_dir_all(srv.join("plugins")).unwrap();
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let src = ContentSources::new(http.clone());
    let target = ServerTarget { kind: ServerKind::Paper, game: "1.21.4".into(), ty: ContentType::Plugin };
    let installed = InstalledServerContent::scan(&srv, ContentFolder::Plugins, []).unwrap();
    let plan = deps::resolve(
        &src,
        Source::Modrinth,
        &target,
        &[hermes_core::deps::DepRef::project("viabackwards")],
        true,
        &installed,
    )
    .await
    .unwrap();
    eprintln!("plan: {:?} + {:?}", plan.title(&plan.versions[0].project_id), plan.dependency_titles());
    assert!(!plan.dependencies().is_empty(), "ViaBackwards requires ViaVersion");
    let staging = srv.join(".hermes").join("downloads");
    let dl = Downloader::new(http, 4);
    let done = deps::download_plan(&src, &dl, &plan.versions, &staging, &CancellationToken::new()).await.unwrap();
    for (_, path) in &done.files {
        content::add_jar(&srv, ContentFolder::Plugins, path, false).unwrap();
    }
    let jars = content::list(&srv, ContentFolder::Plugins).unwrap();
    let names: Vec<String> = jars.iter().map(|j| j.display_name()).collect();
    eprintln!("plugins/: {names:?}");
    assert!(names.iter().any(|n| n == "ViaVersion"));
    assert!(content::missing_dependencies(&jars).is_empty());
    // Resolving again skips both: the target is reinstalled, its dependency is not.
    let again = InstalledServerContent::scan(&srv, ContentFolder::Plugins, []).unwrap();
    let plan2 = deps::resolve(
        &src,
        Source::Modrinth,
        &target,
        &[hermes_core::deps::DepRef::project("viabackwards")],
        true,
        &again,
    )
    .await
    .unwrap();
    assert!(plan2.dependencies().is_empty(), "{:?}", plan2.dependency_titles());
}
