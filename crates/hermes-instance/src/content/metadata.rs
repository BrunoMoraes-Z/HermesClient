//! Mod metadata reading (`docs/04` §6.1) **without executing anything**: we only read text files
//! inside the jar, with zip-bomb limits.

use std::io::{Read, Seek};
use std::path::Path;

use serde_json::Value;

use crate::error::{InstanceError, Result, io_err};

/// Anti zip-bomb limits.
#[derive(Debug, Clone, Copy)]
pub struct MetadataLimits {
    /// Maximum entries in the central directory.
    pub max_entries: usize,
    /// Maximum uncompressed size of each metadata file read.
    pub max_file_bytes: u64,
}

impl Default for MetadataLimits {
    fn default() -> Self {
        Self { max_entries: 200_000, max_file_bytes: 1024 * 1024 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModFormat {
    Fabric,
    Quilt,
    /// `META-INF/mods.toml` (Forge 1.13+ and NeoForge < 20.5).
    ModsToml,
    /// `META-INF/neoforge.mods.toml`.
    NeoForgeModsToml,
    /// `mcmod.info` (Forge ≤ 1.12.2).
    McModInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModMetadata {
    pub format: Option<ModFormat>,
    pub id: String,
    pub name: Option<String>,
    pub version: Option<String>,
    pub authors: Vec<String>,
    pub description: Option<String>,
    /// Icon path inside the jar (not validated; check it before extracting).
    pub icon: Option<String>,
}

/// Reads every recognized metadata file in a jar (multi-loader jars may have several).
pub fn read_mod_metadata(path: &Path) -> Result<Vec<ModMetadata>> {
    read_mod_metadata_with(path, MetadataLimits::default())
}

pub fn read_mod_metadata_with(path: &Path, limits: MetadataLimits) -> Result<Vec<ModMetadata>> {
    let file = std::fs::File::open(path).map_err(io_err(path))?;
    let zerr = |e: zip::result::ZipError| InstanceError::Zip { path: path.to_owned(), message: e.to_string() };
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(zerr)?;
    if zip.len() > limits.max_entries {
        return Err(InstanceError::LimitExceeded(format!("{} entries in zip (max {})", zip.len(), limits.max_entries)));
    }
    let mut out = Vec::new();
    if let Some(text) = read_entry(&mut zip, "fabric.mod.json", limits)? {
        out.extend(parse_fabric(&text));
    }
    if let Some(text) = read_entry(&mut zip, "quilt.mod.json", limits)? {
        out.extend(parse_quilt(&text));
    }
    for (name, fmt) in
        [("META-INF/neoforge.mods.toml", ModFormat::NeoForgeModsToml), ("META-INF/mods.toml", ModFormat::ModsToml)]
    {
        if let Some(text) = read_entry(&mut zip, name, limits)? {
            let mut mods = parse_mods_toml(&text, fmt);
            if mods.iter().any(|m| m.version.as_deref().is_some_and(|v| v.contains("${file.jarVersion}"))) {
                let impl_version = read_entry(&mut zip, "META-INF/MANIFEST.MF", limits)?
                    .and_then(|mf| manifest_attr(&mf, "Implementation-Version"));
                for m in &mut mods {
                    if m.version.as_deref().is_some_and(|v| v.contains("${file.jarVersion}")) {
                        m.version = impl_version.clone();
                    }
                }
            }
            out.extend(mods);
        }
    }
    if let Some(text) = read_entry(&mut zip, "mcmod.info", limits)? {
        out.extend(parse_mcmod_info(&text));
    }
    Ok(out)
}

fn read_entry<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str, limits: MetadataLimits) -> Result<Option<String>> {
    let mut entry = match zip.by_name(name) {
        Ok(e) => e,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(InstanceError::Zip { path: name.into(), message: e.to_string() }),
    };
    if entry.size() > limits.max_file_bytes {
        return Err(InstanceError::LimitExceeded(format!("{name}: {} bytes", entry.size())));
    }
    let mut buf = Vec::new();
    // `take` guards against a fake declared size in the header.
    (&mut entry)
        .take(limits.max_file_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| InstanceError::Zip { path: name.into(), message: e.to_string() })?;
    if buf.len() as u64 > limits.max_file_bytes {
        return Err(InstanceError::LimitExceeded(format!("{name}: uncompressed size exceeds the limit")));
    }
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if text.starts_with('\u{feff}') {
        text.remove(0);
    }
    Ok(Some(text))
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned).filter(|s| !s.is_empty())
}

fn person_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|a| match a {
                Value::String(s) => Some(s.clone()),
                Value::Object(o) => o.get("name").and_then(Value::as_str).map(str::to_owned),
                _ => None,
            })
            .collect(),
        Some(Value::String(s)) => split_authors(s),
        Some(Value::Object(map)) => map.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

fn split_authors(s: &str) -> Vec<String> {
    s.split([',', ';']).map(|a| a.trim().to_owned()).filter(|a| !a.is_empty()).collect()
}

/// `icon` as a string or a `size → path` map (picks the largest).
fn icon_field(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Object(map) => map
            .iter()
            .filter_map(|(k, v)| Some((k.parse::<u32>().unwrap_or(0), v.as_str()?)))
            .max_by_key(|(k, _)| *k)
            .map(|(_, p)| p.to_owned()),
        _ => None,
    }
}

