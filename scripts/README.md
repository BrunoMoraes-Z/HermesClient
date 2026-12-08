# Scripts

## `package-windows.ps1`

Builds the Windows release packages into `dist/`: the NSIS installer
(`HermesClient-<version>-windows-x86_64-setup.exe`, per-user, no admin) and the portable zip. Needs
NSIS 3 for the installer (`winget install NSIS.NSIS`); `-SkipInstaller` builds only the zip. Used by
`.github/workflows/release.yml`; details in [`docs/06-release.md`](../docs/06-release.md).

```
pwsh scripts/package-windows.ps1 [-Version 0.2.0] [-SkipBuild] [-SkipInstaller] [-Makensis <path>]
```

## `make-icon.py`

Regenerates `assets/branding/hermes.ico` (16–256 px; embedded in `hermes.exe` and the installer)
from `assets/branding/logo-256.png`. Needs Pillow. The `.ico` is committed, so run it only when the
logo changes: `python scripts/make-icon.py`.

## `curseforge_smoke.py`

Smoke test that checks whether a CurseForge API key works for every endpoint the launcher uses
(`crates/hermes-platforms/src/curseforge.rs` and `src/pack/curseforge.rs`). Python 3.10+, standard
library only: no installs needed.

### Running

1. Put the key in the repository `.env` (copy `.env.template` if needed; `.env` is git-ignored):

   ```
   HERMES_CURSEFORGE_API_KEY=your-key-here
   ```

   An environment variable with the same name takes precedence over `.env`.

2. Run from the repository root:

   ```
   python scripts/curseforge_smoke.py
   ```

The key is never printed, logged or written: the script only reports where it was found and its
length, and only sends it to `api.curseforge.com` (CDN downloads go out without it).

Exit codes: `0` everything passed or was skipped, `1` at least one check failed, `2` key missing or
bad arguments, `3` the offline MurmurHash2 self-check failed.

### Options

| Flag | Meaning |
| --- | --- |
| `--game-version 1.20.1` | Filter searches/file listings by Minecraft version. |
| `--loader forge\|fabric\|quilt\|neoforge` | `modLoaderType` filter (1/4/5/6). The API only accepts it together with `--game-version`. |
| `--max-pack-mb 30` | Largest modpack zip check 8 may download (default 30 MB). |
| `--download-all` | Check 8 also downloads every resolvable pack file and verifies sha1 (slow; prints an estimate first). |
| `--keep` | Keep the temporary download folder (deleted by default). |
| `--verbose` | Print every request URL (never the key). |
| `--self-check-only` | Only run the offline MurmurHash2 self-check. |

### What each check means

Before any network call, the script verifies its MurmurHash2 implementation against the vectors from
`crates/hermes-platforms/src/hashes.rs` (empty file fingerprint `1540447798`, seed-0 vectors,
whitespace stripping, and a byte-wise reference implementation).

| # | Endpoint(s) | What a PASS means |
| --- | --- | --- |
| 1 | `GET /v1/games/432` | The key is accepted. A 401/403 here skips everything else. |
| 2 | `GET /v1/categories?gameId=432` (+ `classId=4471`, `classId=6`) | Category filters in the browse UI work. |
| 3 | `GET /v1/mods/search` (modpacks, popularity) | Modpack browsing works; lists name, id, downloads and whether `logo.thumbnailUrl` is present. |
| 4 | `GET /v1/mods/search` (mods, `searchFilter=jei`, `modLoaderType`) | Text search plus loader filter work. Defaults to Forge 1.20.1 when no flags are given. |
| 5 | `GET /v1/mods/{id}`, `GET /v1/mods/{id}/files` | Project page and file list work; picks the latest client (non-server) file of the top modpack. |
| 6 | `GET /v1/mods/{id}/files/{fileId}/download-url` | Download URL lookup works. A null URL is not a failure: it means the author blocked third-party distribution and the launcher uses its manual download flow. |
| 7 | CDN download + `POST /v1/fingerprints/432` | A small mod jar (< 5 MB) downloads, its sha1 matches `hashes`, the local fingerprint matches `fileFingerprint`, and the fingerprint lookup returns an exact match (used to identify existing mods). |
| 8 | Modpack zip + `POST /v1/mods/files` + `POST /v1/mods` | What modpack import does: downloads a pack zip under `--max-pack-mb`, reads `manifest.json` with zip-slip/size checks, resolves all files in batches and reports how many have a download URL, how many are blocked (manual download) and the total size. SKIP if no pack under the limit was found. |

A default run makes roughly 15 API requests and 2 downloads (one small jar and one modpack zip).
