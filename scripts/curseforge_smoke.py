#!/usr/bin/env python3
"""CurseForge API smoke test for the Hermes Client launcher.

Checks that a CurseForge API key works for every endpoint the launcher uses
(see crates/hermes-platforms/src/curseforge.rs and src/pack/curseforge.rs):

  1. GET  /v1/games/432                          key accepted
  2. GET  /v1/categories?gameId=432[&classId=]   categories (all, modpacks 4471, mods 6)
  3. GET  /v1/mods/search  (modpacks)            popular modpacks
  4. GET  /v1/mods/search  (mods, text filter)   searchFilter + modLoaderType
  5. GET  /v1/mods/{id}, /v1/mods/{id}/files     project details and file listing
  6. GET  /v1/mods/{id}/files/{fid}/download-url download URL (null = blocked)
  7. Download a small jar, verify sha1 + MurmurHash2 fingerprint, POST /v1/fingerprints/432
  8. Modpack import: download a small pack zip, read manifest.json safely,
     POST /v1/mods/files and POST /v1/mods, report resolvable vs blocked files

Standard library only (Python 3.10+). The API key is read from the environment
variable HERMES_CURSEFORGE_API_KEY or from the repository's .env file. The key is
never printed, logged or written anywhere; it is only sent to api.curseforge.com.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import struct
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable

# --------------------------------------------------------------------------- constants

BASE_URL = "https://api.curseforge.com"
API_HOST = urllib.parse.urlsplit(BASE_URL).netloc
API_KEY_ENV = "HERMES_CURSEFORGE_API_KEY"
USER_AGENT = "HermesClient-smoke/0.1"
GAME_ID = 432
CLASS_MODS = 6
CLASS_MODPACKS = 4471
BATCH = 500  # same batch size as the Rust client
SORT_POPULARITY = 2
LOADER_TYPES = {"forge": 1, "fabric": 4, "quilt": 5, "neoforge": 6}
LOADER_NAMES = {v: k for k, v in LOADER_TYPES.items()}
HASH_ALGO_SHA1 = 1
HASH_ALGO_MD5 = 2

REQUEST_DELAY_S = 0.25
HTTP_TIMEOUT_S = 30
SMALL_JAR_LIMIT = 5 * 1024 * 1024
DEFAULT_TEXT_FILTER = "jei"
# Step 4 always exercises modLoaderType. The API requires gameVersion whenever
# modLoaderType is set, so fall back to these when the CLI does not provide them.
DEFAULT_MOD_GAME_VERSION = "1.20.1"
DEFAULT_MOD_LOADER = "forge"

# Mirrors hermes_platforms::pack::PackLimits::default().
MAX_ZIP_ENTRIES = 50_000
MAX_ZIP_TOTAL_UNCOMPRESSED = 4 * 1024**3
MAX_ZIP_ENTRY_UNCOMPRESSED = 1024**3
MAX_MANIFEST_BYTES = 32 * 1024**2
MAX_MANIFEST_FILES = 10_000

WINDOWS_RESERVED = {
    "con", "prn", "aux", "nul",
    *(f"com{i}" for i in range(1, 10)),
    *(f"lpt{i}" for i in range(1, 10)),
}

# --------------------------------------------------------------------------- MurmurHash2

_M = 0x5BD1E995
_MASK = 0xFFFFFFFF
_CF_WHITESPACE = b"\t\n\r "  # bytes 9, 10, 13, 32


def murmur2(data: bytes, seed: int) -> int:
    """32-bit MurmurHash2 (public-domain algorithm by Austin Appleby)."""
    length = len(data)
    h = (seed ^ length) & _MASK
    n4 = length - (length % 4)
    for (k,) in struct.iter_unpack("<I", data[:n4]):
        k = (k * _M) & _MASK
        k ^= k >> 24
        k = (k * _M) & _MASK
        h = ((h * _M) & _MASK) ^ k
    rem = data[n4:]
    if len(rem) >= 3:
        h ^= rem[2] << 16
    if len(rem) >= 2:
        h ^= rem[1] << 8
    if rem:
        h ^= rem[0]
        h = (h * _M) & _MASK
    h ^= h >> 13
    h = (h * _M) & _MASK
    h ^= h >> 15
    return h


def curseforge_fingerprint(data: bytes) -> int:
    """CurseForge fingerprint: MurmurHash2 (seed 1) over the bytes without 9/10/13/32."""
    return murmur2(data.translate(None, _CF_WHITESPACE), 1)


def murmur2_self_check() -> list[str]:
    """Vectors from crates/hermes-platforms/src/hashes.rs tests. Returns failures."""
    failures: list[str] = []

    def expect(label: str, got: int, want: int) -> None:
        if got != want:
            failures.append(f"{label}: got {got}, expected {want}")

    # empty_file_fingerprint_is_known_value
    expect("fingerprint(b'')", curseforge_fingerprint(b""), 1_540_447_798)
    expect("fingerprint(whitespace only)", curseforge_fingerprint(b" \t\r\n  "), 1_540_447_798)
    # known_murmur2_vectors (published seed-0 vectors)
    expect("murmur2(b'', 0)", murmur2(b"", 0), 0)
    expect("murmur2(b'a', 0)", murmur2(b"a", 0), 0x92685F5E)
    # whitespace_is_ignored
    expect("whitespace ignored", curseforge_fingerprint(b"a b\tc\nd\re"), curseforge_fingerprint(b"abcde"))
    if curseforge_fingerprint(b"abcde") == curseforge_fingerprint(b"abcdf"):
        failures.append("fingerprint(abcde) == fingerprint(abcdf)")
    # incremental_matches_reference_for_all_tails: exercise every tail length (0..3)
    # against an independent byte-wise implementation.
    data = bytes((i * 31 % 251) for i in range(1000))
    for n in list(range(40)) + [1000]:
        expect(f"murmur2(data[:{n}], 1)", murmur2(data[:n], 1), _murmur2_bytewise(data[:n], 1))
    return failures


def _murmur2_bytewise(data: bytes, seed: int) -> int:
    """Independent, slow reference used only by the self-check."""
    h = (seed ^ len(data)) & _MASK
    i = 0
    while i + 4 <= len(data):
        k = data[i] | (data[i + 1] << 8) | (data[i + 2] << 16) | (data[i + 3] << 24)
        k = (k * _M) & _MASK
        k ^= k >> 24
        k = (k * _M) & _MASK
        h = ((h * _M) & _MASK) ^ k
        i += 4
    tail = len(data) - i
    if tail == 3:
        h ^= data[i + 2] << 16
    if tail >= 2:
        h ^= data[i + 1] << 8
    if tail >= 1:
        h ^= data[i]
        h = (h * _M) & _MASK
    h ^= h >> 13
    h = (h * _M) & _MASK
    return h ^ (h >> 15)


# --------------------------------------------------------------------------- key loading


def parse_env_file(path: Path) -> dict[str, str]:
    """Minimal KEY=VALUE parser: ignores blank lines and comments, strips quotes."""
    values: dict[str, str] = {}
    try:
        text = path.read_text(encoding="utf-8-sig")
    except OSError:
        return values
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, _, value = line.partition("=")
        key = key.strip()
        if key.startswith("export "):
            key = key[len("export "):].strip()
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
            value = value[1:-1]
        values[key] = value
    return values


def load_api_key(repo_root: Path) -> tuple[str | None, str]:
    """Returns (key or None, source description). Never returns the key in the description."""
    key = os.environ.get(API_KEY_ENV, "").strip()
    if key:
        return key, f"environment variable {API_KEY_ENV}"
    env_path = repo_root / ".env"
    key = parse_env_file(env_path).get(API_KEY_ENV, "").strip()
    if key:
        return key, f"{env_path}"
    return None, f"{API_KEY_ENV} is empty or missing in the environment and in {env_path}"


# --------------------------------------------------------------------------- HTTP


class ApiError(Exception):
    def __init__(self, status: int | None, message: str, body: str = "") -> None:
        super().__init__(message)
        self.status = status
        self.body = body

    def describe(self) -> str:
        if self.status in (401, 403):
            hint = "key invalid or not approved for this endpoint"
        elif self.status == 429:
            hint = "rate limited"
        elif self.status == 404:
            hint = "not found"
        elif self.status is not None and self.status >= 500:
            hint = "server error"
        else:
            hint = str(self)
        status = f"HTTP {self.status}" if self.status is not None else "network error"
        body = f" | body: {self.body}" if self.body else ""
        return f"{status} ({hint}){body}"


class _KeySafeRedirectHandler(urllib.request.HTTPRedirectHandler):
    """Drops the API key if a redirect leaves api.curseforge.com."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):  # noqa: D401
        new = super().redirect_request(req, fp, code, msg, headers, newurl)
        if new is not None and urllib.parse.urlsplit(newurl).netloc != API_HOST:
            for name in list(new.headers):
                if name.lower() == "x-api-key":
                    del new.headers[name]
            for name in list(new.unredirected_hdrs):
                if name.lower() == "x-api-key":
                    del new.unredirected_hdrs[name]
        return new


