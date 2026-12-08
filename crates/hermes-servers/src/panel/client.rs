use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hermes_core::SecretString;
use hermes_net::HttpClient;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use url::Url;

use super::console::{self, ConsoleConfig, ConsoleHandle};
use super::models::{
    Account, Allocation, Backup, BackupRequest, Database, FileObject, Item, List, ListMeta, Page, PowerSignal,
    ResourceUsage, Schedule, Server, ServerId, SignedUrl, SignedUrlRaw, Startup, StartupMeta, StartupVariable,
    WebsocketCredentials, WebsocketRaw, validate_id,
};
use super::transport::{check_transport, parse_remote_url};
use super::{PanelError, RemotePath, validate_file_name};

/// Limits and policies of a [`PanelClient`].
#[derive(Debug, Clone)]
pub struct PanelConfig {
    /// Allow `http://`/`ws://` when the host is loopback (local development panels).
    pub allow_insecure_localhost: bool,
    /// Retries after HTTP 429 (and, for GETs, after 502/503/504 or a connection failure).
    pub max_retries: u32,
    /// A `Retry-After` longer than this is not waited for: [`PanelError::RateLimited`] instead.
    pub max_retry_wait: Duration,
    /// First backoff delay when the server gives no `Retry-After`.
    pub base_retry_delay: Duration,
    pub max_json_bytes: u64,
    /// `files/contents` (text editor).
    pub max_file_read_bytes: u64,
    /// `files/write` (text editor).
    pub max_file_write_bytes: u64,
    /// Signed-URL downloads (files, backups).
    pub max_download_bytes: u64,
    pub max_upload_bytes: u64,
    /// Safety cap for [`PanelClient::list_all_servers`].
    pub max_pages: u32,
    pub per_page: u32,
    pub console: ConsoleConfig,
}

impl Default for PanelConfig {
    fn default() -> Self {
        Self {
            allow_insecure_localhost: false,
            max_retries: 3,
            max_retry_wait: Duration::from_secs(30),
            base_retry_delay: Duration::from_millis(500),
            max_json_bytes: 8 * 1024 * 1024,
            max_file_read_bytes: 10 * 1024 * 1024,
            max_file_write_bytes: 10 * 1024 * 1024,
            max_download_bytes: 8 * 1024 * 1024 * 1024,
            max_upload_bytes: 1024 * 1024 * 1024,
            max_pages: 100,
            per_page: 50,
            console: ConsoleConfig::default(),
        }
    }
}

/// Client API of one panel with one API key. Cheap to clone.
#[derive(Clone)]
pub struct PanelClient {
    inner: Arc<Inner>,
}

struct Inner {
    http: HttpClient,
    panel: Url,
    /// `<panel>/api/client` (no trailing slash).
    api: String,
    key: SecretString,
    cfg: PanelConfig,
}

impl std::fmt::Debug for PanelClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PanelClient").field("panel", &self.inner.panel.as_str()).finish_non_exhaustive()
    }
}

/// Validates and normalizes a panel URL typed by the user: adds `https://` when there is no
/// scheme, rejects credentials/query/fragment, applies the TLS policy, drops a pasted
/// `/api/client` suffix and ends the path with `/`.
/// Largest `server-icon.png` accepted by [`PanelClient::server_icon`].
pub const SERVER_ICON_MAX_BYTES: usize = 256 * 1024;

/// `(width, height)` from a PNG's `IHDR` (signature checked); `None` for anything else.
pub fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 24 || bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((w, h))
}

pub fn validate_panel_url(raw: &str, allow_insecure_localhost: bool) -> Result<Url, PanelError> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 2048 {
        return Err(PanelError::InvalidUrl("empty or too long"));
    }
    let mut url = match Url::parse(raw) {
        Ok(u) => u,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            Url::parse(&format!("https://{raw}")).map_err(|_| PanelError::InvalidUrl("unparsable"))?
        }
        Err(_) => return Err(PanelError::InvalidUrl("unparsable")),
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err(PanelError::InvalidUrl("credentials in URL"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(PanelError::InvalidUrl("query or fragment in URL"));
    }
    if !matches!(url.scheme(), "http" | "https") {
        return Err(PanelError::InvalidUrl("unsupported scheme"));
    }
    check_transport(&url, allow_insecure_localhost)?;
    let mut path = url.path().trim_end_matches('/').to_owned();
    for suffix in ["/api/client", "/api"] {
        if let Some(p) = path.strip_suffix(suffix) {
            path = p.to_owned();
            break;
        }
    }
    path.push('/');
    url.set_path(&path);
    Ok(url)
}

