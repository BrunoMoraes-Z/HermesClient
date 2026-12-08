//! Local-server support: stdin pipe, resource usage and inbound connections (Windows).
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hermes_core::InstanceId;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
use hermes_sandbox::{Sandbox, SpawnOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn system32(exe: &str) -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    Path::new(&root).join("System32").join(exe)
}

fn env(tmp: &Path) -> BTreeMap<String, String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut env = BTreeMap::new();
    env.insert("SystemRoot".into(), root.clone());
    env.insert("windir".into(), root.clone());
    env.insert("PATH".into(), format!(r"{root}\System32"));
    for k in ["TEMP", "TMP", "USERPROFILE", "LOCALAPPDATA", "APPDATA"] {
        env.insert(k.into(), tmp.display().to_string());
    }
    env
}

fn plan(id: &str, exe: PathBuf, first: &str, args: &[&str], cwd: &Path) -> LaunchPlan {
    LaunchPlan {
        instance: InstanceId::parse(id).unwrap(),
        java: exe,
        jvm_args: vec![],
        main_class: first.into(),
        game_args: args.iter().map(|a| Arg::plain(*a)).collect(),
        cwd: cwd.to_path_buf(),
        env: env(cwd),
        fs: FsGrants { read_only: vec![], read_write: vec![cwd.to_path_buf()] },
        network: NetworkIntent::default(),
        log_format: LogFormat::PlainText,
    }
}

fn policy(network: NetworkPolicy) -> SandboxPolicy {
    let mut p = SandboxPolicy::for_profile(SandboxProfile::Balanced);
    p.network = network;
    p
}

#[tokio::test]
async fn stdin_pipe_reaches_the_sandboxed_process() {
    let dir = tempfile::tempdir().unwrap();
    // `findstr "^"` copies stdin to stdout until EOF.
    let p = plan("hermes-test-stdin", system32("findstr.exe"), "^", &[], dir.path());
    let opts = SpawnOptions { grant_java_home: false, stdin_pipe: true, ..SpawnOptions::default() };
    let mut proc = Sandbox::spawn(&p, &policy(NetworkPolicy::Blocked), &opts).unwrap();
    let mut stdin = proc.take_stdin().expect("stdin pipe");
    let mut out = proc.take_stdout().unwrap();
    let usage = proc.resource_usage().unwrap();
    assert!(usage.working_set_bytes > 0, "{usage:?}");
    stdin.write_all(b"say hello\r\nlist\r\n").await.unwrap();
    stdin.flush().await.unwrap();
    drop(stdin);
    let mut s = String::new();
    tokio::time::timeout(Duration::from_secs(20), out.read_to_string(&mut s)).await.unwrap().unwrap();
    let status = proc.wait().await.unwrap();
    assert!(s.contains("say hello") && s.contains("list"), "{s:?} (exit {})", status.code);
}

#[tokio::test]
async fn stdin_is_nul_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let p = plan("hermes-test-stdin-nul", system32("findstr.exe"), "^", &[], dir.path());
    let opts = SpawnOptions { grant_java_home: false, ..SpawnOptions::default() };
    let mut proc = Sandbox::spawn(&p, &policy(NetworkPolicy::Blocked), &opts).unwrap();
    assert!(proc.take_stdin().is_none());
    tokio::time::timeout(Duration::from_secs(20), proc.wait()).await.unwrap().unwrap();
}

