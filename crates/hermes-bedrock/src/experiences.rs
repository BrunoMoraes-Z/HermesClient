//! Experiences the player joined recently (Mojang's featured and creator events), from the game's
//! `minecraftpe/recentlyPlayed/*.json`. It is a history, not the catalog of what is running now.

use std::fs;
use std::io::Read as _;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde_json::Value;

const MAX_BYTES: u64 = 256 * 1024;
const MAX_EXPERIENCES: usize = 20;
const MAX_NAME_CHARS: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Experience {
    /// A UUID, safe to put in a `minecraft://` link.
    pub id: String,
    pub name: String,
    pub last_joined: Option<SystemTime>,
}

/// `8-4-4-4-12` hexadecimal digits.
pub fn is_valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// The experiences of the file, most recently joined first.
pub fn parse(text: &str) -> Vec<Experience> {
    let Ok(file) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let mut out: Vec<Experience> = file["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let target = &entry["target"];
            let id = target["experienceId"].as_str().filter(|id| is_valid_id(id))?;
            let name: String = entry["displayName"].as_str()?.trim().chars().take(MAX_NAME_CHARS).collect();
            let joined = entry["lastSuccessfulJoinTimeEpochSeconds"]
                .as_u64()
                .and_then(|s| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(s)));
            (target["type"].as_str() == Some("Experience") && !name.is_empty()).then(|| Experience {
                id: id.to_owned(),
                name,
                last_joined: joined,
            })
        })
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.last_joined));
    out.truncate(MAX_EXPERIENCES);
    out
}

/// Reads the newest history file of the player at `root` (`com.mojang`).
pub(crate) fn read_from(root: &Path) -> Vec<Experience> {
    let newest = fs::read_dir(root.join("minecraftpe").join("recentlyPlayed"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
    let mut text = String::new();
    let read = newest.and_then(|p| fs::File::open(p).ok()).map(|f| f.take(MAX_BYTES).read_to_string(&mut text));
    if matches!(read, Some(Ok(_))) { parse(&text) } else { Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_experiences_with_a_valid_id() {
        let text = r#"{"version":1,"entries":[
            {"displayName":"Old","lastSuccessfulJoinTimeEpochSeconds":1,"target":{"type":"Experience","experienceId":"00000000-0000-0000-0000-000000000001"}},
            {"displayName":"New","lastSuccessfulJoinTimeEpochSeconds":2,"target":{"type":"Experience","experienceId":"00000000-0000-0000-0000-00000000000a"}},
            {"displayName":"Server","target":{"type":"ExternalServer","externalServerAddress":"a:1"}},
            {"displayName":"Bad","target":{"type":"Experience","experienceId":"x&serverUrl=evil"}}
        ]}"#;
        let names: Vec<String> = parse(text).into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["New", "Old"]);
        assert!(parse("not json").is_empty());
    }
}