/// Checks the shape of a client API key (without revealing it).
///
/// Pterodactyl client keys start with `ptlc_` (older ones have no prefix); application keys
/// (`ptla_`, Pelican `papp_`) are rejected because the Client API refuses them.
pub fn validate_api_key(key: &SecretString) -> Result<(), PanelError> {
    let k = key.expose().trim();
    if k.is_empty() || k.len() > 512 || !k.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(PanelError::InvalidApiKey);
    }
    if k.starts_with("ptla_") || k.starts_with("papp_") {
        return Err(PanelError::ApplicationApiKey);
    }
    Ok(())
}

enum Body {
    Empty,
    Json(serde_json::Value),
    Raw(Vec<u8>),
}

#[derive(serde::Deserialize, Default)]
struct ErrorBody {
    #[serde(default)]
    errors: Vec<ErrorItem>,
}

#[derive(serde::Deserialize, Default)]
struct ErrorItem {
    #[serde(default)]
    detail: String,
}

impl PanelClient {
    /// `panel_url` is validated with [`validate_panel_url`] and `api_key` with [`validate_api_key`].
    pub fn new(http: HttpClient, panel_url: &str, api_key: SecretString, cfg: PanelConfig) -> Result<Self, PanelError> {
        let panel = validate_panel_url(panel_url, cfg.allow_insecure_localhost)?;
        validate_api_key(&api_key)?;
        let key = SecretString::new(api_key.expose().trim());
        let api = format!("{}api/client", panel.as_str());
        Ok(Self { inner: Arc::new(Inner { http, panel, api, key, cfg }) })
    }

    pub fn panel_url(&self) -> &Url {
        &self.inner.panel
    }

    pub fn config(&self) -> &PanelConfig {
        &self.inner.cfg
    }

    /// `Origin` the node expects on the console websocket (the panel URL without path).
    pub(crate) fn origin(&self) -> String {
        self.inner.panel.origin().ascii_serialization()
    }

    // -----------------------------------------------------------------------
    // HTTP plumbing

    fn endpoint(&self, path: &str, query: &[(&str, &str)]) -> Result<Url, PanelError> {
        let raw = if path.is_empty() { self.inner.api.clone() } else { format!("{}/{path}", self.inner.api) };
        let mut url = Url::parse(&raw).map_err(|_| PanelError::InvalidUrl("endpoint"))?;
        if !query.is_empty() {
            let mut q = url.query_pairs_mut();
            for (k, v) in query {
                q.append_pair(k, v);
            }
        }
        Ok(url)
    }

