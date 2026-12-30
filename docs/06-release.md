# Hermes Client — Packaging, Releases and Signed Auto-Update

| Field | Value |
|---|---|
| Document | 06-release |
| Status | Implemented for Windows x86_64 (installer, portable zip, self-update). Signing key configured (key id `4BC4190277EFF9DF`). Linux/macOS packaging not started. |
| Date | 2026-12-10 |
| Scope | Windows packaging, release workflow, update manifest format, signing key management, update client behaviour |
| Code | `packaging/windows/hermes.nsi`, `scripts/package-windows.ps1`, `crates/hermes-update`, `.github/workflows/{ci,release}.yml`, Settings → About & updates (`crates/hermes-app/src/ui/settings_pages/about.rs`, `src/services/updates.rs`) |

This document resolves open decisions 6 and 7 of `01-architecture.md` §10.2 for Windows: NSIS for
the installer, and our own Ed25519 (minisign-format) manifest for updates.

---

## 1. Packages

Every release publishes, for `windows-x86_64`:

| Asset | Contents |
|---|---|
| `HermesClient-<version>-windows-x86_64-setup.exe` | NSIS installer. Per-user install (no administrator rights) to `%LOCALAPPDATA%\Programs\Hermes Client`, Start menu shortcut, uninstaller registered in *Apps & features* (HKCU). English and Brazilian Portuguese UI (follows the Windows display language). |
| `HermesClient-<version>-windows-x86_64-portable.zip` | `hermes.exe`, `portable.txt`, `LICENSE.txt`, `NOTICE.txt`. Data lives next to the executable (`data\`, `config\`, `cache\`) like every install; `portable.txt` only tells the updater to swap `hermes.exe` in place. Copies from older versions that kept `config`/`cache` inside `.\data` keep that layout. |
| `latest.json`, `latest.json.minisig` | Signed update manifest (§3). |
| `SHA256SUMS.txt` | SHA-256 of the packages, for manual verification. |

**User data** lives next to `hermes.exe` by default (`data\`, `config\`, `cache\` and the `hermes.toml`
bootstrap file; `docs/01-architecture.md` §5.1), or in `%LOCALAPPDATA%\HermesClient` /
`%APPDATA%\HermesClient` (older installs that kept that location, or an install folder that is not
writable such as `Program Files`), or in a folder the user chose. The installer, the self-update
(silent installer or portable swap: only `hermes.exe`, `hermes.exe.old` and `hermes.exe.new` are
written or removed) and the uninstaller never delete it. The uninstaller removes only the files it
installed (`hermes.exe`, `LICENSE.txt`, `NOTICE.txt`, `uninstall.exe`, the shortcut and the
registry keys); when `data\instances` exists next to `hermes.exe` it asks *Also delete your
instances, worlds, settings and cache?* (default **No**; `/S` silent uninstalls always keep them) and,
only on Yes, deletes `data\`, `config\`, `cache\` and `hermes.toml` in the install folder. Data in
the OS folders or a custom folder is never deleted. The install folder itself is removed only when
empty.

### 1.1 Tooling and licenses

| Tool | License | Use |
|---|---|---|
| [NSIS 3](https://nsis.sourceforge.io/) | zlib/libpng (permissive; the generated installer carries no license obligation) | Installer (`packaging/windows/hermes.nsi`) |
| [`winresource`](https://crates.io/crates/winresource) | MIT | Build dependency of `hermes-app`: embeds `assets/branding/hermes.ico` and version info in `hermes.exe` |
| `ed25519-dalek` (BSD-3-Clause), `blake2`, `base64`, `semver`, `getrandom` (MIT/Apache-2.0) | permissive | `hermes-update` |

WiX was not chosen: WiX v6 adds the *Open Source Maintenance Fee* for commercial users, and MSI
per-user installs are more awkward than NSIS' `RequestExecutionLevel user`. `cargo-packager`
would also work (it drives NSIS), but a plain `.nsi` keeps full control of the silent-update path.

### 1.2 The executable

- Release builds on Windows use the GUI subsystem (`#![windows_subsystem = "windows"]` in
  `crates/hermes-app/src/main.rs`): no console window. Debug builds keep the console.