def _short(text: str, limit: int = 200) -> str:
    text = " ".join(text.split())
    return text if len(text) <= limit else text[:limit] + "..."


def _safe_url(url: str) -> str:
    """Percent-encodes the path of a CDN URL (file names may contain spaces)."""
    parts = urllib.parse.urlsplit(url)
    path = urllib.parse.quote(parts.path, safe="/%+@!$&'()*,;=:-._~")
    return urllib.parse.urlunsplit((parts.scheme, parts.netloc, path, parts.query, parts.fragment))


class CurseForgeApi:
    def __init__(self, api_key: str, verbose: bool) -> None:
        self._key = api_key
        self.verbose = verbose
        self.requests = 0
        self.downloads = 0
        self._last = 0.0
        self._opener = urllib.request.build_opener(_KeySafeRedirectHandler())

    def _throttle(self) -> None:
        wait = REQUEST_DELAY_S - (time.monotonic() - self._last)
        if wait > 0:
            time.sleep(wait)
        self._last = time.monotonic()

    def _url(self, path: str, query: dict[str, Any] | None = None) -> str:
        url = BASE_URL + path
        if query:
            url += "?" + urllib.parse.urlencode({k: v for k, v in query.items() if v is not None})
        return url

    def call(self, method: str, path: str, query: dict[str, Any] | None = None, body: Any = None) -> Any:
        url = self._url(path, query)
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(url, data=data, method=method)
        req.add_header("x-api-key", self._key)
        req.add_header("accept", "application/json")
        req.add_header("user-agent", USER_AGENT)
        if data is not None:
            req.add_header("content-type", "application/json")
        self._throttle()
        self.requests += 1
        if self.verbose:
            extra = f" ({len(data)} B body)" if data else ""
            print(f"      -> {method} {url}{extra}")
        try:
            with self._opener.open(req, timeout=HTTP_TIMEOUT_S) as resp:
                raw = resp.read()
        except urllib.error.HTTPError as e:
            try:
                text = e.read().decode("utf-8", "replace")
            except Exception:  # noqa: BLE001
                text = ""
            raise ApiError(e.code, f"HTTP {e.code}", _short(text)) from None
        except (urllib.error.URLError, TimeoutError, OSError) as e:
            reason = getattr(e, "reason", e)
            raise ApiError(None, f"{reason}") from None
        try:
            return json.loads(raw)
        except json.JSONDecodeError:
            raise ApiError(200, "response is not JSON", _short(raw.decode("utf-8", "replace"))) from None

    def get(self, path: str, **query: Any) -> Any:
        return self.call("GET", path, query or None)

    def post(self, path: str, body: Any) -> Any:
        return self.call("POST", path, None, body)

    def download(self, url: str, dest: Path, max_bytes: int) -> dict[str, Any]:
        """Streams a CDN file to `dest` (no API key sent). Returns size and hashes."""
        if not url.startswith(("https://", "http://")):
            raise ApiError(None, f"refusing non-HTTP URL: {_short(url, 80)}")
        req = urllib.request.Request(_safe_url(url), headers={"user-agent": USER_AGENT})
        self._throttle()
        self.downloads += 1
        if self.verbose:
            print(f"      -> GET {_safe_url(url)} (download)")
        sha1, md5, size = hashlib.sha1(), hashlib.md5(), 0
        try:
            with urllib.request.urlopen(req, timeout=HTTP_TIMEOUT_S) as resp, open(dest, "wb") as out:
                while True:
                    chunk = resp.read(64 * 1024)
                    if not chunk:
                        break
                    size += len(chunk)
                    if size > max_bytes:
                        raise ApiError(None, f"download exceeded the {max_bytes} byte cap")
                    sha1.update(chunk)
                    md5.update(chunk)
                    out.write(chunk)
        except urllib.error.HTTPError as e:
            raise ApiError(e.code, f"HTTP {e.code}", "") from None
        except (urllib.error.URLError, TimeoutError) as e:
            raise ApiError(None, f"{getattr(e, 'reason', e)}") from None
        return {"size": size, "sha1": sha1.hexdigest(), "md5": md5.hexdigest()}