fn parse_fabric(text: &str) -> Option<ModMetadata> {
    let v: Value = parse_json_lenient(text)?;
    Some(ModMetadata {
        format: Some(ModFormat::Fabric),
        id: str_field(&v, "id")?,
        name: str_field(&v, "name"),
        version: str_field(&v, "version"),
        authors: person_list(v.get("authors")),
        description: str_field(&v, "description"),
        icon: icon_field(v.get("icon")),
    })
}

fn parse_quilt(text: &str) -> Option<ModMetadata> {
    let v: Value = parse_json_lenient(text)?;
    let ql = v.get("quilt_loader")?;
    let meta = ql.get("metadata").cloned().unwrap_or(Value::Null);
    Some(ModMetadata {
        format: Some(ModFormat::Quilt),
        id: str_field(ql, "id")?,
        name: str_field(&meta, "name"),
        version: str_field(ql, "version"),
        authors: person_list(meta.get("contributors")),
        description: str_field(&meta, "description"),
        icon: icon_field(meta.get("icon")),
    })
}

fn parse_mods_toml(text: &str, format: ModFormat) -> Vec<ModMetadata> {
    let Ok(doc) = toml::from_str::<toml::Table>(text) else { return Vec::new() };
    let top_logo = doc.get("logoFile").and_then(toml::Value::as_str).map(str::to_owned);
    let top_authors = doc.get("authors").and_then(toml::Value::as_str).map(split_authors).unwrap_or_default();
    let Some(mods) = doc.get("mods").and_then(toml::Value::as_array) else { return Vec::new() };
    mods.iter()
        .filter_map(|m| {
            let s = |k: &str| m.get(k).and_then(toml::Value::as_str).map(str::to_owned).filter(|s| !s.is_empty());
            let authors = match m.get("authors") {
                Some(toml::Value::String(a)) => split_authors(a),
                Some(toml::Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect(),
                _ => top_authors.clone(),
            };
            Some(ModMetadata {
                format: Some(format),
                id: s("modId")?,
                name: s("displayName"),
                version: s("version"),
                authors,
                description: s("description").map(|d| d.trim().to_owned()),
                icon: s("logoFile").or_else(|| top_logo.clone()),
            })
        })
        .collect()
}

fn parse_mcmod_info(text: &str) -> Vec<ModMetadata> {
    let Some(v) = parse_json_lenient(text) else { return Vec::new() };
    let list = match &v {
        Value::Array(a) => a.clone(),
        Value::Object(o) => o.get("modList").and_then(Value::as_array).cloned().unwrap_or_default(),
        _ => Vec::new(),
    };
    list.iter()
        .filter_map(|m| {
            let authors = {
                let a = person_list(m.get("authorList"));
                if a.is_empty() { person_list(m.get("authors")) } else { a }
            };
            Some(ModMetadata {
                format: Some(ModFormat::McModInfo),
                id: str_field(m, "modid")?,
                name: str_field(m, "name"),
                version: str_field(m, "version"),
                authors,
                description: str_field(m, "description"),
                icon: str_field(m, "logoFile"),
            })
        })
        .collect()
}

fn manifest_attr(mf: &str, key: &str) -> Option<String> {
    mf.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == key).then(|| v.trim().to_owned()).filter(|v| !v.is_empty())
    })
}

/// Strict JSON; on failure, fixes common `mcmod.info`/`fabric.mod.json` defects: raw newlines/tabs
/// inside strings and trailing commas before `]`/`}`.
pub(crate) fn parse_json_lenient(text: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str(text) {
        return Some(v);
    }
    serde_json::from_str(&sanitize_json(text)).ok()
}