- `crates/hermes-app/build.rs` embeds the icon and the version resource on Windows targets. It needs
  the Windows SDK resource compiler (`rc.exe`, installed with the MSVC build tools). A missing
  compiler is only a build warning locally; the packaging script sets `HERMES_REQUIRE_RESOURCES=1`
  so release builds fail instead of shipping an icon-less executable.
- `assets/branding/hermes.ico` (16–256 px) is generated from `logo-256.png` by
  `python scripts/make-icon.py` (Pillow) and committed.

### 1.3 Building locally

```powershell
winget install NSIS.NSIS                    # or: choco install nsis
pwsh scripts/package-windows.ps1            # cargo build --release + zip + installer into .\dist
pwsh scripts/package-windows.ps1 -SkipInstaller   # zip only (no NSIS needed)
```

Options: `-Version` (defaults to `[workspace.package] version`), `-OutDir`, `-Target`,
`-Makensis <path>`, `-SkipBuild`. The script prints the SHA-256 of every package.

Installer command line (standard NSIS): `/S` silent, `/D=<dir>` install directory (must be last).
Hermes adds `/RELAUNCH`: start the launcher after a successful install (used by self-update).
Uninstaller: `uninstall.exe` (`/S` for silent).

---

## 2. Release process

1. Bump `version` in the root `Cargo.toml` (`[workspace.package]`), run the tests, merge.
2. Tag and push: `git tag v1.0.0 && git push origin v1.0.0`. A tag with a pre-release suffix
   (`v0.3.0-beta.1`) publishes a GitHub *pre-release* on the `prerelease` update channel.
3. `.github/workflows/release.yml` (Windows runner, GitHub environment **`production`**):
   1. checks that the tag equals the Cargo version and that the `production` environment defines
      the required secrets (below), before the long build;
   2. runs the tests, builds the installer and the portable zip (`scripts/package-windows.ps1`) with
      the Microsoft client ID and the CurseForge API key baked in (`HERMES_BUILD_*`, read with
      `option_env!`);
   3. creates a **draft** release whose notes come from `scripts/release-notes.ps1` (the `feat`,
      `fix` and `perf` commit subjects since the previous tag) and uses them as the manifest notes;
      write those subjects for users, because the launcher shows them;
   4. writes `latest.json` with `hermes-release manifest` (sizes and SHA-256 computed from the files);
   5. signs it with `hermes-release sign --key-env HERMES_UPDATE_SIGNING_KEY --expect-pubkey crates/hermes-update/keys/release.pub`
      (refuses a secret that does not match the committed public key) and verifies the result;
   6. uploads everything and publishes the release (`--latest` for stable releases).
4. Edit the release notes on GitHub if needed (the launcher keeps showing the signed manifest notes).

Secrets of the `production` environment (*Settings → Environments → production*). The first two
hold the same values as the local `.env`:

| Secret | Required | Use |
|---|---|---|
| `HERMES_MSA_CLIENT_ID` | yes | Microsoft Entra application ID baked into the binary (`HERMES_BUILD_MSA_CLIENT_ID`) |
| `HERMES_CURSEFORGE_API_KEY` | yes | CurseForge API key baked into the binary (`HERMES_BUILD_CURSEFORGE_API_KEY`) |
| `HERMES_UPDATE_SIGNING_KEY` | yes | minisign secret key that signs `latest.json` (§5) |
| `HERMES_MSA_SCOPE` | no | OAuth scope override (`HERMES_BUILD_MSA_SCOPE`) |

Values baked into the binary can be extracted from it by anyone; this is expected for a public
OAuth client ID and an application API key, and the runtime variables of `.env` still override them. **Do not** edit `latest.json` by hand: any change
   breaks its signature and clients will reject it (re-run the workflow instead).