# --------------------------------------------------------------------------- helpers


def file_hash(f: dict[str, Any], algo: int) -> str | None:
    for h in f.get("hashes") or []:
        if h.get("algo") == algo and h.get("value"):
            return str(h["value"]).lower()
    return None


def usable_download_url(f: dict[str, Any]) -> str | None:
    url = f.get("downloadUrl")
    return url if isinstance(url, str) and url.startswith(("https://", "http://")) else None


def is_client_file(f: dict[str, Any]) -> bool:
    return not f.get("isServerPack", False)


def fmt_bytes(n: int | float | None) -> str:
    if n is None:
        return "?"
    n = float(n)
    for unit in ("B", "KB", "MB", "GB"):
        if n < 1024 or unit == "GB":
            return f"{n:.0f} {unit}" if unit == "B" else f"{n:.1f} {unit}"
        n /= 1024
    return f"{n:.1f} GB"


def file_page_url(website_url: str | None, mod_id: int, file_id: int) -> str:
    if website_url and website_url.startswith("https://"):
        return f"{website_url.rstrip('/')}/download/{file_id}"
    return f"https://www.curseforge.com/projects/{mod_id}"


def sanitize_rel_path(raw: str) -> str:
    """Mirror of hermes_platforms::pack::sanitize_rel_path. Raises ValueError when unsafe."""
    if not raw:
        raise ValueError("empty")
    norm = raw.replace("\\", "/")
    if norm.startswith("/"):
        raise ValueError("absolute path")
    if ":" in norm:
        raise ValueError("contains ':' (drive or alternate data stream)")
    out = []
    for seg in norm.split("/"):
        if not seg:
            continue
        if seg in (".", ".."):
            raise ValueError("contains '.' or '..'")
        if any(ord(c) < 32 or ord(c) == 127 or c in '<>"|?*' for c in seg):
            raise ValueError("invalid character")
        if seg.endswith((".", " ")):
            raise ValueError("component ends with a dot or space")
        if seg.split(".")[0].rstrip().lower() in WINDOWS_RESERVED:
            raise ValueError("reserved Windows name")
        out.append(seg)
    if not out:
        raise ValueError("empty")
    return "/".join(out)


