//! Modpack update detection (library card badge, instance page "Update" button).
//!
//! The [`PackUpdates`] entity (in the [`PackUpdatesModel`] global) knows, per instance, the newest
//! version of its modpack allowed by the instance's channel (`.hermes/pack.json`, releases only by
//! default). Checks run a few seconds after startup, then every [`CHECK_INTERVAL`], and on demand.
//!
//! Requests are kept low: one batched project lookup per platform (`GET /v2/projects?ids=`,
//! `POST /v1/mods`) tells which projects changed since their version list was last fetched; only
//! those lists are fetched again (one request per changed pack, sequentially). Offline or disabled
//! platforms (CurseForge without a key) simply produce no result.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};
use hermes_core::instance::SourceSpec;
use hermes_instance::modpack::PackChannel;
use hermes_platforms::{Platform, ProjectVersion, ReleaseChannel};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::pack_apply::{Clients, load_state, platform_of};
use super::{AppModels, Services};

const FIRST_CHECK_DELAY: Duration = Duration::from_secs(10);
pub const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// Longest changelog kept (characters).
const MAX_CHANGELOG: usize = 20_000;

/// `true` when `channel` offers versions of release type `rc`.
pub fn channel_allows(channel: PackChannel, rc: ReleaseChannel) -> bool {
    match channel {
        PackChannel::Release => rc == ReleaseChannel::Release,
        PackChannel::Beta => rc != ReleaseChannel::Alpha,
        PackChannel::Alpha => true,
    }
}

fn parse_date(s: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(s, &Rfc3339).ok()
}

/// Newest-first order by publication date (unparsable dates last, by string).
fn newest_first(a: &ProjectVersion, b: &ProjectVersion) -> std::cmp::Ordering {
    match (parse_date(&a.date), parse_date(&b.date)) {
        (Some(x), Some(y)) => y.cmp(&x),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => b.date.cmp(&a.date),
    }
}

/// Orders by publication date, newest first.
pub fn sort_newest_first(v: &mut [ProjectVersion]) {
    v.sort_by(newest_first);
}

fn newer(a: &ProjectVersion, b: &ProjectVersion) -> bool {
    newest_first(a, b) == std::cmp::Ordering::Less
}

/// Versions published after the installed one that the channel allows, newest first. When the
/// installed version is not in the list (deleted on the platform), every allowed version counts.
pub fn newer_versions<'a>(
    versions: &'a [ProjectVersion],
    current: Option<&str>,
    channel: PackChannel,
) -> Vec<&'a ProjectVersion> {
    let cur = current.and_then(|id| versions.iter().find(|v| v.id == id));
    let mut out: Vec<&ProjectVersion> = versions
        .iter()
        .filter(|v| channel_allows(channel, v.channel))
        .filter(|v| Some(v.id.as_str()) != current)
        .filter(|v| cur.is_none_or(|c| newer(v, c)))
        .collect();
    out.sort_by(|a, b| newest_first(a, b));
    out
}

/// The update to offer, if any. Packs whose installed version is unknown get none. Packs that
/// publish parallel lines per Minecraft version (e.g. 6.x for 1.21.1, 14.x for newer releases)
/// keep the instance on its game version: the newest newer version supporting the installed
/// version's game versions wins; only when there is none is a newer line offered.
pub fn pick_update<'a>(
    versions: &'a [ProjectVersion],
    current: Option<&str>,
    channel: PackChannel,
) -> Option<&'a ProjectVersion> {
    let id = current?;
    let newer = newer_versions(versions, current, channel);
    let games = versions.iter().find(|v| v.id == id).map(|v| v.game_versions.as_slice()).unwrap_or_default();
    newer
        .iter()
        .find(|v| !games.is_empty() && v.game_versions.iter().any(|g| games.contains(g)))
        .or_else(|| newer.first())
        .copied()
}

/// Versions offered by the dialog's picker (update, downgrade or switch): those the channel allows,
/// plus the installed one, newest first.
pub fn selectable_versions<'a>(
    versions: &'a [ProjectVersion],
    current: Option<&str>,
    channel: PackChannel,
) -> Vec<&'a ProjectVersion> {
    versions.iter().filter(|v| channel_allows(channel, v.channel) || Some(v.id.as_str()) == current).collect()
}

