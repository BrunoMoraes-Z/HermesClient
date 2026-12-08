//! Pterodactyl Client API against wiremock (no internet).

use std::time::Duration;

use hermes_core::{Localize, SecretString};
use hermes_net::{HttpClient, HttpClientConfig};
use hermes_servers::panel::{BackupRequest, PowerSignal, PowerState, RemotePath, ServerId};
use hermes_servers::{PanelClient, PanelConfig, PanelError};
use serde_json::{Value, json};
use wiremock::matchers::{body_json, body_string, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "ptlc_testKey123";

fn config() -> PanelConfig {
    PanelConfig {
        allow_insecure_localhost: true,
        base_retry_delay: Duration::from_millis(10),
        max_retries: 2,
        ..PanelConfig::default()
    }
}

fn client_with(server: &MockServer, cfg: PanelConfig) -> PanelClient {
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    PanelClient::new(http, &server.uri(), SecretString::new(KEY), cfg).unwrap()
}

fn client(server: &MockServer) -> PanelClient {
    client_with(server, config())
}

fn sid() -> ServerId {
    ServerId::new("1a7ce997").unwrap()
}

fn server_json(identifier: &str, name: &str) -> Value {
    json!({
        "object": "server",
        "attributes": {
            "server_owner": true,
            "identifier": identifier,
            "internal_id": 3,
            "uuid": format!("{identifier}-0000-4000-8000-000000000000"),
            "name": name,
            "node": "Node 1",
            "sftp_details": { "ip": "node.example.com", "port": 2022 },
            "description": null,
            "limits": { "memory": 4096, "swap": -1, "disk": 10240, "io": 500, "cpu": 200, "threads": null, "oom_disabled": true },
            "invocation": "java -jar server.jar",
            "docker_image": "ghcr.io/pterodactyl/yolks:java_21",
            "egg_features": ["eula", "java_version"],
            "feature_limits": { "databases": 1, "allocations": 2, "backups": 3 },
            "status": null,
            "is_suspended": false,
            "is_installing": false,
            "is_transferring": false,
            "relationships": {
                "allocations": { "object": "list", "data": [
                    { "object": "allocation", "attributes": { "id": 1, "ip": "10.0.0.5", "ip_alias": "play.example.com", "port": 25565, "notes": null, "is_default": true } }
                ] },
                "variables": { "object": "list", "data": [] }
            }
        }
    })
}

fn page(data: Vec<Value>, current: u64, total_pages: u64) -> Value {
    json!({
        "object": "list",
        "data": data,
        "meta": { "pagination": { "total": 3, "count": 2, "per_page": 2, "current_page": current, "total_pages": total_pages, "links": {} } }
    })
}

#[tokio::test]
async fn servers_are_listed_across_pages_with_the_bearer_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/client"))
        .and(query_param("page", "1"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .and(header("accept", "application/json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            vec![server_json("1a7ce997", "Survival"), server_json("2b8df008", "Creative")],
            1,
            2,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/client"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(vec![server_json("3c9e0119", "Modded")], 2, 2)))
        .mount(&server)
        .await;

    let c = client(&server);
    let first = c.list_servers(1).await.unwrap();
    assert!(first.has_next());
    assert_eq!(first.items[0].name, "Survival");
    assert_eq!(first.items[0].limits.swap, -1);
    assert_eq!(first.items[0].default_allocation().unwrap().port, 25565);
    assert_eq!(first.items[0].id().unwrap(), sid());

    let all = c.list_all_servers().await.unwrap();
    let names: Vec<_> = all.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Survival", "Creative", "Modded"]);
}

#[tokio::test]
async fn resources_power_and_commands() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/resources"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "stats",
            "attributes": {
                "current_state": "running",
                "is_suspended": false,
                "resources": { "memory_bytes": 1048576, "cpu_absolute": 12.5, "disk_bytes": 2048, "network_rx_bytes": 10, "network_tx_bytes": 20, "uptime": 60000 }
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/client/servers/1a7ce997/power"))
        .and(body_json(json!({ "signal": "restart" })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/client/servers/1a7ce997/command"))
        .and(body_json(json!({ "command": "say hi" })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/client/servers/1a7ce997/command"))
        .and(body_json(json!({ "command": "stop" })))
        .respond_with(ResponseTemplate::new(502).set_body_json(json!({
            "errors": [{ "code": "HttpException", "status": "502", "detail": "Server must be online in order to send commands." }]
        })))
        .mount(&server)
        .await;

    let c = client(&server);
    let r = c.resources(&sid()).await.unwrap();
    assert_eq!(r.current_state, PowerState::Running);
    assert_eq!(r.resources.memory_bytes, 1_048_576);
    assert!((r.resources.cpu_absolute - 12.5).abs() < f64::EPSILON);
    assert_eq!(r.resources.uptime, 60_000);

    c.power(&sid(), PowerSignal::Restart).await.unwrap();
    c.send_command(&sid(), "say hi").await.unwrap();
    let err = c.send_command(&sid(), "stop").await.unwrap_err();
    assert!(matches!(err, PanelError::ServerOffline), "{err:?}");
    assert_eq!(err.message().id, "servers-panel-server-offline");
    assert!(matches!(c.send_command(&sid(), "a\nb").await, Err(PanelError::InvalidCommand)));
}

#[tokio::test]
async fn files_list_read_write_delete_and_more() {
    let server = MockServer::start().await;
    let file = |name: &str, is_file: bool| {
        json!({ "object": "file_object", "attributes": {
            "name": name, "mode": "-rw-r--r--", "mode_bits": "644", "size": 1024, "is_file": is_file,
            "is_symlink": false, "mimetype": if is_file { "text/plain" } else { "inode/directory" },
            "created_at": "2026-01-01T00:00:00+00:00", "modified_at": "2026-01-02T00:00:00+00:00"
        }})
    };
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/files/list"))
        .and(query_param("directory", "/plugins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "list",
            "data": [file("config.yml", true), file("Essentials", false), file("..", false)]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/files/contents"))
        .and(query_param("file", "/server.properties"))
        .respond_with(ResponseTemplate::new(200).set_body_string("motd=Hello\nenable-rcon=false\n"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/client/servers/1a7ce997/files/write"))
        .and(query_param("file", "/server.properties"))
        .and(body_string("motd=Bye\n"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/client/servers/1a7ce997/files/delete"))
        .and(body_json(json!({ "root": "/logs", "files": ["latest.log", "old.log.gz"] })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/client/servers/1a7ce997/files/rename"))
        .and(body_json(json!({ "root": "/", "files": [{ "from": "world/a.txt", "to": "b.txt" }] })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/client/servers/1a7ce997/files/create-folder"))
        .and(body_json(json!({ "root": "/", "name": "backups" })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/client/servers/1a7ce997/files/compress"))
        .respond_with(ResponseTemplate::new(200).set_body_json(file("archive.tar.gz", true)))
        .mount(&server)
        .await;

    let c = client(&server);
    let plugins = RemotePath::parse("plugins/").unwrap();
    let entries = c.list_files(&sid(), &plugins).await.unwrap();
    assert_eq!(entries.len(), 2, "unsafe names from the node are dropped");
    assert!(entries[0].is_file && entries[1].is_directory());

    let props = RemotePath::parse("/server.properties").unwrap();
    assert_eq!(c.read_text_file(&sid(), &props).await.unwrap(), "motd=Hello\nenable-rcon=false\n");
    c.write_file(&sid(), &props, b"motd=Bye\n".to_vec()).await.unwrap();
    c.delete_files(&sid(), &RemotePath::parse("/logs").unwrap(), &["latest.log", "old.log.gz"]).await.unwrap();
    c.rename(&sid(), &RemotePath::parse("/world/a.txt").unwrap(), &RemotePath::parse("/b.txt").unwrap()).await.unwrap();
    c.create_folder(&sid(), &RemotePath::root(), "backups").await.unwrap();
    let archive = c.compress(&sid(), &RemotePath::root(), &["world"]).await.unwrap();
    assert_eq!(archive.name, "archive.tar.gz");

    // Input validation happens before any request.
    assert!(c.delete_files(&sid(), &RemotePath::root(), &["../etc"]).await.is_err());
    assert!(c.create_folder(&sid(), &RemotePath::root(), "a/b").await.is_err());
    assert!(c.read_file(&sid(), &RemotePath::root()).await.is_err());
    assert!(ServerId::new("../admin").is_err());
}

#[tokio::test]
async fn file_read_is_size_limited() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/files/contents"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 2000]))
        .mount(&server)
        .await;
    let c = client_with(&server, PanelConfig { max_file_read_bytes: 1000, ..config() });
    let err = c.read_file(&sid(), &RemotePath::parse("/big.log").unwrap()).await.unwrap_err();
    assert!(matches!(err, PanelError::TooLarge { limit: 1000 }), "{err:?}");
}

#[tokio::test]
async fn signed_download_and_upload_never_send_the_api_key() {
    let server = MockServer::start().await;
    let base = server.uri();
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/files/download"))
        .and(query_param("file", "/world.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "signed_url", "attributes": { "url": format!("{base}/download/file?token=dl-token") }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/download/file"))
        .and(query_param("token", "dl-token"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PK\x03\x04 zip bytes".to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/files/upload"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "signed_url", "attributes": { "url": format!("{base}/upload/file?token=up-token") }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/upload/file"))
        .and(query_param("token", "up-token"))
        .and(query_param("directory", "/plugins"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    let c = client(&server);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("downloads/world.zip");
    let mut seen = Vec::new();
    let n = c
        .download_file(&sid(), &RemotePath::parse("/world.zip").unwrap(), &dest, |done, total| seen.push((done, total)))
        .await
        .unwrap();
    assert_eq!(n, 14);
    assert_eq!(std::fs::read(&dest).unwrap(), b"PK\x03\x04 zip bytes");
    assert!(!dir.path().join("downloads/world.zip.part").exists());
    assert_eq!(seen.last(), Some(&(14, Some(14))));

    let signed = c.upload_url(&sid()).await.unwrap();
    assert!(!format!("{signed:?}").contains("up-token"), "signed URLs are masked in Debug");

    let local = dir.path().join("plugin.jar");
    std::fs::write(&local, b"jar contents").unwrap();
    let progress = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let p = progress.clone();
    let sent = c
        .upload_file(&sid(), &RemotePath::parse("/plugins").unwrap(), "plugin.jar", &local, move |done, _| {
            p.store(done, std::sync::atomic::Ordering::SeqCst);
        })
        .await
        .unwrap();
    assert_eq!(sent, 12);
    assert_eq!(progress.load(std::sync::atomic::Ordering::SeqCst), 12);
    c.upload_bytes(&sid(), &RemotePath::parse("/plugins").unwrap(), "notes.txt", b"hi".to_vec()).await.unwrap();

    // The API key goes to the panel only, never to the node.
    let requests = server.received_requests().await.unwrap();
    for r in &requests {
        let to_node = r.url.path().starts_with("/download") || r.url.path().starts_with("/upload");
        assert_eq!(r.headers.contains_key("authorization"), !to_node, "{}", r.url);
    }
    let upload = requests.iter().find(|r| r.url.path() == "/upload/file").unwrap();
    let body = String::from_utf8_lossy(&upload.body);
    assert!(
        body.contains("name=\"files\"") && body.contains("filename=\"plugin.jar\"") && body.contains("jar contents")
    );
}

#[tokio::test]
async fn insecure_signed_urls_are_refused() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/files/download"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "signed_url", "attributes": { "url": "http://node.example.com:8080/download/file?token=t" }
        })))
        .mount(&server)
        .await;
    let c = client(&server);
    let err = c.file_download_url(&sid(), &RemotePath::parse("/a").unwrap()).await.unwrap_err();
    assert!(matches!(err, PanelError::InsecureTransport { .. }), "{err:?}");
}

#[tokio::test]
async fn download_size_limit_removes_the_partial_file() {
    let server = MockServer::start().await;
    let base = server.uri();
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/backups/0d7a5b0e-8f2b-4d4b-9a5e-3a1b2c3d4e5f/download"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "signed_url", "attributes": { "url": format!("{base}/backup?token=b") }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/backup"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 4096]))
        .mount(&server)
        .await;
    let c = client_with(&server, PanelConfig { max_download_bytes: 1024, ..config() });
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("backup.tar.gz");
    let err = c.download_backup(&sid(), "0d7a5b0e-8f2b-4d4b-9a5e-3a1b2c3d4e5f", &dest, |_, _| {}).await.unwrap_err();
    assert!(matches!(err, PanelError::TooLarge { limit: 1024 }), "{err:?}");
    assert!(!dest.exists());
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none(), "no .part left behind");
    assert!(c.delete_backup(&sid(), "bad/../id").await.is_err());
}

#[tokio::test]
async fn rate_limit_is_retried_then_reported() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/client/account"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .up_to_n_times(2)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/client/account"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "user", "attributes": { "id": 1, "admin": false, "username": "steve", "email": "steve@example.com", "first_name": "Steve", "last_name": "", "language": "en" }
        })))
        .mount(&server)
        .await;
    let c = client(&server);
    assert_eq!(c.account().await.unwrap().username, "steve");
    assert_eq!(server.received_requests().await.unwrap().len(), 3);

    // Always limited (and POSTs are retried on 429 too: the request was not processed).
    let limited = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/client/servers/1a7ce997/power"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .mount(&limited)
        .await;
    let err = client(&limited).power(&sid(), PowerSignal::Start).await.unwrap_err();
    assert!(matches!(err, PanelError::RateLimited { retry_after: Some(d) } if d.is_zero()), "{err:?}");
    assert_eq!(limited.received_requests().await.unwrap().len(), 3, "1 try + 2 retries");

    // A Retry-After beyond the configured maximum is not waited for.
    let slow = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "3600"))
        .mount(&slow)
        .await;
    let err = client(&slow).account().await.unwrap_err();
    assert!(matches!(err, PanelError::RateLimited { retry_after: Some(d) } if d.as_secs() == 3600));
    assert_eq!(slow.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn http_errors_are_mapped() {
    let server = MockServer::start().await;
    let route = |p: &str, status: u16, body: Value| {
        Mock::given(path(format!("/api/client/servers/1a7ce997/{p}")))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
    };
    route("resources", 401, json!({})).mount(&server).await;
    route("databases", 403, json!({})).mount(&server).await;
    route("schedules", 404, json!({})).mount(&server).await;
    route(
        "backups",
        409,
        json!({ "errors": [{ "code": "ConflictHttpException", "status": "409", "detail": "Server is\nbusy" }] }),
    )
    .mount(&server)
    .await;
    route("network/allocations", 503, json!({})).mount(&server).await;
    route("startup", 422, json!({ "errors": [{ "detail": "The key field is required." }] })).mount(&server).await;

    let c = client(&server);
    assert!(matches!(c.resources(&sid()).await, Err(PanelError::Unauthorized)));
    assert!(matches!(c.list_databases(&sid()).await, Err(PanelError::Forbidden)));
    assert!(matches!(c.list_schedules(&sid()).await, Err(PanelError::NotFound)));
    let err = c.create_backup(&sid(), &BackupRequest::default()).await.unwrap_err();
    assert!(matches!(&err, PanelError::Conflict { detail: Some(d) } if d == "Server is busy"), "{err:?}");
    // 503 on a GET is retried, then reported.
    assert!(matches!(c.list_allocations(&sid()).await, Err(PanelError::ServerError { status: 503 })));
    let err = c.startup(&sid()).await.unwrap_err();
    assert!(matches!(&err, PanelError::Rejected { status: 422, detail: Some(_) }));
    let m = err.message();
    assert_eq!(m.id, "servers-panel-rejected");

    // The API key never shows up in errors.
    for e in [PanelError::Unauthorized, err] {
        assert!(!format!("{e} {e:?}").contains(KEY));
    }
}

#[tokio::test]
async fn backups_databases_schedules_allocations_startup() {
    let server = MockServer::start().await;
    let backup = json!({ "object": "backup", "attributes": {
        "uuid": "0d7a5b0e-8f2b-4d4b-9a5e-3a1b2c3d4e5f", "is_successful": true, "is_locked": false, "name": "Nightly",
        "ignored_files": [], "checksum": "sha1:abc", "bytes": 123456, "created_at": "2026-01-01T00:00:00+00:00",
        "completed_at": "2026-01-01T00:01:00+00:00"
    }});
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/backups"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "list", "data": [backup.clone()],
            "meta": { "pagination": { "total": 1, "count": 1, "per_page": 20, "current_page": 1, "total_pages": 1 }, "backup_count": 1 }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/client/servers/1a7ce997/backups"))
        .and(body_json(json!({ "name": "Nightly", "is_locked": false })))
        .respond_with(ResponseTemplate::new(200).set_body_json(backup))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/client/servers/1a7ce997/backups/0d7a5b0e-8f2b-4d4b-9a5e-3a1b2c3d4e5f"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/databases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "object": "list", "data": [
            { "object": "server_database", "attributes": { "id": "bEY4yAD5", "host": { "address": "127.0.0.1", "port": 3306 }, "name": "s1_luckperms", "username": "u1_x", "connections_from": "%", "max_connections": 0 } }
        ]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/schedules"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "object": "list", "data": [
            { "object": "server_schedule", "attributes": {
                "id": 1, "name": "Restart", "cron": { "day_of_week": "*", "day_of_month": "*", "month": "*", "hour": "4", "minute": "0" },
                "is_active": true, "is_processing": false, "only_when_online": true, "last_run_at": null, "next_run_at": "2026-01-02T04:00:00+00:00",
                "created_at": "2026-01-01T00:00:00+00:00", "updated_at": "2026-01-01T00:00:00+00:00",
                "relationships": { "tasks": { "object": "list", "data": [
                    { "object": "schedule_task", "attributes": { "id": 1, "sequence_id": 1, "action": "power", "payload": "restart", "time_offset": 0, "is_queued": false, "continue_on_failure": false, "created_at": "x", "updated_at": "y" } }
                ] } }
            } }
        ]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/network/allocations"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "object": "list", "data": [
            { "object": "allocation", "attributes": { "id": 1, "ip": "45.86.0.1", "ip_alias": null, "port": 25565, "notes": "main", "is_default": true } }
        ]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/startup"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "list",
            "data": [{ "object": "egg_variable", "attributes": {
                "name": "Server Jar File", "description": "The jar", "env_variable": "SERVER_JARFILE", "default_value": "server.jar",
                "server_value": "paper.jar", "is_editable": true, "rules": "required|string|max:20"
            } }],
            "meta": { "startup_command": "java -jar paper.jar", "raw_startup_command": "java -jar {{SERVER_JARFILE}}", "docker_images": [] }
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/client/servers/1a7ce997/startup/variable"))
        .and(body_json(json!({ "key": "SERVER_JARFILE", "value": "purpur.jar" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "object": "egg_variable", "attributes": {
            "name": "Server Jar File", "env_variable": "SERVER_JARFILE", "server_value": "purpur.jar", "is_editable": true
        }})))
        .mount(&server)
        .await;

    let c = client(&server);
    let backups = c.list_backups(&sid(), 1).await.unwrap();
    assert_eq!(backups.items[0].bytes, 123_456);
    assert!(!backups.has_next());
    let created = c
        .create_backup(&sid(), &BackupRequest { name: Some("Nightly".into()), ignored: None, is_locked: false })
        .await
        .unwrap();
    c.delete_backup(&sid(), &created.uuid).await.unwrap();
    assert_eq!(c.list_databases(&sid()).await.unwrap()[0].host.port, 3306);
    let schedules = c.list_schedules(&sid()).await.unwrap();
    assert_eq!(schedules[0].cron.hour, "4");
    assert_eq!(schedules[0].tasks()[0].payload, "restart");
    assert_eq!(c.list_allocations(&sid()).await.unwrap()[0].notes.as_deref(), Some("main"));
    let startup = c.startup(&sid()).await.unwrap();
    assert_eq!(startup.variables[0].server_value.as_deref(), Some("paper.jar"));
    assert!(startup.docker_images.is_empty(), "PHP's [] for an empty map is accepted");
    let v = c.update_startup_variable(&sid(), "SERVER_JARFILE", "purpur.jar").await.unwrap();
    assert_eq!(v.server_value.as_deref(), Some("purpur.jar"));
    assert!(c.update_startup_variable(&sid(), "BAD KEY", "x").await.is_err());
}

#[test]
fn plain_http_panels_are_refused_unless_local_and_allowed() {
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let key = || SecretString::new(KEY);
    let err = PanelClient::new(http.clone(), "http://panel.example.com", key(), config()).unwrap_err();
    assert!(matches!(err, PanelError::InsecureTransport { .. }));
    let err = PanelClient::new(http.clone(), "http://127.0.0.1:8080", key(), PanelConfig::default()).unwrap_err();
    assert!(matches!(err, PanelError::InsecureTransport { .. }));
    assert!(PanelClient::new(http.clone(), "https://panel.example.com", key(), PanelConfig::default()).is_ok());
    let err = PanelClient::new(http, "https://panel.example.com", SecretString::new("ptla_app"), config()).unwrap_err();
    assert!(matches!(err, PanelError::ApplicationApiKey));
}

fn png_header(w: u32, h: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&w.to_be_bytes());
    v.extend_from_slice(&h.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    v
}

#[tokio::test]
async fn server_icon_is_read_only_and_validated() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/files/contents"))
        .and(query_param("file", "/server-icon.png"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(png_header(64, 64)))
        .expect(1)
        .mount(&server)
        .await;
    let icon = client(&server).server_icon(&sid()).await.unwrap().unwrap();
    assert_eq!(hermes_servers::panel::png_dimensions(&icon), Some((64, 64)));

    let missing = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"errors": [{"code": "NotFoundHttpException"}]})))
        .mount(&missing)
        .await;
    assert_eq!(client(&missing).server_icon(&sid()).await.unwrap(), None);

    let junk = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"<html>".to_vec()))
        .mount(&junk)
        .await;
    assert_eq!(client(&junk).server_icon(&sid()).await.unwrap(), None);
    let huge = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(png_header(4096, 4096)))
        .mount(&huge)
        .await;
    assert_eq!(client(&huge).server_icon(&sid()).await.unwrap(), None);
}