def read_manifest_safely(zip_path: Path) -> tuple[dict[str, Any], int]:
    """Validates every entry (zip-slip, symlinks, sizes) and returns (manifest, entry count)."""
    with zipfile.ZipFile(zip_path) as zf:
        infos = zf.infolist()
        if len(infos) > MAX_ZIP_ENTRIES:
            raise ValueError(f"too many entries ({len(infos)} > {MAX_ZIP_ENTRIES})")
        total = 0
        manifest_info = None
        for info in infos:
            try:
                name = sanitize_rel_path(info.filename)
            except ValueError as e:
                raise ValueError(f"unsafe entry path {info.filename!r}: {e}") from None
            if (info.external_attr >> 16) & 0o170000 == 0o120000:
                raise ValueError(f"symlink entry rejected: {info.filename!r}")
            if info.file_size > MAX_ZIP_ENTRY_UNCOMPRESSED:
                raise ValueError(f"entry too large: {info.filename!r}")
            total += info.file_size
            if total > MAX_ZIP_TOTAL_UNCOMPRESSED:
                raise ValueError("total uncompressed size exceeds the limit")
            if name == "manifest.json" and not info.is_dir():
                manifest_info = info
        if manifest_info is None:
            raise ValueError("manifest.json not found (not a CurseForge modpack zip)")
        if manifest_info.file_size > MAX_MANIFEST_BYTES:
            raise ValueError("manifest.json too large")
        # Read with a hard cap: the declared size in the zip header is untrusted.
        with zf.open(manifest_info) as fh:
            raw = fh.read(MAX_MANIFEST_BYTES + 1)
        if len(raw) > MAX_MANIFEST_BYTES:
            raise ValueError("manifest.json too large")
    manifest = json.loads(raw.decode("utf-8-sig"))
    if not isinstance(manifest, dict):
        raise ValueError("manifest.json is not an object")
    if manifest.get("manifestType") != "minecraftModpack":
        raise ValueError(f"unsupported manifestType {manifest.get('manifestType')!r}")
    mc = manifest.get("minecraft") or {}
    if not isinstance(mc, dict) or not str(mc.get("version", "")).strip():
        raise ValueError("empty minecraft.version")
    files = manifest.get("files") or []
    if not isinstance(files, list) or len(files) > MAX_MANIFEST_FILES:
        raise ValueError("invalid or oversized files[]")
    for f in files:
        if not isinstance(f, dict) or not isinstance(f.get("projectID"), int) or not isinstance(f.get("fileID"), int):
            raise ValueError(f"invalid files[] entry: {_short(json.dumps(f), 80)}")
    if manifest.get("overrides"):
        sanitize_rel_path(str(manifest["overrides"]))
    return manifest, len(infos)


# --------------------------------------------------------------------------- check runner


class Skip(Exception):
    pass


class Fail(Exception):
    pass


@dataclass
class Result:
    name: str
    status: str
    detail: str
    seconds: float


@dataclass
class State:
    modpacks: list[dict[str, Any]] = field(default_factory=list)
    mods: list[dict[str, Any]] = field(default_factory=list)
    top_pack: dict[str, Any] | None = None
    top_pack_file: dict[str, Any] | None = None
    key_rejected: bool = False


class Runner:
    def __init__(self) -> None:
        self.results: list[Result] = []

    def run(self, name: str, fn: Callable[[], str]) -> None:
        start = time.monotonic()
        try:
            detail = fn()
            status = "PASS"
        except Skip as e:
            status, detail = "SKIP", str(e)
        except Fail as e:
            status, detail = "FAIL", str(e)
        except ApiError as e:
            status, detail = "FAIL", e.describe()
        except Exception as e:  # noqa: BLE001 - a smoke test must report, not crash
            status, detail = "FAIL", f"{type(e).__name__}: {_short(str(e))}"
        elapsed = time.monotonic() - start
        self.results.append(Result(name, status, detail, elapsed))
        print(f"[{status}] {name} ({elapsed:.2f}s) - {detail}")

    @property
    def failed(self) -> bool:
        return any(r.status == "FAIL" for r in self.results)


# --------------------------------------------------------------------------- checks