/// Changelog as plain text: HTML (CurseForge) is reduced to its text, markdown is kept as is.
pub fn plain_changelog(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_CHANGELOG));
    if raw.contains('<') && raw.contains('>') {
        let mut rest = raw;
        while let Some(start) = rest.find('<') {
            out.push_str(&rest[..start]);
            let Some(end) = rest[start..].find('>') else {
                rest = "";
                break;
            };
            let tag = rest[start + 1..start + end].trim().to_ascii_lowercase();
            let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
            match name {
                "br" | "p" | "div" | "h1" | "h2" | "h3" | "h4" | "tr" | "ul" | "ol" => out.push('\n'),
                "li" if !tag.starts_with('/') => out.push_str("\n• "),
                _ => {}
            }
            rest = &rest[start + end + 1..];
        }
        out.push_str(rest);
        for (from, to) in
            [("&nbsp;", " "), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&amp;", "&")]
        {
            out = out.replace(from, to);
        }
    } else {
        out.push_str(raw);
    }
    let mut lines: Vec<&str> = Vec::new();
    for l in out.lines().map(str::trim_end) {
        if !(l.trim().is_empty() && lines.last().is_none_or(|p| p.trim().is_empty())) {
            lines.push(l);
        }
    }
    let mut text = lines.join("\n").trim().to_owned();
    if text.chars().count() > MAX_CHANGELOG {
        text = text.chars().take(MAX_CHANGELOG).collect::<String>() + "…";
    }
    text
}

/// An available update.
#[derive(Debug, Clone, PartialEq)]
pub struct PackUpdateInfo {
    /// Installed version label (`None` = unknown).
    pub current: Option<String>,
    pub latest: ProjectVersion,
}

impl PackUpdateInfo {
    /// Label of the new version (`2.14`).
    pub fn label(&self) -> String {
        version_label(&self.latest)
    }
}

/// Display label of a version: its number, else its name.
pub fn version_label(v: &ProjectVersion) -> String {
    if v.version_number.trim().is_empty() { v.name.clone() } else { v.version_number.clone() }
}

/// A modpack instance to check.
#[derive(Debug, Clone, PartialEq)]
pub struct PackRef {
    pub instance: String,
    pub platform: Platform,
    pub project: String,
    pub version: Option<String>,
    pub version_name: Option<String>,
    pub channel: PackChannel,
}

/// The pack of an instance, when it can be checked (Modrinth/CurseForge with a project id).
pub fn pack_ref(instance: &str, dir: &std::path::Path, source: Option<&SourceSpec>) -> Option<PackRef> {
    let state = load_state(dir, source)?;
    let platform = platform_of(state.platform)?;
    Some(PackRef {
        instance: instance.to_owned(),
        platform,
        project: state.project_id.filter(|p| !p.is_empty())?,
        version: state.version_id,
        version_name: state.version_name,
        channel: state.channel,
    })
}

#[derive(Debug, Clone, Default)]
struct Cached {
    updated: Option<String>,
    versions: Arc<Vec<ProjectVersion>>,
}

/// Version lists by `(platform, project)`, with the project's "updated" date when fetched.
#[derive(Debug, Default)]
pub struct VersionCache(HashMap<(Platform, String), Cached>);

impl VersionCache {
    pub fn get(&self, platform: Platform, project: &str) -> Option<Arc<Vec<ProjectVersion>>> {
        self.0.get(&(platform, project.to_owned())).map(|c| c.versions.clone())
    }
}

async fn updated_dates(
    clients: &Clients,
    platform: Platform,
    ids: &[String],
) -> Option<HashMap<String, Option<String>>> {
    let res = match platform {
        Platform::Modrinth => clients.modrinth.projects(ids).await,
        Platform::CurseForge if clients.curseforge.is_enabled() => {
            let nums: Vec<u64> = ids.iter().filter_map(|i| i.parse().ok()).collect();
            clients.curseforge.projects(&nums).await.map(|v| v.into_iter().map(|p| p.details).collect())
        }
        _ => return None,
    };
    match res {
        Ok(ps) => Some(ps.into_iter().map(|p| (p.id, p.date_updated)).collect()),
        Err(e) => {
            tracing::debug!("modpack update check ({platform:?}) skipped: {e}");
            None
        }
    }
}