/// Measures whether a sandboxed listener (inbound capabilities granted) is reachable from this
/// (unsandboxed) process over loopback and over the machine's LAN address. Ignored: needs a
/// JDK 11–23 (`HERMES_TEST_JAVA`, default `C:\Program Files\Java\jdk-21\bin\java.exe`), opens a
/// port and may trigger a firewall prompt. Run with
/// `cargo test -p hermes-sandbox --test server_io -- --ignored --nocapture`.
#[tokio::test]
#[ignore]
async fn inbound_listener_reachability() {
    let java = PathBuf::from(
        std::env::var("HERMES_TEST_JAVA").unwrap_or_else(|_| r"C:\Program Files\Java\jdk-21\bin\java.exe".into()),
    );
    if !java.is_file() {
        eprintln!("skipped: no {}", java.display());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let port = 25_000 + (std::process::id() % 5000) as u16;
    std::fs::write(
        dir.path().join("Listen.java"),
        format!(
            "public class Listen {{ public static void main(String[] a) throws Exception {{
             var s = new java.net.ServerSocket({port}); s.setSoTimeout(12000); System.out.println(\"listening\"); System.out.flush();
             try {{ while (true) {{ s.accept().close(); System.out.println(\"accepted\"); System.out.flush(); }} }}
             catch (java.net.SocketTimeoutException e) {{ System.out.println(\"done\"); }} }} }}"
        ),
    )
    .unwrap();
    let src = dir.path().join("Listen.java");
    let mut p = plan("hermes-test-listen", java, &src.display().to_string(), &[], dir.path());
    p.fs.read_only.push(src.clone());
    let opts = SpawnOptions { allow_inbound: true, ..SpawnOptions::default() };
    let mut proc = Sandbox::spawn(&p, &policy(NetworkPolicy::AllowAll), &opts).unwrap();
    eprintln!("capabilities: {:?}", proc.report().capabilities);
    let mut out = proc.take_stdout().unwrap();
    let mut err = proc.take_stderr().unwrap();
    tokio::time::sleep(Duration::from_secs(6)).await;
    let try_connect = |ip: std::net::IpAddr| {
        std::net::TcpStream::connect_timeout(&std::net::SocketAddr::new(ip, port), Duration::from_secs(3)).map(|_| ())
    };
    eprintln!("loopback connect: {:?}", try_connect([127, 0, 0, 1].into()));
    // This machine's LAN address (no packet is sent by a UDP "connect").
    let lan = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|u| u.connect("192.0.2.1:9").map(|_| u))
        .and_then(|u| u.local_addr());
    if let Ok(addr) = lan {
        eprintln!("LAN {} connect: {:?}", addr.ip(), try_connect(addr.ip()));
    }
    let (mut s, mut e) = (String::new(), String::new());
    let _ = tokio::join!(out.read_to_string(&mut s), err.read_to_string(&mut e));
    let status = proc.wait().await.unwrap();
    eprintln!("exit {} stdout {s:?} stderr {e:?}", status.code);
}

/// The reverse direction: a sandboxed **client** (`internetClient` + LAN) connecting to a
/// listener of this unsandboxed process over loopback and the LAN address (what a sandboxed game
/// joining a server on the same PC does). Ignored, same requirements as above.
#[tokio::test]
#[ignore]
async fn sandboxed_client_reaches_host_listener() {
    let java = PathBuf::from(
        std::env::var("HERMES_TEST_JAVA").unwrap_or_else(|_| r"C:\Program Files\Java\jdk-21\bin\java.exe".into()),
    );
    if !java.is_file() {
        eprintln!("skipped: no {}", java.display());
        return;
    }
    let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let lan = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|u| u.connect("192.0.2.1:9").map(|_| u))
        .and_then(|u| u.local_addr())
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into());
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("Connect.java");
    std::fs::write(
        &src,
        format!(
            "public class Connect {{ public static void main(String[] a) {{ for (String h : new String[]{{\"127.0.0.1\", \"{lan}\"}}) {{\n\
             try (var s = new java.net.Socket()) {{ s.connect(new java.net.InetSocketAddress(h, {port}), 3000); System.out.println(h + \" ok\"); }}\n\
             catch (Exception e) {{ System.out.println(h + \" \" + e); }} }} }} }}"
        ),
    )
    .unwrap();
    let mut p = plan("hermes-test-connect", java, &src.display().to_string(), &[], dir.path());
    p.fs.read_only.push(src.clone());
    let opts = SpawnOptions { allow_lan: true, ..SpawnOptions::default() };
    let mut proc = Sandbox::spawn(&p, &policy(NetworkPolicy::AllowAll), &opts).unwrap();
    let mut out = proc.take_stdout().unwrap();
    let mut s = String::new();
    out.read_to_string(&mut s).await.unwrap();
    proc.wait().await.unwrap();
    let mut accepted = 0;
    while listener.accept().is_ok() {
        accepted += 1;
    }
    eprintln!("sandboxed client: {s:?}; host accepted {accepted} connection(s)");
}