    fn backoff(&self, attempt: u32) -> Duration {
        let d = self.inner.cfg.base_retry_delay.saturating_mul(2u32.saturating_pow(attempt));
        d.min(self.inner.cfg.max_retry_wait)
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Body,
    ) -> Result<reqwest::Response, PanelError> {
        let url = self.endpoint(path, query)?;
        let cfg = &self.inner.cfg;
        let idempotent = method == Method::GET;
        let mut attempt = 0u32;
        loop {
            self.inner.http.throttle(url.as_str()).await;
            let mut req = self
                .inner
                .http
                .raw()
                .request(method.clone(), url.clone())
                .bearer_auth(self.inner.key.expose())
                .header(ACCEPT, "application/json");
            req = match &body {
                Body::Empty => req,
                Body::Json(v) => req.json(v),
                Body::Raw(b) => req.header(CONTENT_TYPE, "text/plain").body(b.clone()),
            };
            let resp = match req.send().await {
                Ok(r) => r,
                Err(e) => {
                    let err = PanelError::from_reqwest(e);
                    if idempotent
                        && attempt < cfg.max_retries
                        && matches!(err, PanelError::Connect { .. } | PanelError::Timeout)
                    {
                        tokio::time::sleep(self.backoff(attempt)).await;
                        attempt += 1;
                        continue;
                    }
                    return Err(err);
                }
            };
            let status = resp.status();
            if status.is_success() {
                return Ok(resp);
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                let hinted = retry_after(resp.headers());
                let wait = hinted.unwrap_or_else(|| self.backoff(attempt));
                if attempt < cfg.max_retries && wait <= cfg.max_retry_wait {
                    tracing::debug!(?wait, attempt, "panel rate limit; retrying");
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                    continue;
                }
                return Err(PanelError::RateLimited { retry_after: hinted });
            }
            if idempotent && matches!(status.as_u16(), 502..=504) && attempt < cfg.max_retries {
                tokio::time::sleep(self.backoff(attempt)).await;
                attempt += 1;
                continue;
            }
            return Err(error_from_response(resp).await);
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T, PanelError> {
        let resp = self.send(Method::GET, path, query, Body::Empty).await?;
        self.decode(resp).await
    }

    async fn decode<T: DeserializeOwned>(&self, resp: reqwest::Response) -> Result<T, PanelError> {
        let bytes = read_limited(resp, self.inner.cfg.max_json_bytes).await?;
        serde_json::from_slice(&bytes).map_err(|e| PanelError::Decode(e.to_string()))
    }

    async fn send_empty(&self, method: Method, path: &str, body: Body) -> Result<(), PanelError> {
        self.send(method, path, &[], body).await.map(drop)
    }

    // -----------------------------------------------------------------------
    // Account and servers

    /// The key's account (cheap "test connection").
    pub async fn account(&self) -> Result<Account, PanelError> {
        Ok(self.get_json::<Item<Account>>("account", &[]).await?.attributes)
    }

    /// One page (1-based) of the servers the key can access.
    pub async fn list_servers(&self, page: u32) -> Result<Page<Server>, PanelError> {
        let page = page.max(1).to_string();
        let per_page = self.inner.cfg.per_page.clamp(1, 100).to_string();
        let list: List<Server> = self.get_json("", &[("page", &page), ("per_page", &per_page)]).await?;
        Ok(into_page(list))
    }

    /// Every page of [`PanelClient::list_servers`] (up to [`PanelConfig::max_pages`]).
    pub async fn list_all_servers(&self) -> Result<Vec<Server>, PanelError> {
        let mut out = Vec::new();
        for page in 1..=self.inner.cfg.max_pages.max(1) {
            let p = self.list_servers(page).await?;
            let more = p.has_next();
            out.extend(p.items);
            if !more {
                break;
            }
        }
        Ok(out)
    }

    pub async fn server(&self, id: &ServerId) -> Result<Server, PanelError> {
        Ok(self.get_json::<Item<Server>>(&format!("servers/{id}"), &[]).await?.attributes)
    }

    /// Live resource usage and power state.
    pub async fn resources(&self, id: &ServerId) -> Result<ResourceUsage, PanelError> {
        Ok(self.get_json::<Item<ResourceUsage>>(&format!("servers/{id}/resources"), &[]).await?.attributes)
    }

    pub async fn power(&self, id: &ServerId, signal: PowerSignal) -> Result<(), PanelError> {
        let body = Body::Json(json!({ "signal": signal.as_str() }));
        self.send_empty(Method::POST, &format!("servers/{id}/power"), body).await
    }

    /// Sends a console command. [`PanelError::ServerOffline`] when the server is not running
    /// (the panel answers HTTP 502).
    pub async fn send_command(&self, id: &ServerId, command: &str) -> Result<(), PanelError> {
        validate_command(command)?;
        let body = Body::Json(json!({ "command": command }));
        match self.send_empty(Method::POST, &format!("servers/{id}/command"), body).await {
            Err(PanelError::ServerError { status: 502 }) => Err(PanelError::ServerOffline),
            other => other,
        }
    }

    // -----------------------------------------------------------------------
    // Console

    /// Token and socket URL for the console websocket (the token lives ~10 minutes).
    pub async fn websocket_credentials(&self, id: &ServerId) -> Result<WebsocketCredentials, PanelError> {
        let raw: WebsocketRaw = self.get_json(&format!("servers/{id}/websocket"), &[]).await?;
        let socket = parse_remote_url(&raw.data.socket, self.inner.cfg.allow_insecure_localhost)?;
        if !matches!(socket.scheme(), "ws" | "wss") {
            return Err(PanelError::Decode("websocket URL is not ws/wss".into()));
        }
        Ok(WebsocketCredentials { token: raw.data.token, socket })
    }

    /// Opens the live console (logs, stats, status, commands, power) in a background task.
    /// Must be called inside a tokio runtime.
    pub async fn open_console(&self, id: &ServerId) -> Result<ConsoleHandle, PanelError> {
        console::open(self.clone(), id.clone()).await
    }

    // -----------------------------------------------------------------------
    // Files

    pub async fn list_files(&self, id: &ServerId, directory: &RemotePath) -> Result<Vec<FileObject>, PanelError> {
        let list: List<FileObject> =
            self.get_json(&format!("servers/{id}/files/list"), &[("directory", directory.as_str())]).await?;
        let mut items: Vec<FileObject> = list.data.into_iter().map(|i| i.attributes).collect();
        // Names come from the node: drop anything that could not be addressed safely.
        items.retain(|f| validate_file_name(&f.name).is_ok());
        Ok(items)
    }

    /// Raw file contents (up to [`PanelConfig::max_file_read_bytes`]).
    pub async fn read_file(&self, id: &ServerId, file: &RemotePath) -> Result<Vec<u8>, PanelError> {
        non_root(file)?;
        let path = format!("servers/{id}/files/contents");
        let resp = self.send(Method::GET, &path, &[("file", file.as_str())], Body::Empty).await?;
        read_limited(resp, self.inner.cfg.max_file_read_bytes).await
    }

    /// File contents as text (invalid UTF-8 replaced).
    pub async fn read_text_file(&self, id: &ServerId, file: &RemotePath) -> Result<String, PanelError> {
        let bytes = self.read_file(id, file).await?;
        Ok(String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
    }

    /// The server's list icon (`/server-icon.png`), when it has one. **Read-only**: Hermes
    /// never uploads icons to remote servers. `Ok(None)` when the file is missing or is not a
    /// sane PNG (signature, `IHDR` dimensions 1–512, at most [`SERVER_ICON_MAX_BYTES`]); the
    /// bytes are still untrusted image data for the UI decoder.
    pub async fn server_icon(&self, id: &ServerId) -> Result<Option<Vec<u8>>, PanelError> {
        let path = RemotePath::parse("/server-icon.png")?;
        let bytes = match self.read_file(id, &path).await {
            Ok(b) => b,
            Err(PanelError::NotFound) => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok(png_dimensions(&bytes)
            .filter(|(w, h)| (1..=512).contains(w) && (1..=512).contains(h) && bytes.len() <= SERVER_ICON_MAX_BYTES)
            .map(|_| bytes))
    }

    /// Creates or replaces a file.
    pub async fn write_file(&self, id: &ServerId, file: &RemotePath, contents: Vec<u8>) -> Result<(), PanelError> {
        non_root(file)?;
        let limit = self.inner.cfg.max_file_write_bytes;
        if contents.len() as u64 > limit {
            return Err(PanelError::TooLarge { limit });
        }
        let path = format!("servers/{id}/files/write");
        self.send(Method::POST, &path, &[("file", file.as_str())], Body::Raw(contents)).await.map(drop)
    }

    /// Renames or moves a file/folder.
    pub async fn rename(&self, id: &ServerId, from: &RemotePath, to: &RemotePath) -> Result<(), PanelError> {
        let (from, to) = (relative(from)?, relative(to)?);
        let body = json!({ "root": "/", "files": [{ "from": from, "to": to }] });
        self.send_empty(Method::PUT, &format!("servers/{id}/files/rename"), Body::Json(body)).await
    }

    /// Duplicates a file next to itself (`name copy.ext`).
    pub async fn copy_file(&self, id: &ServerId, file: &RemotePath) -> Result<(), PanelError> {
        non_root(file)?;
        let body = json!({ "location": file.as_str() });
        self.send_empty(Method::POST, &format!("servers/{id}/files/copy"), Body::Json(body)).await
    }

    /// Deletes entries `names` of `directory`.
    pub async fn delete_files(&self, id: &ServerId, directory: &RemotePath, names: &[&str]) -> Result<(), PanelError> {
        validate_names(names)?;
        let body = json!({ "root": directory.as_str(), "files": names });
        self.send_empty(Method::POST, &format!("servers/{id}/files/delete"), Body::Json(body)).await
    }

    pub async fn create_folder(&self, id: &ServerId, directory: &RemotePath, name: &str) -> Result<(), PanelError> {
        validate_file_name(name)?;
        let body = json!({ "root": directory.as_str(), "name": name });
        self.send_empty(Method::POST, &format!("servers/{id}/files/create-folder"), Body::Json(body)).await
    }

    /// Archives entries of `directory`; returns the created archive.
    pub async fn compress(
        &self,
        id: &ServerId,
        directory: &RemotePath,
        names: &[&str],
    ) -> Result<FileObject, PanelError> {
        validate_names(names)?;
        let body = json!({ "root": directory.as_str(), "files": names });
        let resp = self.send(Method::POST, &format!("servers/{id}/files/compress"), &[], Body::Json(body)).await?;
        Ok(self.decode::<Item<FileObject>>(resp).await?.attributes)
    }

    /// Extracts archive `name` of `directory` into that directory.
    pub async fn decompress(&self, id: &ServerId, directory: &RemotePath, name: &str) -> Result<(), PanelError> {
        validate_file_name(name)?;
        let body = json!({ "root": directory.as_str(), "file": name });
        self.send_empty(Method::POST, &format!("servers/{id}/files/decompress"), Body::Json(body)).await
    }

    /// Changes the permission bits (octal, e.g. `644`) of entry `name` of `directory`.
    pub async fn chmod(&self, id: &ServerId, directory: &RemotePath, name: &str, mode: &str) -> Result<(), PanelError> {
        validate_file_name(name)?;
        if !(3..=4).contains(&mode.len()) || !mode.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return Err(PanelError::InvalidPath("invalid mode"));
        }
        let body = json!({ "root": directory.as_str(), "files": [{ "file": name, "mode": mode }] });
        self.send_empty(Method::POST, &format!("servers/{id}/files/chmod"), Body::Json(body)).await
    }

    /// Signed one-time download URL for a file.
    pub async fn file_download_url(&self, id: &ServerId, file: &RemotePath) -> Result<SignedUrl, PanelError> {
        non_root(file)?;
        let item: Item<SignedUrlRaw> =
            self.get_json(&format!("servers/{id}/files/download"), &[("file", file.as_str())]).await?;
        self.signed(item.attributes.url)
    }

    /// Downloads a file to `dest` (written to `dest.part`, then renamed). Returns the size.
    /// `progress(done, total)`.
    pub async fn download_file(
        &self,
        id: &ServerId,
        file: &RemotePath,
        dest: &Path,
        progress: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<u64, PanelError> {
        let url = self.file_download_url(id, file).await?;
        self.download_signed(&url, dest, progress).await
    }

    /// Signed upload URL (valid ~15 minutes).
    pub async fn upload_url(&self, id: &ServerId) -> Result<SignedUrl, PanelError> {
        let item: Item<SignedUrlRaw> = self.get_json(&format!("servers/{id}/files/upload"), &[]).await?;
        self.signed(item.attributes.url)
    }

    /// Uploads local file `local` as `directory/name`, streaming it. `progress(sent, total)`.
    pub async fn upload_file(
        &self,
        id: &ServerId,
        directory: &RemotePath,
        name: &str,
        local: &Path,
        progress: impl Fn(u64, u64) + Send + Sync + 'static,
    ) -> Result<u64, PanelError> {
        use futures::StreamExt;
        validate_file_name(name)?;
        let io_err = |source| PanelError::Io { path: local.display().to_string(), source };
        let file = tokio::fs::File::open(local).await.map_err(io_err)?;
        let len = file.metadata().await.map_err(io_err)?.len();
        let limit = self.inner.cfg.max_upload_bytes;
        if len > limit {
            return Err(PanelError::TooLarge { limit });
        }
        let mut sent = 0u64;
        let stream = tokio_util::io::ReaderStream::new(file).inspect(move |chunk| {
            if let Ok(c) = chunk {
                sent += c.len() as u64;
                progress(sent, len);
            }
        });
        let part = reqwest::multipart::Part::stream_with_length(reqwest::Body::wrap_stream(stream), len)
            .file_name(name.to_owned());
        self.upload_part(id, directory, part).await?;
        Ok(len)
    }

    /// Uploads in-memory contents as `directory/name`.
    pub async fn upload_bytes(
        &self,
        id: &ServerId,
        directory: &RemotePath,
        name: &str,
        contents: Vec<u8>,
    ) -> Result<(), PanelError> {
        validate_file_name(name)?;
        let limit = self.inner.cfg.max_upload_bytes;
        if contents.len() as u64 > limit {
            return Err(PanelError::TooLarge { limit });
        }
        let part = reqwest::multipart::Part::bytes(contents).file_name(name.to_owned());
        self.upload_part(id, directory, part).await
    }

    async fn upload_part(
        &self,
        id: &ServerId,
        directory: &RemotePath,
        part: reqwest::multipart::Part,
    ) -> Result<(), PanelError> {
        let signed = self.upload_url(id).await?;
        let mut url = Url::parse(signed.expose()).map_err(|_| PanelError::Decode("invalid signed URL".into()))?;
        url.query_pairs_mut().append_pair("directory", directory.as_str());
        let form = reqwest::multipart::Form::new().part("files", part);
        // No API key here: the node authenticates the signed token.
        let resp = self.inner.http.raw().post(url).multipart(form).send().await.map_err(PanelError::from_reqwest)?;
        if !resp.status().is_success() {
            return Err(error_from_status(resp.status(), None));
        }
        Ok(())
    }

    fn signed(&self, raw: String) -> Result<SignedUrl, PanelError> {
        let url = parse_remote_url(&raw, self.inner.cfg.allow_insecure_localhost)?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(PanelError::Decode("signed URL is not http(s)".into()));
        }
        Ok(SignedUrl(SecretString::new(String::from(url))))
    }

    /// Streams a signed URL to `dest` (`dest.part` then rename) with the size limit.
    pub async fn download_signed(
        &self,
        url: &SignedUrl,
        dest: &Path,
        mut progress: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<u64, PanelError> {
        let limit = self.inner.cfg.max_download_bytes;
        let parsed = parse_remote_url(url.expose(), self.inner.cfg.allow_insecure_localhost)?;
        let mut resp = self.inner.http.raw().get(parsed).send().await.map_err(PanelError::from_reqwest)?;
        if !resp.status().is_success() {
            return Err(error_from_status(resp.status(), None));
        }
        let total = resp.content_length();
        if total.is_some_and(|t| t > limit) {
            return Err(PanelError::TooLarge { limit });
        }
        let part = part_path(dest);
        let io_err = |p: &Path| {
            let p = p.display().to_string();
            move |source| PanelError::Io { path: p, source }
        };
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            tokio::fs::create_dir_all(parent).await.map_err(io_err(parent))?;
        }
        let guard = PartFile(Some(part.clone()));
        let mut out = tokio::fs::File::create(&part).await.map_err(io_err(&part))?;
        let mut done = 0u64;
        progress(0, total);
        while let Some(chunk) = resp.chunk().await.map_err(PanelError::from_reqwest)? {
            done += chunk.len() as u64;
            if done > limit {
                return Err(PanelError::TooLarge { limit });
            }
            out.write_all(&chunk).await.map_err(io_err(&part))?;
            progress(done, total);
        }
        out.flush().await.map_err(io_err(&part))?;
        out.sync_all().await.map_err(io_err(&part))?;
        drop(out);
        tokio::fs::rename(&part, dest).await.map_err(io_err(dest))?;
        guard.disarm();
        Ok(done)
    }

    // -----------------------------------------------------------------------
    // Backups

    pub async fn list_backups(&self, id: &ServerId, page: u32) -> Result<Page<Backup>, PanelError> {
        let page = page.max(1).to_string();
        let list: List<Backup> = self.get_json(&format!("servers/{id}/backups"), &[("page", &page)]).await?;
        Ok(into_page(list))
    }

    pub async fn create_backup(&self, id: &ServerId, req: &BackupRequest) -> Result<Backup, PanelError> {
        let body = serde_json::to_value(req).map_err(|e| PanelError::Decode(e.to_string()))?;
        let resp = self.send(Method::POST, &format!("servers/{id}/backups"), &[], Body::Json(body)).await?;
        Ok(self.decode::<Item<Backup>>(resp).await?.attributes)
    }

    pub async fn backup(&self, id: &ServerId, backup: &str) -> Result<Backup, PanelError> {
        validate_id(backup)?;
        Ok(self.get_json::<Item<Backup>>(&format!("servers/{id}/backups/{backup}"), &[]).await?.attributes)
    }

    pub async fn backup_download_url(&self, id: &ServerId, backup: &str) -> Result<SignedUrl, PanelError> {
        validate_id(backup)?;
        let item: Item<SignedUrlRaw> = self.get_json(&format!("servers/{id}/backups/{backup}/download"), &[]).await?;
        self.signed(item.attributes.url)
    }

    pub async fn download_backup(
        &self,
        id: &ServerId,
        backup: &str,
        dest: &Path,
        progress: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<u64, PanelError> {
        let url = self.backup_download_url(id, backup).await?;
        self.download_signed(&url, dest, progress).await
    }

    pub async fn delete_backup(&self, id: &ServerId, backup: &str) -> Result<(), PanelError> {
        validate_id(backup)?;
        self.send_empty(Method::DELETE, &format!("servers/{id}/backups/{backup}"), Body::Empty).await
    }

    /// Restores a backup; `truncate` deletes every file first.
    pub async fn restore_backup(&self, id: &ServerId, backup: &str, truncate: bool) -> Result<(), PanelError> {
        validate_id(backup)?;
        let body = Body::Json(json!({ "truncate": truncate }));
        self.send_empty(Method::POST, &format!("servers/{id}/backups/{backup}/restore"), body).await
    }

    /// Toggles the lock (locked backups cannot be deleted).
    pub async fn toggle_backup_lock(&self, id: &ServerId, backup: &str) -> Result<Backup, PanelError> {
        validate_id(backup)?;
        let path = format!("servers/{id}/backups/{backup}/lock");
        let resp = self.send(Method::POST, &path, &[], Body::Empty).await?;
        Ok(self.decode::<Item<Backup>>(resp).await?.attributes)
    }

    // -----------------------------------------------------------------------
    // Databases, schedules, network, startup

    /// Databases (passwords are not requested).
    pub async fn list_databases(&self, id: &ServerId) -> Result<Vec<Database>, PanelError> {
        let list: List<Database> = self.get_json(&format!("servers/{id}/databases"), &[]).await?;
        Ok(list.data.into_iter().map(|i| i.attributes).collect())
    }

    pub async fn list_schedules(&self, id: &ServerId) -> Result<Vec<Schedule>, PanelError> {
        let list: List<Schedule> = self.get_json(&format!("servers/{id}/schedules"), &[]).await?;
        Ok(list.data.into_iter().map(|i| i.attributes).collect())
    }

    pub async fn list_allocations(&self, id: &ServerId) -> Result<Vec<Allocation>, PanelError> {
        let list: List<Allocation> = self.get_json(&format!("servers/{id}/network/allocations"), &[]).await?;
        Ok(list.data.into_iter().map(|i| i.attributes).collect())
    }

    pub async fn startup(&self, id: &ServerId) -> Result<Startup, PanelError> {
        let list: List<StartupVariable, StartupMeta> = self.get_json(&format!("servers/{id}/startup"), &[]).await?;
        let meta = list.meta.unwrap_or_default();
        Ok(Startup {
            variables: list.data.into_iter().map(|i| i.attributes).collect(),
            startup_command: meta.startup_command,
            raw_startup_command: meta.raw_startup_command,
            docker_images: meta.docker_images,
        })
    }

    /// Updates an editable startup variable (its `env_variable` as `key`).
    pub async fn update_startup_variable(
        &self,
        id: &ServerId,
        key: &str,
        value: &str,
    ) -> Result<StartupVariable, PanelError> {
        if key.is_empty() || key.len() > 191 || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(PanelError::InvalidId(key.chars().take(64).collect()));
        }
        let body = Body::Json(json!({ "key": key, "value": value }));
        let resp = self.send(Method::PUT, &format!("servers/{id}/startup/variable"), &[], body).await?;
        Ok(self.decode::<Item<StartupVariable>>(resp).await?.attributes)
    }
}

fn into_page<T>(list: List<T>) -> Page<T> {
    Page {
        items: list.data.into_iter().map(|i| i.attributes).collect(),
        pagination: list.meta.and_then(|m: ListMeta| m.pagination),
    }
}

/// A console command: one line, bounded.
pub(crate) fn validate_command(command: &str) -> Result<(), PanelError> {
    if command.trim().is_empty() || command.len() > 4096 || command.contains(['\0', '\n', '\r']) {
        return Err(PanelError::InvalidCommand);
    }
    Ok(())
}

fn non_root(p: &RemotePath) -> Result<(), PanelError> {
    if p.is_root() { Err(PanelError::InvalidPath("expected a file, got the root")) } else { Ok(()) }
}

fn relative(p: &RemotePath) -> Result<&str, PanelError> {
    non_root(p)?;
    Ok(p.as_str().trim_start_matches('/'))
}

fn validate_names(names: &[&str]) -> Result<(), PanelError> {
    if names.is_empty() {
        return Err(PanelError::InvalidPath("no files selected"));
    }
    names.iter().try_for_each(|n| validate_file_name(n))
}

/// `Retry-After` (seconds) or `X-RateLimit-Reset` (epoch seconds).
fn retry_after(h: &HeaderMap) -> Option<Duration> {
    let num = |name: &str| h.get(name)?.to_str().ok()?.trim().parse::<u64>().ok();
    if let Some(s) = num("retry-after") {
        return Some(Duration::from_secs(s));
    }
    let reset = num("x-ratelimit-reset")?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(Duration::from_secs(reset.saturating_sub(now)))
}

async fn error_from_response(resp: reqwest::Response) -> PanelError {
    let status = resp.status();
    let detail = match read_limited(resp, 16 * 1024).await {
        Ok(bytes) => serde_json::from_slice::<ErrorBody>(&bytes)
            .ok()
            .and_then(|b| b.errors.into_iter().map(|e| e.detail).find(|d| !d.is_empty()))
            .map(|d| sanitize_detail(&d)),
        Err(_) => None,
    };
    error_from_status(status, detail)
}

pub(crate) fn error_from_status(status: StatusCode, detail: Option<String>) -> PanelError {
    match status.as_u16() {
        401 => PanelError::Unauthorized,
        403 => PanelError::Forbidden,
        404 => PanelError::NotFound,
        409 => PanelError::Conflict { detail },
        429 => PanelError::RateLimited { retry_after: None },
        s @ 500..=599 => PanelError::ServerError { status: s },
        s => PanelError::Rejected { status: s, detail },
    }
}

/// Server-provided text shown to the user: one line, bounded.
fn sanitize_detail(d: &str) -> String {
    d.chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect()
}

async fn read_limited(mut resp: reqwest::Response, limit: u64) -> Result<Vec<u8>, PanelError> {
    if resp.content_length().is_some_and(|l| l > limit) {
        return Err(PanelError::TooLarge { limit });
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(PanelError::from_reqwest)? {
        if (out.len() + chunk.len()) as u64 > limit {
            return Err(PanelError::TooLarge { limit });
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

/// Removes a partial download unless disarmed (error, or the future dropped mid-way).
struct PartFile(Option<PathBuf>);

impl PartFile {
    fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_url_normalization() {
        assert_eq!(validate_panel_url("panel.example.com", false).unwrap().as_str(), "https://panel.example.com/");
        assert_eq!(
            validate_panel_url("https://example.com/panel/api/client/", false).unwrap().as_str(),
            "https://example.com/panel/"
        );
        assert!(matches!(
            validate_panel_url("http://panel.example.com", true),
            Err(PanelError::InsecureTransport { .. })
        ));
        assert!(validate_panel_url("http://localhost:8000", true).is_ok());
        assert!(validate_panel_url("https://u:p@panel.example.com", false).is_err());
        assert!(validate_panel_url("https://panel.example.com/?x=1", false).is_err());
        assert!(validate_panel_url("", false).is_err());
    }

    #[test]
    fn api_key_shapes() {
        assert!(validate_api_key(&SecretString::new("ptlc_abcDEF123")).is_ok());
        assert!(validate_api_key(&SecretString::new(" ptlc_abc \n")).is_ok());
        assert!(validate_api_key(&SecretString::new("legacy48charsKEYwithoutPrefix")).is_ok());
        assert!(matches!(validate_api_key(&SecretString::new("ptla_x")), Err(PanelError::ApplicationApiKey)));
        assert!(matches!(validate_api_key(&SecretString::new("pt lc")), Err(PanelError::InvalidApiKey)));
        assert!(matches!(validate_api_key(&SecretString::new("")), Err(PanelError::InvalidApiKey)));
    }
}