def check_game(api: CurseForgeApi, st: State) -> str:
    try:
        data = api.get(f"/v1/games/{GAME_ID}")["data"]
    except ApiError as e:
        if e.status in (401, 403):
            st.key_rejected = True
        raise
    if data.get("id") != GAME_ID:
        raise Fail(f"unexpected game payload (id={data.get('id')!r})")
    return f"key accepted; game {data.get('id')} = {data.get('name')!r}"


def check_categories(api: CurseForgeApi, st: State) -> str:
    all_cats = api.get("/v1/categories", gameId=GAME_ID)["data"]
    classes = {c.get("id"): c.get("name") for c in all_cats if c.get("isClass")}
    missing = [c for c in (CLASS_MODS, CLASS_MODPACKS) if c not in classes]
    if missing:
        raise Fail(f"classes {missing} not present among {len(classes)} classes")
    packs = api.get("/v1/categories", gameId=GAME_ID, classId=CLASS_MODPACKS)["data"]
    mods = api.get("/v1/categories", gameId=GAME_ID, classId=CLASS_MODS)["data"]
    if not packs or not mods:
        raise Fail(f"empty category list (modpacks={len(packs)}, mods={len(mods)})")
    return (
        f"{len(all_cats)} categories, {len(classes)} classes; "
        f"{CLASS_MODPACKS}={classes[CLASS_MODPACKS]!r}: {len(packs)} categories, "
        f"{CLASS_MODS}={classes[CLASS_MODS]!r}: {len(mods)} categories"
    )


def search_query(class_id: int, page_size: int, game_version: str | None, loader: str | None,
                 text: str | None = None) -> dict[str, Any]:
    q: dict[str, Any] = {"gameId": GAME_ID, "classId": class_id}
    if text:
        q["searchFilter"] = text
    if game_version:
        q["gameVersion"] = game_version
        # Same rule as the Rust client: modLoaderType only together with gameVersion.
        if loader:
            q["modLoaderType"] = LOADER_TYPES[loader]
    q.update({"sortField": SORT_POPULARITY, "sortOrder": "desc", "index": 0, "pageSize": page_size})
    return q


def print_hits(hits: list[dict[str, Any]]) -> None:
    for m in hits:
        logo = m.get("logo") or {}
        thumb = "yes" if logo.get("thumbnailUrl") else "no"
        print(f"      - {m.get('name')!r} id={m.get('id')} downloads={int(m.get('downloadCount') or 0):,} "
              f"thumbnail={thumb}")


def check_search_modpacks(api: CurseForgeApi, st: State, args: argparse.Namespace) -> str:
    resp = api.get("/v1/mods/search", **search_query(CLASS_MODPACKS, 5, args.game_version, args.loader))
    hits = resp.get("data") or []
    if not hits:
        raise Fail("no modpacks returned (try without --game-version/--loader)")
    st.modpacks = hits
    print_hits(hits)
    total = (resp.get("pagination") or {}).get("totalCount")
    thumbs = sum(1 for m in hits if (m.get("logo") or {}).get("thumbnailUrl"))
    wrong = [m.get("id") for m in hits if m.get("classId") not in (None, CLASS_MODPACKS)]
    if wrong:
        raise Fail(f"results with unexpected classId: {wrong}")
    note = "" if args.loader is None or args.game_version else " (loader ignored: needs --game-version)"
    return f"{len(hits)} modpacks (total {total}), {thumbs}/{len(hits)} with logo.thumbnailUrl{note}"


def check_search_mods(api: CurseForgeApi, st: State, args: argparse.Namespace) -> str:
    gv = args.game_version or DEFAULT_MOD_GAME_VERSION
    loader = args.loader or DEFAULT_MOD_LOADER
    resp = api.get("/v1/mods/search", **search_query(CLASS_MODS, 5, gv, loader, DEFAULT_TEXT_FILTER))
    hits = resp.get("data") or []
    if not hits:
        raise Fail(f"no mods for searchFilter={DEFAULT_TEXT_FILTER!r} gameVersion={gv} loader={loader}")
    st.mods = hits
    print_hits(hits)
    lt = LOADER_TYPES[loader]
    matching = sum(
        1 for m in hits
        if any(i.get("modLoader") == lt and i.get("gameVersion") == gv for i in m.get("latestFilesIndexes") or [])
    )
    return (f"{len(hits)} mods for {DEFAULT_TEXT_FILTER!r} (gameVersion={gv}, modLoaderType={lt}={loader}); "
            f"{matching}/{len(hits)} list a {loader} {gv} file in latestFilesIndexes")