fn sanitize_json(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut in_str = false;
    let mut escaped = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            match c {
                _ if escaped => {
                    escaped = false;
                    out.push(c);
                }
                '\\' => {
                    escaped = true;
                    out.push(c);
                }
                '"' => {
                    in_str = false;
                    out.push(c);
                }
                '\n' => out.push_str("\\n"),
                '\r' => {}
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => {}
                c => out.push(c),
            }
        } else {
            match c {
                '"' => {
                    in_str = true;
                    out.push(c);
                }
                ',' => {
                    let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
                    if !matches!(next, Some(']') | Some('}')) {
                        out.push(c);
                    }
                }
                c => out.push(c),
            }
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_jar(path: &Path, files: &[(&str, &str)]) {
        let f = std::fs::File::create(path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in files {
            z.start_file(*name, opts).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn reads_all_formats() {
        let d = tempfile::tempdir().unwrap();
        let jar = d.path().join("multi.jar");
        make_jar(
            &jar,
            &[
                (
                    "fabric.mod.json",
                    r#"{"schemaVersion":1,"id":"sodium","version":"0.6.0","name":"Sodium","description":"Fast","authors":["JellySquid",{"name":"IMS"}],"icon":{"16":"s16.png","128":"assets/sodium/icon.png"}}"#,
                ),
                (
                    "quilt.mod.json",
                    r#"{"quilt_loader":{"id":"qmod","version":"1.0","metadata":{"name":"Q Mod","contributors":{"Alice":"Owner"},"icon":"q.png"}}}"#,
                ),
                (
                    "META-INF/mods.toml",
                    "modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\nlogoFile=\"logo.png\"\n[[mods]]\nmodId=\"create\"\nversion=\"${file.jarVersion}\"\ndisplayName=\"Create\"\nauthors=\"simibubi, Others\"\ndescription='''\nContraption\n'''\n",
                ),
                ("META-INF/MANIFEST.MF", "Manifest-Version: 1.0\r\nImplementation-Version: 0.5.1.f\r\n"),
                (
                    "META-INF/neoforge.mods.toml",
                    "[[mods]]\nmodId=\"neo\"\nversion=\"2.0\"\ndisplayName=\"Neo\"\n",
                ),
                (
                    "mcmod.info",
                    "[\n{\n \"modid\": \"oldmod\",\n \"name\": \"Old Mod\",\n \"description\": \"line 1\nline 2\",\n \"version\": \"1.7.10-1\",\n \"authorList\": [\"Bob\",],\n \"logoFile\": \"logo.png\",\n}\n]",
                ),
            ],
        );
        let all = read_mod_metadata(&jar).unwrap();
        assert_eq!(all.len(), 5);
        let fabric = &all[0];
        assert_eq!(fabric.id, "sodium");
        assert_eq!(fabric.authors, vec!["JellySquid", "IMS"]);
        assert_eq!(fabric.icon.as_deref(), Some("assets/sodium/icon.png"));
        assert_eq!(all[1].authors, vec!["Alice"]);
        assert_eq!(all[2].format, Some(ModFormat::NeoForgeModsToml));
        let create = &all[3];
        assert_eq!(create.version.as_deref(), Some("0.5.1.f"));
        assert_eq!(create.authors, vec!["simibubi", "Others"]);
        assert_eq!(create.icon.as_deref(), Some("logo.png"));
        assert_eq!(create.description.as_deref(), Some("Contraption"));
        let old = &all[4];
        assert_eq!(old.id, "oldmod");
        assert_eq!(old.description.as_deref(), Some("line 1\nline 2"));
        assert_eq!(old.authors, vec!["Bob"]);
    }

    #[test]
    fn mcmod_modlist_v2() {
        let v = parse_mcmod_info(r#"{"modListVersion":2,"modList":[{"modid":"x","name":"X"}]}"#);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name.as_deref(), Some("X"));
    }

    #[test]
    fn oversized_metadata_rejected() {
        let d = tempfile::tempdir().unwrap();
        let jar = d.path().join("bomb.jar");
        let big = format!("{{\"id\":\"x\",\"pad\":\"{}\"}}", "a".repeat(4096));
        make_jar(&jar, &[("fabric.mod.json", &big)]);
        let r = read_mod_metadata_with(&jar, MetadataLimits { max_entries: 10, max_file_bytes: 1024 });
        assert!(matches!(r, Err(InstanceError::LimitExceeded(_))));
    }

    #[test]
    fn not_a_zip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.jar");
        std::fs::write(&p, b"nope").unwrap();
        assert!(matches!(read_mod_metadata(&p), Err(InstanceError::Zip { .. })));
    }
}
