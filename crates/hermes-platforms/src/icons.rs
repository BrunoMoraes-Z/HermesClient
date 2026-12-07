//! Project icon URLs per platform, for the instance icon picker (`docs/04-java-and-instances.md` §5.4).
//!
//! Sources: Modrinth `icon_url`; CurseForge `logo.thumbnailUrl` (falls back to `logo.url`);
//! Technic `icon` then `logo`; FTB `square` art then `logo`. The image itself is untrusted: the
//! caller downloads it with size limits and re-encodes it (that lives outside this crate).

use serde::{Deserialize, Serialize};

use crate::ftb::FtbModpack;
use crate::model::{Platform, ProjectDetails, SearchHit};
use crate::technic::TechnicModpack;

/// Remote icon of a project plus its key in the local icon library (`<data>/icons/packs/`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IconRef {
    pub platform: Platform,
    pub project_id: String,
    pub url: String,
}

impl IconRef {
    fn new(platform: Platform, project_id: &str, url: Option<&str>) -> Option<Self> {
        let url = url.filter(|u| u.starts_with("https://"))?;
        Some(Self { platform, project_id: project_id.to_owned(), url: url.to_owned() })
    }

    /// File name in `icons/packs/`: `<platform>-<projectId>.png` (id restricted to `[A-Za-z0-9_-]`).
    pub fn file_name(&self) -> String {
        let id: String = self
            .project_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .take(64)
            .collect();
        format!("{}-{id}.png", self.platform.slug())
    }

    /// Key stored in `instance.toml` (`icon = "packs/modrinth-5FFgwNNP"`).
    pub fn library_key(&self) -> String {
        let name = self.file_name();
        format!("packs/{}", name.trim_end_matches(".png"))
    }
}

pub fn project_icon(p: &ProjectDetails) -> Option<IconRef> {
    IconRef::new(p.platform, &p.id, p.icon_url.as_deref())
}

pub fn search_hit_icon(h: &SearchHit) -> Option<IconRef> {
    IconRef::new(h.platform, &h.id, h.icon_url.as_deref())
}

pub fn technic_icon(p: &TechnicModpack) -> Option<IconRef> {
    IconRef::new(Platform::Technic, &p.id, p.icon_url())
}

pub fn ftb_icon(p: &FtbModpack) -> Option<IconRef> {
    IconRef::new(Platform::Ftb, &p.id.to_string(), p.icon_url())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_sanitized() {
        let i = IconRef { platform: Platform::Modrinth, project_id: "5FFgwNNP".into(), url: "https://x".into() };
        assert_eq!(i.library_key(), "packs/modrinth-5FFgwNNP");
        let i = IconRef { platform: Platform::CurseForge, project_id: "../../x".into(), url: "https://x".into() };
        assert_eq!(i.file_name(), "curseforge-______x.png");
    }
}