def check_project_and_files(api: CurseForgeApi, st: State, args: argparse.Namespace) -> str:
    if not st.modpacks:
        raise Skip("no modpack from check 3")
    mod_id = st.modpacks[0]["id"]
    project = api.get(f"/v1/mods/{mod_id}")["data"]
    if project.get("id") != mod_id:
        raise Fail(f"GET /v1/mods/{mod_id} returned id {project.get('id')}")
    q: dict[str, Any] = {"index": 0, "pageSize": 5}
    if args.game_version:
        q["gameVersion"] = args.game_version
        if args.loader:
            q["modLoaderType"] = LOADER_TYPES[args.loader]
    files = api.get(f"/v1/mods/{mod_id}/files", **q).get("data") or []
    client = sorted((f for f in files if is_client_file(f)), key=lambda f: f.get("fileDate", ""), reverse=True)
    if not client:
        raise Fail(f"{len(files)} files listed but none is a client file")
    st.top_pack, st.top_pack_file = project, client[0]
    f = client[0]
    return (f"{project.get('name')!r} (allowModDistribution={project.get('allowModDistribution')}); "
            f"{len(files)} files listed, latest client file id={f.get('id')} {f.get('fileName')!r} "
            f"{fmt_bytes(f.get('fileLength'))} date={f.get('fileDate')}")


def check_download_url(api: CurseForgeApi, st: State) -> str:
    if not st.top_pack or not st.top_pack_file:
        raise Skip("no modpack file from check 5")
    mod_id, file_id = st.top_pack["id"], st.top_pack_file["id"]
    try:
        url = api.get(f"/v1/mods/{mod_id}/files/{file_id}/download-url").get("data")
    except ApiError as e:
        # The Rust client maps 403/404 here to "no URL" (manual download).
        if e.status in (403, 404):
            url = None
        else:
            raise
    if not url:
        page = file_page_url((st.top_pack.get("links") or {}).get("websiteUrl"), mod_id, file_id)
        return f"downloadUrl is null: distribution blocked -> launcher uses the manual download path ({page})"
    host = urllib.parse.urlsplit(url).netloc
    return f"downloadUrl present (host {host})"


def check_fingerprint(api: CurseForgeApi, st: State, tmp: Path) -> str:
    candidates = []
    for m in st.mods:
        for f in m.get("latestFiles") or []:
            if is_client_file(f) and usable_download_url(f) and 0 < (f.get("fileLength") or 0) < SMALL_JAR_LIMIT:
                candidates.append((m, f))
    if not candidates and st.mods:
        # latestFiles may be trimmed; list the top mod's files explicitly.
        m = st.mods[0]
        for f in api.get(f"/v1/mods/{m['id']}/files", index=0, pageSize=10).get("data") or []:
            if is_client_file(f) and usable_download_url(f) and 0 < (f.get("fileLength") or 0) < SMALL_JAR_LIMIT:
                candidates.append((m, f))
    if not candidates:
        raise Skip(f"no downloadable mod file < {fmt_bytes(SMALL_JAR_LIMIT)} among the check 4 results")
    candidates.sort(key=lambda mf: mf[1].get("fileLength") or 0)
    m, f = candidates[0]
    expected_sha1 = file_hash(f, HASH_ALGO_SHA1)
    expected_md5 = file_hash(f, HASH_ALGO_MD5)
    expected_fp = f.get("fileFingerprint")
    dest_dir = tmp / "jar"
    dest_dir.mkdir(parents=True, exist_ok=True)
    dest = dest_dir / "download.jar"  # never trust the remote file name for paths
    info = api.download(usable_download_url(f), dest, max_bytes=SMALL_JAR_LIMIT)
    if f.get("fileLength") and info["size"] != f["fileLength"]:
        raise Fail(f"size mismatch: got {info['size']}, fileLength {f['fileLength']}")
    if expected_sha1 and info["sha1"] != expected_sha1:
        raise Fail(f"sha1 mismatch for {f.get('fileName')!r}")
    if not expected_sha1 and expected_md5 and info["md5"] != expected_md5:
        raise Fail(f"md5 mismatch for {f.get('fileName')!r}")
    local_fp = curseforge_fingerprint(dest.read_bytes())
    if expected_fp is not None and local_fp != expected_fp:
        raise Fail(f"local fingerprint {local_fp} != fileFingerprint {expected_fp}")
    resp = api.post(f"/v1/fingerprints/{GAME_ID}", {"fingerprints": [local_fp]})["data"]
    exact = resp.get("exactMatches") or []
    match = next((x for x in exact if (x.get("file") or {}).get("fileFingerprint") == local_fp), None)
    if match is None:
        raise Fail(f"POST /v1/fingerprints/{GAME_ID} returned no exact match for {local_fp} "
                   f"({len(exact)} exact, unmatched={resp.get('unmatchedFingerprints')})")
    mf = match["file"]
    hash_note = "sha1 ok" if expected_sha1 else ("md5 ok" if expected_md5 else "no hash published")
    return (f"{m.get('name')!r} {f.get('fileName')!r} {fmt_bytes(info['size'])}: {hash_note}, "
            f"fingerprint {local_fp} matches fileFingerprint; lookup -> modId={mf.get('modId')} fileId={mf.get('id')}")


