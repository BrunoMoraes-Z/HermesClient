//! Editing the game's saved servers (`external_servers.txt`): add, remove and reorder. One server
//! per line, `index:name:host:port:timestamp`, where the index is the position in the list and is
//! renumbered on every change. The format is not documented by Mojang, so a file with a line that
//! cannot be read is never rewritten.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::data::{MAX_SERVERS_BYTES, Server};
use crate::error::{BedrockError, Result};

const MAX_NAME_CHARS: usize = 64;

/// A change to the list. `at`/`from`/`to` are positions, starting at 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerChange {
    Add(Server),
    /// New name or address; the position stays.
    Replace {
        at: usize,
        server: Server,
    },
    Remove {
        at: usize,
    },
    Move {
        from: usize,
        to: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    server: Server,
    timestamp: u64,
}

/// The list file under a player's `com.mojang` folder.
pub fn list_path(root: &Path) -> PathBuf {
    root.join("minecraftpe").join("external_servers.txt")
}

/// A new server from what the player typed. `address` may carry the port (`host:port`), which
/// then wins over `port`; an empty `port` means the default.
pub fn new_server(name: &str, address: &str, port: &str) -> Result<Server> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(|c| c == ':' || c.is_control()) {
        return Err(BedrockError::ServerName);
    }
    let (host, port) = match address.trim().rsplit_once(':') {
        Some((host, typed)) => (host, typed),
        None => (address.trim(), port.trim()),
    };
    let port = if port.is_empty() { Some(19132) } else { port.parse::<u16>().ok().filter(|p| *p != 0) };
    match port {
        Some(port) if !host.contains(':') && crate::link::is_valid_host(host) => {
            Ok(Server { name: name.to_owned(), host: host.to_owned(), port })
        }
        _ => Err(BedrockError::ServerAddress),
    }
}

fn parse(text: &str) -> Result<Vec<Entry>> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let entry = || {
                let (index, rest) = line.trim().split_once(':')?;
                index.parse::<u32>().ok()?;
                let mut fields = rest.rsplitn(4, ':');
                let timestamp = fields.next()?.parse().ok()?;
                let port = fields.next()?.parse().ok()?;
                let host = fields.next()?.to_owned();
                let name = fields.next()?.to_owned();
                crate::link::is_valid_host(&host).then_some(Entry { server: Server { name, host, port }, timestamp })
            };
            entry().ok_or(BedrockError::ServerListUnreadable)
        })
        .collect()
}

fn render(entries: &[Entry]) -> String {
    entries
        .iter()
        .enumerate()
        .map(|(i, Entry { server: s, timestamp })| format!("{}:{}:{}:{}:{timestamp}\n", i + 1, s.name, s.host, s.port))
        .collect()
}

fn change(entries: &mut Vec<Entry>, change: &ServerChange, now: u64) -> Result<()> {
    match change {
        ServerChange::Add(server) => entries.push(Entry { server: server.clone(), timestamp: now }),
        ServerChange::Replace { at, server } if *at < entries.len() => {
            entries[*at].server = server.clone();
        }
        ServerChange::Remove { at } if *at < entries.len() => {
            entries.remove(*at);
        }
        ServerChange::Move { from, to } if *from < entries.len() && *to < entries.len() => {
            let entry = entries.remove(*from);
            entries.insert(*to, entry);
        }
        _ => return Err(BedrockError::ServerListChanged),
    }
    Ok(())
}