/// Checks `packs`; returns `instance → update` for every pack that could be checked.
pub async fn check_packs(
    clients: &Clients,
    packs: &[PackRef],
    cache: &Mutex<VersionCache>,
) -> HashMap<String, Option<PackUpdateInfo>> {
    let mut out = HashMap::new();
    for platform in [Platform::Modrinth, Platform::CurseForge] {
        let mut ids: Vec<String> = packs.iter().filter(|p| p.platform == platform).map(|p| p.project.clone()).collect();
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            continue;
        }
        let Some(dates) = updated_dates(clients, platform, &ids).await else { continue };
        for id in &ids {
            let fresh = dates.get(id).cloned().flatten();
            let reuse = cache
                .lock()
                .ok()
                .and_then(|c| c.0.get(&(platform, id.clone())).cloned())
                .filter(|c| c.updated.is_some() && c.updated == fresh);
            if reuse.is_some() {
                continue;
            }
            match clients.versions(platform, id).await {
                Ok(v) => {
                    if let Ok(mut c) = cache.lock() {
                        c.0.insert((platform, id.clone()), Cached { updated: fresh, versions: Arc::new(v) });
                    }
                }
                Err(e) => tracing::debug!("versions of modpack {id} unavailable: {e}"),
            }
        }
        for p in packs.iter().filter(|p| p.platform == platform) {
            let Some(versions) = cache.lock().ok().and_then(|c| c.get(platform, &p.project)) else { continue };
            let current = p.version.as_deref();
            let label = p
                .version_name
                .clone()
                .or_else(|| current.and_then(|id| versions.iter().find(|v| v.id == id)).map(version_label));
            let info = pick_update(&versions, current, p.channel)
                .map(|v| PackUpdateInfo { current: label, latest: v.clone() });
            out.insert(p.instance.clone(), info);
        }
    }
    out
}

pub struct PackUpdates {
    updates: HashMap<String, PackUpdateInfo>,
    pub checking: bool,
    pub last_checked: Option<OffsetDateTime>,
    pub cache: Arc<Mutex<VersionCache>>,
    mock: bool,
    background: Option<Task<()>>,
    work: Option<Task<()>>,
}

/// GPUI global holding the [`PackUpdates`] entity.
pub struct PackUpdatesModel(pub Entity<PackUpdates>);

impl Global for PackUpdatesModel {}

/// Creates the model and schedules the automatic checks. Requires [`AppModels`].
pub fn init(cx: &mut App) {
    let entity = cx.new(PackUpdates::new);
    cx.set_global(PackUpdatesModel(entity.clone()));
    entity.update(cx, |u, cx| u.start(cx));
}

/// The [`PackUpdates`] entity (`None` before [`init`]).
pub fn model(cx: &App) -> Option<Entity<PackUpdates>> {
    cx.try_global::<PackUpdatesModel>().map(|m| m.0.clone())
}

/// The update available for an instance.
pub fn update_for(id: &str, cx: &App) -> Option<PackUpdateInfo> {
    model(cx).and_then(|m| m.read(cx).get(id).cloned())
}

impl PackUpdates {
    fn new(cx: &mut Context<Self>) -> Self {
        let mock = Services::get(cx).mock;
        let mut updates = HashMap::new();
        if mock {
            updates.insert("atm10".to_owned(), crate::mock::pack_update());
        }
        Self {
            updates,
            checking: false,
            last_checked: None,
            cache: Arc::new(Mutex::new(VersionCache::default())),
            mock,
            background: None,
            work: None,
        }
    }

    pub fn get(&self, id: &str) -> Option<&PackUpdateInfo> {
        self.updates.get(id)
    }