def pick_small_pack(api: CurseForgeApi, st: State, limit: int) -> tuple[dict[str, Any], dict[str, Any]] | None:
    def candidates(packs: list[dict[str, Any]]):
        for p in packs:
            files = list(p.get("latestFiles") or [])
            if st.top_pack and st.top_pack_file and p.get("id") == st.top_pack.get("id"):
                files.insert(0, st.top_pack_file)
            files = sorted((f for f in files if is_client_file(f)), key=lambda f: f.get("fileDate", ""), reverse=True)
            for f in files:
                size = f.get("fileLength") or 0
                if 0 < size <= limit and usable_download_url(f):
                    yield p, f
                    break

    found = next(candidates(st.modpacks), None)
    if found:
        return found
    # One wider (unfiltered) search before giving up.
    more = api.get("/v1/mods/search", **search_query(CLASS_MODPACKS, 20, None, None)).get("data") or []
    return next(candidates(more), None)


def check_modpack(api: CurseForgeApi, st: State, args: argparse.Namespace, tmp: Path) -> str:
    limit = int(args.max_pack_mb * 1024 * 1024)
    picked = pick_small_pack(api, st, limit)
    if picked is None:
        raise Skip(f"no downloadable modpack client file <= {args.max_pack_mb} MB among the searched packs "
                   f"(raise --max-pack-mb)")
    pack, pf = picked
    print(f"      pack: {pack.get('name')!r} file {pf.get('fileName')!r} ({fmt_bytes(pf.get('fileLength'))})")
    pack_dir = tmp / "pack"
    pack_dir.mkdir(parents=True, exist_ok=True)
    zip_path = pack_dir / "modpack.zip"
    info = api.download(usable_download_url(pf), zip_path, max_bytes=limit)
    sha1 = file_hash(pf, HASH_ALGO_SHA1)
    if sha1 and info["sha1"] != sha1:
        raise Fail("modpack zip sha1 mismatch")
    try:
        manifest, entries = read_manifest_safely(zip_path)
    except (ValueError, zipfile.BadZipFile, json.JSONDecodeError, UnicodeDecodeError) as e:
        raise Fail(f"modpack rejected by the safe reader: {e}") from None
    mc = manifest["minecraft"]
    loaders = [str(l.get("id")) + ("*" if l.get("primary") else "") for l in mc.get("modLoaders") or []]
    mfiles = manifest.get("files") or []
    required = sum(1 for f in mfiles if f.get("required", True))
    print(f"      manifest: minecraft {mc.get('version')}, loaders {loaders or ['none']}, "
          f"{len(mfiles)} files ({required} required), {entries} zip entries")

    file_ids = sorted({int(f["fileID"]) for f in mfiles})
    project_ids = sorted({int(f["projectID"]) for f in mfiles})
    resolved: list[dict[str, Any]] = []
    for i in range(0, len(file_ids), BATCH):
        resolved += api.post("/v1/mods/files", {"fileIds": file_ids[i:i + BATCH]}).get("data") or []
    projects: dict[int, dict[str, Any]] = {}
    for i in range(0, len(project_ids), BATCH):
        for p in api.post("/v1/mods", {"modIds": project_ids[i:i + BATCH]}).get("data") or []:
            projects[p["id"]] = p
    by_id = {f["id"]: f for f in resolved}
    missing = [fid for fid in file_ids if fid not in by_id]
    ok = [f for f in by_id.values() if usable_download_url(f)]
    blocked = [f for f in by_id.values() if not usable_download_url(f)]
    total_bytes = sum(f.get("fileLength") or 0 for f in by_id.values())
    ok_bytes = sum(f.get("fileLength") or 0 for f in ok)
    for f in blocked[:5]:
        p = projects.get(f.get("modId")) or {}
        page = file_page_url((p.get("links") or {}).get("websiteUrl"), f.get("modId", 0), f["id"])
        print(f"      blocked: {p.get('name', f.get('modId'))!r} {f.get('fileName')!r} -> {page}")
    if len(blocked) > 5:
        print(f"      ... and {len(blocked) - 5} more blocked files")
    if missing:
        print(f"      missing from API response: {missing[:10]}{' ...' if len(missing) > 10 else ''}")
    if len(projects) < len(project_ids):
        print(f"      projects resolved: {len(projects)}/{len(project_ids)}")

    if args.download_all:
        print(f"      --download-all: {len(ok)} files, about {fmt_bytes(ok_bytes)} to download")
        mods_dir = tmp / "pack-files"
        mods_dir.mkdir(parents=True, exist_ok=True)
        bad = 0
        for n, f in enumerate(ok, 1):
            size = f.get("fileLength") or 0
            cap = max(size, 1) + 1024 if size else MAX_ZIP_ENTRY_UNCOMPRESSED
            try:
                got = api.download(usable_download_url(f), mods_dir / f"{f['id']}.bin", max_bytes=cap)
                want = file_hash(f, HASH_ALGO_SHA1)
                if want and got["sha1"] != want:
                    bad += 1
                    print(f"      sha1 mismatch: {f.get('fileName')!r}")
            except ApiError as e:
                bad += 1
                print(f"      download failed: {f.get('fileName')!r}: {e.describe()}")
            if args.verbose or n % 25 == 0 or n == len(ok):
                print(f"      downloaded {n}/{len(ok)}")
        if bad:
            raise Fail(f"{bad}/{len(ok)} pack files failed to download or verify")

    summary = (f"{pack.get('name')!r}: {len(file_ids)} files, {len(by_id)} resolved, "
               f"{len(ok)} with downloadUrl, {len(blocked)} blocked (manual download), "
               f"{len(missing)} missing, total {fmt_bytes(total_bytes)}")
    if args.download_all:
        summary += f"; downloaded and sha1-verified {len(ok)} files"
    return summary