/// Applies `edit` to the list of the player at `root` and returns the new list. `shown` is what the
/// player saw: if the file no longer says that, nothing is written. The previous file is copied to
/// `backup` first. The game must be closed (the caller checks). Blocking.
pub fn edit(root: &Path, shown: &[Server], edit: &ServerChange, backup: &Path, now: u64) -> Result<Vec<Server>> {
    let path = list_path(root);
    let io = |e: std::io::Error| BedrockError::ServerListWrite(e.to_string());
    let mut text = String::new();
    let exists = match fs::File::open(&path) {
        Ok(file) => {
            // A list larger than what Hermes reads would be cut short by rewriting it.
            file.take(MAX_SERVERS_BYTES + 1)
                .read_to_string(&mut text)
                .map_err(|_| BedrockError::ServerListUnreadable)?;
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(io(e)),
    };
    if text.len() as u64 > MAX_SERVERS_BYTES {
        return Err(BedrockError::ServerListUnreadable);
    }
    let mut entries = parse(&text)?;
    if !entries.iter().map(|e| &e.server).eq(shown) {
        return Err(BedrockError::ServerListChanged);
    }
    change(&mut entries, edit, now)?;
    if exists {
        if let Some(dir) = backup.parent() {
            fs::create_dir_all(dir).map_err(io)?;
        }
        fs::copy(&path, backup).map_err(io)?;
    } else if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io)?;
    }
    let temp = path.with_extension("txt.hermes-tmp");
    fs::write(&temp, render(&entries)).map_err(io)?;
    fs::rename(&temp, &path).map_err(io)?;
    Ok(entries.into_iter().map(|e| e.server).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "1:A:a.example.com:19132:10\n2:B:b.example.com:19132:20\n3:C:c.example.com:19133:30\n";

    fn run(text: &str, change: ServerChange) -> (Result<Vec<Server>>, String, Option<String>) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("com.mojang");
        fs::create_dir_all(root.join("minecraftpe")).unwrap();
        fs::write(list_path(&root), text).unwrap();
        let shown = crate::data::parse_servers(text);
        let backup = dir.path().join("backup").join("servers.txt");
        let result = edit(&root, &shown, &change, &backup, 99);
        (result, fs::read_to_string(list_path(&root)).unwrap(), fs::read_to_string(backup).ok())
    }

    #[test]
    fn moving_renumbers_by_position() {
        let (_, text, backup) = run(LIST, ServerChange::Move { from: 0, to: 2 });
        assert_eq!(text, "1:B:b.example.com:19132:20\n2:C:c.example.com:19133:30\n3:A:a.example.com:19132:10\n");
        assert_eq!(backup.as_deref(), Some(LIST));
    }

    #[test]
    fn adding_and_removing_renumber() {
        let new = new_server(" D ", "d.example.com:25000", "").unwrap();
        let (_, text, _) = run(LIST, ServerChange::Add(new));
        assert!(text.ends_with("4:D:d.example.com:25000:99\n"), "{text}");
        let (_, text, _) = run(LIST, ServerChange::Remove { at: 1 });
        assert_eq!(text, "1:A:a.example.com:19132:10\n2:C:c.example.com:19133:30\n");
    }

    #[test]
    fn replacing_keeps_position_and_date() {
        let server = new_server("B2", "new.example.com", "19140").unwrap();
        let (_, text, _) = run(LIST, ServerChange::Replace { at: 1, server });
        assert_eq!(text, LIST.replace("B:b.example.com:19132", "B2:new.example.com:19140"));
    }

    #[test]
    fn an_unknown_line_or_a_changed_list_is_never_rewritten() {
        let odd = format!("{LIST}something new\n");
        let (result, text, _) = run(&odd, ServerChange::Remove { at: 0 });
        assert!(matches!(result, Err(BedrockError::ServerListUnreadable)));
        assert_eq!(text, odd);

        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("minecraftpe")).unwrap();
        fs::write(list_path(dir.path()), LIST).unwrap();
        let stale = edit(dir.path(), &[], &ServerChange::Remove { at: 0 }, &dir.path().join("b"), 0);
        assert!(matches!(stale, Err(BedrockError::ServerListChanged)));
    }

    #[test]
    fn typed_fields_are_checked() {
        assert_eq!(new_server("x", "h.example.com", "").unwrap().port, 19132);
        assert!(matches!(new_server("a:b", "h", ""), Err(BedrockError::ServerName)));
        assert!(matches!(new_server("x\n2", "h", ""), Err(BedrockError::ServerName)));
        for (address, port) in [("", ""), ("h h", ""), ("h", "0"), ("h", "70000"), ("a:b:1", "")] {
            assert!(matches!(new_server("x", address, port), Err(BedrockError::ServerAddress)), "{address} {port}");
        }
    }
}