    /// Forgets the update of an instance (after updating it, or when it is deleted).
    pub fn clear(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.updates.remove(id).is_some() {
            cx.notify();
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.mock {
            return;
        }
        self.background = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK_DELAY).await;
            loop {
                if this.update(cx, |u, cx| u.check(None, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(CHECK_INTERVAL).await;
            }
        }));
    }

    /// Checks every modpack instance (`only` = one instance, on demand).
    pub fn check(&mut self, only: Option<&str>, cx: &mut Context<Self>) {
        if self.mock || self.checking {
            return;
        }
        let models = AppModels::get(cx);
        let list = models.instances.read(cx);
        let candidates: Vec<(String, PathBuf, Option<SourceSpec>)> = list
            .instances
            .iter()
            .filter(|i| only.is_none_or(|o| o == i.id))
            .filter_map(|i| Some((i.id.clone(), i.dir.clone()?, i.config.as_ref().and_then(|c| c.source.clone()))))
            .collect();
        if candidates.is_empty() {
            return;
        }
        let clients = Clients::new(Services::get(cx).http.clone());
        let cache = self.cache.clone();
        self.checking = true;
        cx.notify();
        let task = crate::rt::spawn(cx, async move {
            let packs: Vec<PackRef> =
                candidates.iter().filter_map(|(id, dir, src)| pack_ref(id, dir, src.as_ref())).collect();
            check_packs(&clients, &packs, &cache).await
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or_default();
            let _ = this.update(cx, |u, cx| {
                for (id, info) in result {
                    match info {
                        Some(i) => u.updates.insert(id, i),
                        None => u.updates.remove(&id),
                    };
                }
                u.checking = false;
                u.last_checked = Some(OffsetDateTime::now_utc());
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(id: &str, date: &str, ch: ReleaseChannel) -> ProjectVersion {
        ProjectVersion {
            platform: Platform::Modrinth,
            id: id.into(),
            project_id: "P".into(),
            name: format!("Pack {id}"),
            version_number: id.into(),
            channel: ch,
            game_versions: vec!["1.21.1".into()],
            loaders: vec!["fabric".into()],
            date: date.into(),
            files: Vec::new(),
            dependencies: Vec::new(),
            changelog: None,
        }
    }

    fn versions() -> Vec<ProjectVersion> {
        use ReleaseChannel::*;
        vec![
            v("1.0", "2026-01-01T00:00:00Z", Release),
            v("1.1-beta", "2026-02-01T00:00:00.123456Z", Beta),
            v("1.1", "2026-03-01T00:00:00Z", Release),
            v("1.2-alpha", "2026-04-01T10:00:00.5Z", Alpha),
            v("0.9", "2025-12-01T00:00:00Z", Release),
        ]
    }

    #[test]
    fn channel_filtering() {
        use ReleaseChannel::*;
        assert!(channel_allows(PackChannel::Release, Release));
        assert!(!channel_allows(PackChannel::Release, Beta));
        assert!(channel_allows(PackChannel::Beta, Beta) && !channel_allows(PackChannel::Beta, Alpha));
        assert!(channel_allows(PackChannel::Alpha, Alpha));
    }

    #[test]
    fn newer_versions_respect_date_and_channel() {
        let vs = versions();
        let ids = |c| newer_versions(&vs, Some("1.0"), c).iter().map(|v| v.id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids(PackChannel::Release), vec!["1.1"]);
        assert_eq!(ids(PackChannel::Beta), vec!["1.1", "1.1-beta"]);
        assert_eq!(ids(PackChannel::Alpha), vec!["1.2-alpha", "1.1", "1.1-beta"]);
        assert_eq!(pick_update(&vs, Some("1.0"), PackChannel::Release).map(|v| v.id.as_str()), Some("1.1"));
        assert_eq!(pick_update(&vs, Some("1.1"), PackChannel::Release), None, "up to date");
        assert_eq!(pick_update(&vs, Some("1.1"), PackChannel::Alpha).map(|v| v.id.as_str()), Some("1.2-alpha"));
        // Installed version gone from the platform: the newest allowed one is offered.
        assert_eq!(pick_update(&vs, Some("deleted"), PackChannel::Release).map(|v| v.id.as_str()), Some("1.1"));
        assert_eq!(pick_update(&vs, None, PackChannel::Release), None, "unknown installed version");
        // Downgrade/switch list: allowed versions plus the installed beta.
        let sel: Vec<&str> =
            selectable_versions(&vs, Some("1.1-beta"), PackChannel::Release).iter().map(|v| v.id.as_str()).collect();
        assert_eq!(sel, vec!["1.0", "1.1-beta", "1.1", "0.9"]);
        let mut sorted = vs.clone();
        sort_newest_first(&mut sorted);
        assert_eq!(
            sorted.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(),
            vec!["1.2-alpha", "1.1", "1.1-beta", "1.0", "0.9"]
        );
    }

    #[test]
    fn same_game_version_line_is_preferred() {
        let mut vs = vec![
            v("14.1.2", "2026-12-01T00:00:00Z", ReleaseChannel::Release),
            v("6.5.0", "2026-11-01T00:00:00Z", ReleaseChannel::Release),
            v("6.3.4", "2026-09-01T00:00:00Z", ReleaseChannel::Release),
        ];
        vs[0].game_versions = vec!["1.21.10".into()];
        assert_eq!(pick_update(&vs, Some("6.3.4"), PackChannel::Release).map(|v| v.id.as_str()), Some("6.5.0"));
        // Up to date on its line: the newer line is offered.
        assert_eq!(pick_update(&vs, Some("6.5.0"), PackChannel::Release).map(|v| v.id.as_str()), Some("14.1.2"));
    }

    #[test]
    fn changelog_html_becomes_text() {
        let html = "<h2>2.14</h2><ul><li>Updated <b>Create</b> to 6.0</li><li>Fixed &amp; tuned</li></ul><p></p><p>Bye&nbsp;now</p>";
        assert_eq!(plain_changelog(html), "2.14\n\n• Updated Create to 6.0\n• Fixed & tuned\n\nBye now");
        assert_eq!(plain_changelog("## Changes\n- a < b\n\n\n- c"), "## Changes\n- a < b\n\n- c");
        let long = "x".repeat(MAX_CHANGELOG + 10);
        assert_eq!(plain_changelog(&long).chars().count(), MAX_CHANGELOG + 1);
    }

    // --- Fake Modrinth and CurseForge servers ----------------------------------------------------

    fn clients(server: &wiremock::MockServer) -> Clients {
        let http = hermes_net::HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        let cfg = hermes_platforms::curseforge::CurseForgeConfig {
            base_url: server.uri(),
            ..hermes_platforms::curseforge::CurseForgeConfig::with_key("test-key")
        };
        Clients {
            modrinth: hermes_platforms::modrinth::ModrinthClient::with_base_url(
                http.clone(),
                format!("{}/v2", server.uri()),
            ),
            curseforge: hermes_platforms::curseforge::CurseForgeClient::new(http.clone(), cfg),
            http,
        }
    }

    fn json(body: serde_json::Value) -> wiremock::ResponseTemplate {
        wiremock::ResponseTemplate::new(200).set_body_json(body)
    }

    fn mr_version(id: &str, number: &str, kind: &str, date: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "project_id": "tinypack", "name": format!("Tiny {number}"), "version_number": number,
            "version_type": kind, "date_published": date, "game_versions": ["1.21.1"], "loaders": ["fabric"],
            "changelog": format!("Changes in {number}"), "files": []
        })
    }

    fn cf_file(id: u64, name: &str, release_type: u32, date: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "modId": 925200, "displayName": name, "fileName": format!("{name}.zip"),
            "releaseType": release_type, "fileDate": date, "hashes": [], "gameVersions": ["1.21.1", "NeoForge"],
            "downloadUrl": format!("https://edge.forgecdn.net/files/{id}/{name}.zip")
        })
    }

    #[tokio::test]
    async fn checks_modrinth_and_curseforge_packs_in_batches() {
        use wiremock::matchers::{header, method, path, query_param};
        use wiremock::{Mock, MockServer};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v2/projects"))
            .and(query_param("ids", r#"["tinypack"]"#))
            .respond_with(json(serde_json::json!([{"id": "tinypack", "updated": "2026-12-01T00:00:00Z"}])))
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v2/project/tinypack/version"))
            .respond_with(json(serde_json::json!([
                mr_version("v3b", "3.0-beta", "beta", "2026-12-01T00:00:00Z"),
                mr_version("v2", "2.0", "release", "2026-11-01T00:00:00Z"),
                mr_version("v1", "1.0", "release", "2026-10-01T00:00:00Z"),
            ])))
            // Second check: the project did not change, the cached list is reused.
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .and(header("x-api-key", "test-key"))
            .respond_with(json(
                serde_json::json!({"data": [{"id": 925200, "name": "ATM10", "dateModified": "2026-12-02T00:00:00Z"}]}),
            ))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925200/files"))
            .respond_with(json(serde_json::json!({
                "data": [
                    cf_file(6400003, "ATM10-2.15-beta", 2, "2026-12-05T18:20:00Z"),
                    cf_file(6400002, "ATM10-2.14", 1, "2026-11-28T12:00:00Z"),
                    cf_file(6400001, "ATM10-2.13", 1, "2026-11-02T09:30:00Z"),
                ],
                "pagination": {"index": 0, "pageSize": 50, "resultCount": 3, "totalCount": 3}
            })))
            .mount(&server)
            .await;
        let c = clients(&server);
        let cache = Mutex::new(VersionCache::default());
        let packs = vec![
            PackRef {
                instance: "tiny".into(),
                platform: Platform::Modrinth,
                project: "tinypack".into(),
                version: Some("v1".into()),
                version_name: None,
                channel: PackChannel::Release,
            },
            PackRef {
                instance: "tiny-beta".into(),
                platform: Platform::Modrinth,
                project: "tinypack".into(),
                version: Some("v2".into()),
                version_name: Some("2.0".into()),
                channel: PackChannel::Beta,
            },
            PackRef {
                instance: "atm".into(),
                platform: Platform::CurseForge,
                project: "925200".into(),
                version: Some("6400001".into()),
                version_name: Some("2.13".into()),
                channel: PackChannel::Release,
            },
            PackRef {
                instance: "atm-latest".into(),
                platform: Platform::CurseForge,
                project: "925200".into(),
                version: Some("6400002".into()),
                version_name: None,
                channel: PackChannel::Release,
            },
        ];
        let r = check_packs(&c, &packs, &cache).await;
        let tiny = r["tiny"].clone().unwrap();
        assert_eq!((tiny.current.as_deref(), tiny.label().as_str()), (Some("1.0"), "2.0"));
        assert_eq!(tiny.latest.changelog.as_deref(), Some("Changes in 2.0"));
        assert_eq!(r["tiny-beta"].as_ref().unwrap().label(), "3.0-beta", "beta channel");
        let atm = r["atm"].clone().unwrap();
        assert_eq!((atm.current.as_deref(), atm.latest.id.as_str()), (Some("2.13"), "6400002"));
        assert_eq!(r["atm-latest"], None, "up to date: the beta is not offered on the release channel");
        // Again: only the batched project lookups, the version lists come from the cache.
        let again = check_packs(&c, &packs[..2], &cache).await;
        assert_eq!(again["tiny"].as_ref().unwrap().label(), "2.0");
    }

    #[tokio::test]
    async fn offline_or_disabled_platforms_give_no_result() {
        let server = wiremock::MockServer::start().await;
        let mut c = clients(&server);
        c.curseforge = hermes_platforms::curseforge::CurseForgeClient::new(
            c.http.clone(),
            hermes_platforms::curseforge::CurseForgeConfig::default(),
        );
        let packs = vec![
            PackRef {
                instance: "a".into(),
                platform: Platform::Modrinth,
                project: "x".into(),
                version: Some("1".into()),
                version_name: None,
                channel: PackChannel::Release,
            },
            PackRef {
                instance: "b".into(),
                platform: Platform::CurseForge,
                project: "1".into(),
                version: Some("1".into()),
                version_name: None,
                channel: PackChannel::Release,
            },
        ];
        // No mocks mounted: the fake server answers 404 to everything.
        let r = check_packs(&c, &packs, &Mutex::new(VersionCache::default())).await;
        assert!(r.is_empty());
    }
}