# --------------------------------------------------------------------------- main


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="Smoke-test a CurseForge API key against every endpoint the Hermes Client launcher uses. "
                    f"The key is read from {API_KEY_ENV} (environment, then the repository .env).",
    )
    p.add_argument("--game-version", help="Minecraft version filter, e.g. 1.20.1 (required by the API for --loader)")
    p.add_argument("--loader", choices=sorted(LOADER_TYPES), type=str.lower,
                   help="mod loader filter (modLoaderType: forge=1, fabric=4, quilt=5, neoforge=6)")
    p.add_argument("--max-pack-mb", type=float, default=30.0,
                   help="largest modpack zip to download for check 8 (default: 30)")
    p.add_argument("--download-all", action="store_true",
                   help="check 8: also download every resolvable pack file and verify sha1 (slow; off by default)")
    p.add_argument("--keep", action="store_true", help="keep the temporary download folder")
    p.add_argument("--verbose", action="store_true", help="print each request URL (the key is never printed)")
    p.add_argument("--self-check-only", action="store_true", help="only run the offline MurmurHash2 self-check")
    return p


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    if args.max_pack_mb <= 0:
        print("--max-pack-mb must be positive")
        return 2

    failures = murmur2_self_check()
    if failures:
        print("[FAIL] murmur2 self-check:")
        for f in failures:
            print(f"       {f}")
        return 3
    print("[PASS] murmur2 self-check - fingerprint(b'') = 1540447798 and all reference vectors match")
    if args.self_check_only:
        return 0

    repo_root = Path(__file__).resolve().parent.parent
    key, source = load_api_key(repo_root)
    if not key:
        print(f"CurseForge API key not found: {source}.")
        print(f"Set {API_KEY_ENV} in the environment or fill it in {repo_root / '.env'} "
              "(get a key at https://console.curseforge.com/).")
        return 2
    print(f"API key found in {source} (length {len(key)}).")

    api = CurseForgeApi(key, args.verbose)
    del key
    st = State()
    runner = Runner()
    tmp = Path(tempfile.mkdtemp(prefix="hermes-cf-smoke-"))
    started = time.monotonic()
    try:
        runner.run("1 game 432 (key accepted)", lambda: check_game(api, st))
        if st.key_rejected:
            for name in ("2 categories", "3 search modpacks", "4 search mods", "5 project + files",
                         "6 download-url", "7 jar download + fingerprint", "8 modpack resolution"):
                runner.results.append(Result(name, "SKIP", "key rejected by check 1", 0.0))
                print(f"[SKIP] {name} - key rejected by check 1")
        else:
            runner.run("2 categories", lambda: check_categories(api, st))
            runner.run("3 search modpacks", lambda: check_search_modpacks(api, st, args))
            runner.run("4 search mods", lambda: check_search_mods(api, st, args))
            runner.run("5 project + files", lambda: check_project_and_files(api, st, args))
            runner.run("6 download-url", lambda: check_download_url(api, st))
            runner.run("7 jar download + fingerprint", lambda: check_fingerprint(api, st, tmp))
            runner.run("8 modpack resolution", lambda: check_modpack(api, st, args, tmp))
    except KeyboardInterrupt:
        print("\nInterrupted.")
        return 130
    finally:
        if args.keep:
            print(f"Temporary files kept in {tmp}")
        else:
            shutil.rmtree(tmp, ignore_errors=True)

    counts = {s: sum(1 for r in runner.results if r.status == s) for s in ("PASS", "FAIL", "SKIP")}
    print()
    print(f"Summary: {counts['PASS']} passed, {counts['FAIL']} failed, {counts['SKIP']} skipped "
          f"in {time.monotonic() - started:.1f}s ({api.requests} API requests, {api.downloads} downloads)")
    for r in runner.results:
        if r.status == "FAIL":
            print(f"  FAIL {r.name}: {r.detail}")
    return 1 if runner.failed else 0


if __name__ == "__main__":
    sys.exit(main())