Self-update always comes from GitHub Releases. Clients on the stable channel read `https://github.com/BrunoMoraes-Z/HermesClient/releases/latest/download/latest.json`
(GitHub's *latest* release never points to a pre-release or a draft). The pre-release channel
lists releases through the GitHub REST API and takes the highest SemVer that publishes both
manifest files.

### 2.1 CI

`.github/workflows/ci.yml` runs on pushes to `main` and on pull requests:

- Windows: `cargo fmt --all --check`,
  `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  `cargo test --workspace --lib --tests --locked`;
- Linux and macOS: `cargo check --workspace --all-targets` (non-blocking portability signal);
- `cargo deny check licenses` against `deny.toml`.

The toolchain comes from `rust-toolchain.toml` (`rustup toolchain install` with no arguments).

---

## 3. Update manifest

`latest.json` (UTF-8 JSON, schema 1; unknown fields are ignored):

```json
{
  "schema": 1,
  "version": "0.2.0",
  "channel": "stable",
  "pub_date": "2026-12-08T01:37:48Z",
  "expires": "2027-12-08T01:37:48Z",
  "notes": "Markdown release notes",
  "notes_url": "https://github.com/BrunoMoraes-Z/HermesClient/releases/tag/v0.2.0",
  "platforms": {
    "windows-x86_64": {
      "installer": { "url": "https://github.com/.../HermesClient-0.2.0-windows-x86_64-setup.exe", "size": 12345678, "sha256": "<64 lowercase hex>" },
      "portable":  { "url": "https://github.com/.../HermesClient-0.2.0-windows-x86_64-portable.zip", "size": 12345678, "sha256": "<64 lowercase hex>" }
    }
  }
}
```

- `channel` must agree with `version` (`stable` ⇔ no pre-release suffix).
- `expires` is optional (`hermes-release manifest --expires-days N`). When present, clients refuse
  the manifest after that time (freeze-attack protection). The release workflow does not set it
  today, so a stale-but-valid manifest stays installable; consider enabling it once releases are
  frequent.
- Platform ids are `<os>-<arch>` from Rust's `std::env::consts` (`windows-x86_64`, `windows-aarch64`, ...).
- URLs must be `https` (plain `http` only for loopback hosts, used by tests); sizes are capped at 1 GiB.

`latest.json.minisig` is a [minisign](https://jedisct1.github.io/minisign/) signature
(Ed25519, prehashed BLAKE2b-512 `ED` algorithm; legacy `Ed` is also accepted) including the signed
*trusted comment*. Anyone can verify a release with the standard tool:

```sh
minisign -V -p crates/hermes-update/keys/release.pub -m latest.json
```

---

## 4. Update client (`hermes-update`)

1. **Check** — download `latest.json.minisig` (≤ 4 KiB) and `latest.json` (≤ 256 KiB); verify the
   signature with the public key **embedded in the binary** *before* parsing; validate schema,
   channel, expiry, URLs and hashes; compare SemVer with the running version. Only a strictly newer
   version is offered — equal or older versions (downgrades, replayed old manifests) never are, and
   `download`/`apply` re-check this.
2. **Download** — the package for this installation type (installer or portable) goes through
   `hermes-net`'s downloader: size and SHA-256 verified, written atomically, cancellable, progress
   reported. It is staged in `<data root>\updates\` (file name derived from the validated version,
   never from the URL) with a `pending.json` record. A staged update survives restarts.
3. **Apply** ("Restart to update", only when no game is running) — the staged file is hashed again,
   then:
   - **installed copy** (`uninstall.exe` next to `hermes.exe`): run `setup.exe /S /RELAUNCH`
     detached and quit. The installer renames the running `hermes.exe` to `hermes.exe.old`, copies
     the new one (restoring the old one if the copy fails) and relaunches Hermes;
   - **portable copy** (`portable.txt` next to `hermes.exe`): extract only the root `hermes.exe`
     entry of the zip (no other entry is written, so zip-slip is impossible) to `hermes.exe.new`,
     swap it in (the running executable is renamed to `hermes.exe.old`), start it and quit. If the
     swap or the start fails, the previous executable is put back;
   - **other copies** (e.g. `cargo run`): updates are checked and shown with a link to the release
     page, never applied.
4. **Next start** — `hermes.exe.old`/`.new` leftovers and installed packages are removed.

Settings → *About & updates*: current version, *Check now*, status/progress, release notes,
*Restart to update*, *Check for updates automatically* (startup + hourly, default on), and the
channel (*Stable* / *Pre-release*). Preferences are stored in `config.toml`:

```toml
[updates]
auto_check = true
channel = "stable"   # or "prerelease"
```

Errors are localized (`update-*` ids in `crates/hermes-update/locales/`). No telemetry is sent:
the only requests are the manifest (and, for the pre-release channel, the GitHub releases API)
and the package download.

Limitations: no Authenticode signature yet (SmartScreen will warn on the first download; see
`01-architecture.md` §9.5). Rollback covers failures while swapping or starting the new
executable; the previous executable is deleted once the new version has opened its window, so a
version that crashes later must be fixed by installing the previous release manually (until it
starts, `hermes.exe.old` can be renamed back by hand).

---

## 5. Signing key

The update key is an Ed25519 key pair in minisign format. **The secret key never enters the
repository**; only the public key is committed. Builds from a tree without a public key have
self-update disabled (the settings page says so) and the release workflow refuses to publish.

### 5.1 One-time setup (maintainer)

1. Generate the key **outside** the repository (the tool refuses a folder inside a git work tree):

   ```sh
   cargo run -p hermes-update --bin hermes-release -- keygen --out-dir ~/hermes-keys
   ```

   This writes `hermes-update.key` (secret, unencrypted minisign format) and `hermes-update.pub`.
   `minisign -G -W` produces a compatible key pair as well.
2. Commit the public key: replace the contents of `crates/hermes-update/keys/release.pub` with the
   two lines of `hermes-update.pub`.
3. Add the secret to the `production` environment: GitHub → *Settings → Environments → production
   → Add environment secret*, name `HERMES_UPDATE_SIGNING_KEY`, value = the full contents of
   `hermes-update.key` (or `gh secret set HERMES_UPDATE_SIGNING_KEY --env production < hermes-update.key`).
   Consider adding a deployment-tag rule (`v*`) to the environment so only tag builds can use it.
4. Keep an offline backup of `hermes-update.key` (e.g. a password manager) and delete other copies.

### 5.2 Rotation and compromise

Clients trust exactly the embedded public key. To rotate: generate a new pair, ship a release
signed with the **old** key whose binary embeds the **new** public key, then switch the secret.
Clients that skip that release can no longer verify updates and must reinstall manually. If the
secret leaks, rotate immediately and announce it; consider setting `expires` on manifests to
limit how long a malicious manifest signed with a leaked key stays acceptable.

`HERMES_UPDATE_PUBKEY` (environment variable at build time) overrides the committed key — useful
for forks and for testing a full update round trip with a throwaway key.

### 5.3 Testing an update locally

1. Generate a throwaway key pair outside the repository and build two versions with
   `HERMES_UPDATE_PUBKEY` set to its public key (bump the version for the second build).
2. Package the newer one (`scripts/package-windows.ps1`), run `hermes-release manifest` and
   `hermes-release sign --key-file <throwaway.key>`.
3. Serve the files over HTTPS (or point a test build's `ReleaseEndpoints` at a loopback server) and
   check for updates from the older build.

The automated tests (`cargo test -p hermes-update --lib --tests`) cover the same flow against a
local fake server with a key pair generated in the test: tampered/unsigned/foreign-key manifests,
downgrades, channel rules, expiry, hash mismatch, staging, the portable swap with rollback and
zip-slip entries.
