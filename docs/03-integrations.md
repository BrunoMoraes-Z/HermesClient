# 03 — External integrations

> **Project:** Hermes Client — Minecraft: Java Edition launcher for desktop (Rust + GPUI)
> **Phase:** technical documentation, with the first integrations implemented (`hermes-auth`, `hermes-meta`, `hermes-platforms`, `hermes-store`)
> **Scope of this document:** every integration with third-party services: Microsoft/Xbox/Minecraft authentication, skins and capes, Mojang version metadata, mod loaders, content platforms (Modrinth, CurseForge, Technic, FTB, ATLauncher), mod updates, caching, rate limiting and compliance.
> **Last revised:** 2026-12-07

Conventions:

- **[to be confirmed]** marks information that is not officially documented, obtained from community documentation (minecraft.wiki / the former wiki.vg), from other launchers' source code (mainly Prism Launcher) or that may have changed. Validate against the real API before implementing.
- JSON snippets are illustrative, abbreviated with `…`.
- "Prism" = Prism Launcher (GPL-3.0). We use its behavior as a reference, but **we do not copy code**. Copying GPL code would force Hermes to adopt a compatible license.
- "Implemented" notes point to the crate that already does it; everything else is still a design.

---

## Contents

1. [Microsoft accounts](#1-microsoft-accounts)
2. [Skins and capes](#2-skins-and-capes)
3. [Version metadata (Mojang)](#3-version-metadata-mojang)
4. [Mod loaders](#4-mod-loaders)
5. [Content platforms](#5-content-platforms)
6. [Mod updates](#6-mod-updates)
7. [Caching, rate limiting, User-Agent, compliance and offline mode](#7-caching-rate-limiting-user-agent-compliance-and-offline-mode)
8. [Endpoint summary table](#8-endpoint-summary-table)
9. [Open decisions](#9-open-decisions)
10. [References](#10-references)

---

## 1. Microsoft accounts

### 1.1 Chain overview

Since 2020–2022, Minecraft: Java Edition only authenticates Microsoft accounts (MSA). Legacy Mojang accounts were migrated and the Yggdrasil endpoint (`authserver.mojang.com`) was shut down for login. The full chain is:

```
[User] --OAuth 2.0--> Microsoft Identity Platform (Entra ID, tenant "consumers")
      => MSA access_token (+ refresh_token)
  --> Xbox Live user.auth (RPS ticket)          => XBL user token + uhs (user hash)
  --> XSTS authorize (RP = rp://api.minecraftservices.com/) => XSTS token
  --> api.minecraftservices.com/authentication/login_with_xbox => Minecraft access_token (≈24 h)
  --> /entitlements/mcstore                     => game ownership
  --> /minecraft/profile                        => UUID, name, skins, capes
```

The **Minecraft access token** (JWT, `expires_in` = 86400 s) is what goes to the game in `--accessToken`, together with `--uuid`, `--username` and `--userType msa`.

**Implemented** in `crates/hermes-auth` (`AccountManager`): browser login (authorization code + PKCE with a `127.0.0.1` loopback), device code login, the Xbox/XSTS/Minecraft chain, entitlements and profile, offline accounts and skins/capes. All service base URLs are configurable (`Endpoints`) so tests run against a local fake server.

### 1.2 Registering the application in Microsoft Entra ID (Azure)

Steps (Azure portal → *Microsoft Entra ID* → *App registrations* → *New registration*):

| Field | Recommended value | Note |
|---|---|---|
| Supported account types | **Personal Microsoft accounts only** | Community documentation says the tenant must be `consumers`. With `common` or a tenant ID errors occur, and work/school (Entra ID) accounts cannot log in to Minecraft. |
| Platform | **Mobile and desktop applications** | It is a public client: **there is no client secret**. Never create or embed a secret. |
| Redirect URI | `http://127.0.0.1` and/or `http://localhost` | For loopback, Microsoft accepts any port at runtime, and the redirect URI restrictions documentation recommends `127.0.0.1` over `localhost`. Validate against the real registration **[to be confirmed]**. |
| Allow public client flows | **Yes** | Required for the *device code flow*. |
| API permissions | `XboxLive.signin` and `offline_access` | `XboxLive.signin` does not show up as a regular Graph delegated permission. It is requested via `scope` at runtime. |

#### 1.2.1 Mandatory approval by Mojang/Microsoft (critical point)

- Entra ID apps **created from May 2023 onwards** need **manual approval** to access the Minecraft API. The request is made through the **`https://aka.ms/mce-reviewappid`** form, providing the *Client ID* and *Tenant ID* (sources: minecraft.wiki, *Microsoft authentication*; `minecraft-launcher-lib` documentation; HeliosLauncher PR).
- Without approval the whole Microsoft/Xbox/XSTS flow works, but `login_with_xbox` returns **HTTP 403**. Developers report the message *"Invalid app registration, see aka.ms/AppRegInfo"* (Microsoft Q&A).
- Community reports mention up to ~24 h of propagation **after** approval. There is no public SLA for the review, which may take weeks or be denied **[to be confirmed]**.
- Hermes must never reuse other launchers' client IDs, neither Prism's (`c36a9fb6-…`, granted under the Microsoft Identity Platform terms) nor the official launcher's (`00000000402b5328`, used by old libraries with the `login.live.com` flow). That violates the terms of use and can lead to revocation. The same applies to other launchers' CurseForge keys (§5.2, §7.4).
- **Status (2026-12):** the project's own Entra application (personal Microsoft accounts, public client) **has been registered**, and Mojang approval **has been requested** through the form; the request is **pending**. Its client ID is not committed to the repository: it is supplied locally through `HERMES_MSA_CLIENT_ID` (§7.4).
- During development, before approval: (a) work with offline accounts and mocks of `api.minecraftservices.com` (the `hermes-auth` tests already use a fake server); (b) developers supply their own (approved) client ID through `HERMES_MSA_CLIENT_ID`, never hard-coded in the public repository. Without it, `AuthConfig::microsoft_available()` is `false` and Microsoft login returns `AuthError::MicrosoftUnavailable`.

> **Planning consequence:** client ID approval is on the **critical path** of the release. It has already been requested; until it is granted, `login_with_xbox` returns 403 with the project's ID. The form presumably expects a project name, website/page and published privacy policy **[to be confirmed which fields the form requires]**.

### 1.3 OAuth 2.0 flows

Endpoints (Microsoft Identity Platform v2, `consumers` tenant):

- Authorization: `https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize`
- Token: `https://login.microsoftonline.com/consumers/oauth2/v2.0/token`
- Device code: `https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode`

**Scopes:** `XboxLive.signin offline_access`. `offline_access` is what makes the server issue a `refresh_token`. Prism uses the spelling `XboxLive.SignIn XboxLive.offline_access`. Both appear in practice. **Implemented:** the default is the form documented on minecraft.wiki (`XboxLive.signin offline_access`, `hermes_auth::MSA_SCOPE`), and it can be overridden with the **`HERMES_MSA_SCOPE`** environment variable (whitespace-normalized) because some app registrations require the `XboxLive.SignIn XboxLive.offline_access` form **[to be confirmed whether there is a functional difference]**.

#### 1.3.1 Authorization Code + PKCE with loopback (recommended main flow)

1. Generate `code_verifier` (43–128 random characters), `code_challenge = BASE64URL(SHA256(verifier))` and a random `state`.
2. Start an ephemeral HTTP server on `127.0.0.1:<free port>`, loopback only, with a ~5 min timeout (implemented: `AuthConfig::loopback_timeout`, 5 min).
3. Open the system browser at:
   ```
   GET /consumers/oauth2/v2.0/authorize
     ?client_id=<CLIENT_ID>
     &response_type=code
     &redirect_uri=http://127.0.0.1:<port>
     &scope=XboxLive.signin%20offline_access
     &code_challenge=<challenge>&code_challenge_method=S256
     &state=<state>
     &prompt=select_account
   ```
   `prompt=select_account` makes adding several accounts easier.
4. Receive `?code=…&state=…` on the loopback, validate `state`, reply with a "you can close this tab" HTML page and shut the server down.
5. Exchange the code:
   ```
   POST /consumers/oauth2/v2.0/token   (application/x-www-form-urlencoded)
   client_id=…&grant_type=authorization_code&code=…&redirect_uri=…&code_verifier=…&scope=XboxLive.signin offline_access
   ```

**System browser vs. embedded webview.** GPUI has no webview. Embedding one via `wry` would require WebView2/WebKitGTK and window coupling. Moreover, the IETF recommendation (RFC 8252) is to use the system browser, which reuses the already-authenticated session and is more trustworthy for the user. **Recommendation (implemented): system browser + loopback.** No webview.

#### 1.3.2 Device Code (alternative flow)

Useful when there is no local browser (SSH, Steam Deck in game mode) or the loopback is blocked by a firewall/antivirus.

```
POST /consumers/oauth2/v2.0/devicecode   client_id=…&scope=XboxLive.signin offline_access
→ { "device_code": "…", "user_code": "ABCD-EFGH", "verification_uri": "https://www.microsoft.com/link",
    "expires_in": 900, "interval": 5, "message": "…" }

loop every `interval` s:
POST /consumers/oauth2/v2.0/token
  grant_type=urn:ietf:params:oauth:grant-type:device_code&client_id=…&device_code=…
  → error "authorization_pending" (keep going) | "slow_down" (+5 s to the interval)
  → "authorization_declined" | "expired_token" (abort) | 200 with tokens
```

The UI shows the `user_code` in large type, with a "copy" button and a clickable link, plus an optional QR code. Requires *Allow public client flows* in the registration.

**Decision (implemented):** PKCE+loopback as the default, device code as the "Sign in on another device" option.

### 1.4 Xbox Live → XSTS → Minecraft

**(a) Xbox Live user token**

```
POST https://user.auth.xboxlive.com/user/authenticate
Content-Type: application/json   Accept: application/json
{
  "Properties": { "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": "d=<MSA access_token>" },
  "RelyingParty": "http://auth.xboxlive.com",
  "TokenType": "JWT"
}
→ { "IssueInstant": "…", "NotAfter": "…", "Token": "<XBL>", "DisplayClaims": { "xui": [ { "uhs": "<userhash>" } ] } }
```

The `d=` prefix is required for tokens obtained with an own (Entra) client ID.

**(b) XSTS**

```
POST https://xsts.auth.xboxlive.com/xsts/authorize
{
  "Properties": { "SandboxId": "RETAIL", "UserTokens": ["<XBL>"] },
  "RelyingParty": "rp://api.minecraftservices.com/",
  "TokenType": "JWT"
}
→ 200 { "Token": "<XSTS>", "DisplayClaims": { "xui": [ { "uhs": "…" } ] } }
→ 401 { "Identity": "0", "XErr": 2148916233, "Message": "", "Redirect": "https://start.ui.xboxlive.com/…" }
```

Check that the XSTS `uhs` matches the one from step (a).

**(c) Minecraft login**

```
POST https://api.minecraftservices.com/authentication/login_with_xbox
{ "identityToken": "XBL3.0 x=<uhs>;<XSTS>" }
→ { "username": "<internal uuid, not the player name>", "access_token": "<MC JWT>", "token_type": "Bearer", "expires_in": 86400, … }
```

This endpoint has an aggressive rate limit (HTTP 429 on repeated logins) **[to be confirmed: the limit]**. Never retry in a loop: use backoff and reuse the valid token.

**(d) Entitlements (ownership)**

```
GET https://api.minecraftservices.com/entitlements/mcstore     Authorization: Bearer <MC token>
→ { "items": [ { "name": "product_minecraft", "signature": "<JWT>" }, { "name": "game_minecraft", "signature": "…" } ],
    "signature": "<JWT>", "keyId": "1" }
```

- An empty `items` list indicates, in principle, that the account does not own the game.
- **Xbox/PC Game Pass** subscribers may show up with different items (e.g. `product_game_pass_pc`/`product_game_pass_ultimate`) or even with an empty list, depending on the period and license type **[to be confirmed: current names]**. There is also `/entitlements/license?requestId=<uuid>`, used by the official launcher **[to be confirmed; undocumented]**.
- The response is signed (JWT). Validating the signature with Mojang's public key is optional for a launcher, since the session server validates anyway.

**(e) Profile**

```
GET https://api.minecraftservices.com/minecraft/profile     Authorization: Bearer <MC token>
→ 200 { "id": "<uuid without dashes>", "name": "Player", "skins": [ … ], "capes": [ … ] }
→ 404 { "error": "NOT_FOUND", "errorMessage": "…" }  // account without a Java profile
```

**"Can play online" criterion (recommended):** profile `200` **and** (non-empty entitlements **or** existing profile). In practice, an existing profile is the most reliable signal. `404` on the profile with entitlements present means "bought but has not chosen a name yet": guide the user to open the official launcher/minecraft.net once to choose the name. The profile can also be created via `POST /minecraft/profile` with `{"profileName": "…"}` **[to be confirmed whether it is worth implementing]**.

### 1.5 XSTS errors and friendly messages

The domain crate returns typed errors (`AuthError`, carrying `XboxError`/`XboxErrorKind`) that implement `hermes_core::Localize`; the texts live in `crates/hermes-auth/locales/{en-US,pt-BR}/hermes-auth.ftl`. The suggested messages below are the en-US wording.

| XErr | Meaning (community) | Suggested message (en-US) | UI action |
|---|---|---|---|
| 2148916227 | Account banned from Xbox | "This Microsoft account has been suspended from Xbox services and cannot sign in to Minecraft." | Link to Xbox support |
| 2148916233 | Microsoft account without an Xbox profile | "Your Microsoft account doesn't have an Xbox profile yet. Create one for free and try again." | Button to `Redirect` (or `https://www.xbox.com/live`) |
| 2148916235 | Country without Xbox Live, or blocked | "Xbox Live isn't available in your account's country/region." | — |
| 2148916236 | Adult verification required (South Korea) | "The account's age must be verified on the Xbox website." | Link |
| 2148916237 | Age verification (South Korea) **[to be confirmed]** | same | Link |
| 2148916238 | Under-18 account outside a Family group | "Accounts of minors must be added to a Microsoft Family group by an adult." | Link to `https://account.microsoft.com/family` |
| 2148916262 | Invalid request / expired XBL token | "Temporary failure signing in to Xbox. Please try again." | Redo from the MSA refresh |

Notes:

- According to minecraft.wiki, **2148916238 only occurs with own (Entra) client IDs**, not with the official launcher's. For minors the message should be instructive: the adult adds the child to the Family group and adjusts the multiplayer permissions.
- Other errors to map: `login_with_xbox` → 403 (app not approved; **a message for the developer**, not the end user — this is the current state with the project's pending ID), 429 (rate limit), 5xx. Network: DNS/TLS/timeout. OAuth: `invalid_grant` on refresh (session revoked or password changed) → ask for a new login.
- The codes are in decimal form (2148916233 = `0x8015DC09`). Log both.

### 1.6 Token refresh and lifecycle

| Token | Typical validity | Strategy |
|---|---|---|
| MSA access token | ~1 h | Do not persist. Obtain via refresh when needed. |
| MSA refresh token | Long-lived (consumer: sliding window, up to ~90 days of inactivity) **[to be confirmed]**; **rotates** on every use | **Persist in the encrypted vault** (§1.8). Always replace it with the new token returned. |
| XBL / XSTS | Hours to days (`NotAfter` in the response) | In-memory cache. Optionally persisted with `NotAfter`. |
| Minecraft access token | 24 h (`expires_in`) | **Persist in the encrypted vault** with `expires_at` (decision, §1.8). Renew when it is about to expire. |

Algorithm when launching the game (implemented as `AccountManager::ensure_fresh`):

1. If the MC token is valid for at least the refresh margin, use it. The implemented default margin is **5 min** (`AuthConfig::refresh_margin`); an earlier draft proposed ~1 h, and `02-sandbox.md` §7.2 discusses a larger margin for long sessions.
2. Otherwise run `refresh_token` → XBL → XSTS → `login_with_xbox` → profile (the profile is updated opportunistically).
3. If the refresh fails with `invalid_grant`, mark the account as "requires new login" and offer launching **offline** with the same name, if the §1.9 policy allows it.
4. No network: if there is still a valid MC token, allow it; otherwise offer offline play (singleplayer). Servers with `online-mode=true` will refuse.

One concurrent refresh per account: a per-account mutex, so the rotating refresh token is not "burned" by two simultaneous requests.

### 1.7 Multiple accounts

- Model: `Account { local id (uuid v4), kind (MSA | Offline), profile (MC uuid, name, skin/cape cache), status (Ok | Expired | RequiresLogin | NoGame | Error), last_used }`. Secrets live **outside** this file (see 1.8).
- One account is the **default**. Each instance may have a preferred account (override), as in Prism.
- When adding an account, `prompt=select_account` avoids silently reusing the browser session.
- Deduplication by MC profile UUID. Adding the same account twice updates the existing tokens.
- Removing an account: delete its secrets from the vault and its skin cache. Optionally guide the user to revoke the app at `account.live.com/consent/Manage` **[to be confirmed: URL]**.

### 1.8 Secure storage

- `keyring` crate (Rust): Windows Credential Manager, macOS Keychain, Linux Secret Service (GNOME Keyring/KWallet via D-Bus).
- **Size limit on Windows:** a generic credential blob holds at most **2560 bytes** (`CRED_MAX_CREDENTIAL_BLOB_SIZE`). The MSA refresh token plus the Minecraft JWT can exceed that together. Strategies:
  1. One entry per secret (`hermes:<account>:msa_refresh`, `hermes:<account>:mc_token`), each below the limit; **or**
  2. **(recommended, implemented)** generate a random 256-bit key stored in the keyring and encrypt a vault file holding every secret. Works the same on all 3 OSes and is not affected by size limits.
- **Implemented** in `crates/hermes-store` (`VaultStore`): `secrets.vault` in the data folder, encrypted with **XChaCha20-Poly1305**; only the 256-bit master key lives in the OS keyring (service `HermesClient`, entry `vault-master-key`). `KeyringStore` (one entry per key) and an in-memory store exist for other uses and tests. `hermes-auth` only defines the `TokenStore` contract; the app bridges it to the vault. Keys: `hermes:<account>:msa_refresh` and `hermes:<account>:mc_token`. A missing master key or tampered file surfaces as a typed error (`store-secret-vault-lost`), never as silent data loss.
- **Decision: the Minecraft session token is stored in the encrypted vault**, alongside the refresh token (never in plain-text files, never in logs). The public API only hands it out as `SecretString` inside `MinecraftSession`; the MSA refresh token is never exposed by the public API.
- Linux without Secret Service (minimal WMs, Flatpak without the portal): fall back to an encrypted file with a key derived from a master password (Argon2id), or a `0600` file **with an explicit warning in the UI**. Never silent.
- Never log tokens. Mask them in logs, crash reports and "copy launch command" (`hermes_core::SecretString`, `LaunchPlan::display_command()`).
- Note: the access token goes on the JVM command line (`--accessToken`) and is visible to other processes of the same user. This is a limitation of the game, also present in the official launcher. Document it for the user.

### 1.9 Offline account

**Offline UUID:** the vanilla server (`online-mode=false`) computes the UUID with Java's `UUID.nameUUIDFromBytes(("OfflinePlayer:" + name).getBytes(UTF_8))`, i.e.:

- MD5 of the UTF-8 bytes of `"OfflinePlayer:<name>"` **without a namespace** (unlike an RFC 4122 v3 UUID, which concatenates a namespace);
- then `byte[6] = (byte[6] & 0x0f) | 0x30` (version 3) and `byte[8] = (byte[8] & 0x3f) | 0x80` (IETF variant).

> Note: the `uuid` crate's `Uuid::new_v3(namespace, name)` requires a namespace and produces a **different** value. The MD5 must be computed directly and the bits adjusted (implemented: `hermes_auth::offline_uuid`).
> Test vector: `OfflinePlayer:Notch` → `b50ad385-829d-3141-a216-7e7d7539ba7f` **[to be confirmed against a Java reference implementation]**.

The name is used exactly as typed: case changes the UUID.

**Name validation:** `^[A-Za-z0-9_]{3,16}$`, the rule for real account names (implemented: `is_valid_offline_name`). The game accepts other offline names, but servers and mods may break. Policy: block names outside the pattern, with an advanced "allow non-standard name" option accompanied by a warning.

**Other offline launch parameters:** `--accessToken` with a dummy value (e.g. `0` or a random UUID), `--userType legacy` (or `mojang` in old versions) **[to be confirmed per version range]**. No official skin: the game shows Steve/Alex based on the UUID hash.

**When to allow offline — options and recommendation:**

| Option | Behavior | Pros | Cons |
|---|---|---|---|
| A — Free | Anyone can create an offline account | Maximum convenience | Makes piracy easier. Can hurt client ID approval and the relationship with Mojang/Microsoft and platforms (CurseForge/Modrinth). Reputational risk. |
| **B — Like Prism (recommended, implemented)** | Offline accounts can only be added/used if there is **at least one MSA account that owns the game** (verified at least once) | Covers mod testing, LAN, offline servers and use without internet for those who bought the game. Aligned with the ecosystem. | Users without a purchase cannot use the launcher. Can be bypassed by a fork, which is acceptable. |
| C — Forbidden | No offline | Maximum compliance | Bad for mod developers and use without internet |

**Recommendation: B** (implemented: `AuthConfig::offline_requires_owned_microsoft`, on by default). Details:

- Ownership is checked when adding the MSA account and revalidated opportunistically. If the last successful check is more than N days old (e.g. 30) and the system is offline, **keep allowing it** (do not punish people without internet).
- If the only MSA account is removed, existing offline accounts become **disabled** (not deleted) until an account with ownership is added.
- Development builds (`dev-offline` compile-time feature flag) may allow offline without an MSA account, **never** in release binaries.

---

## 2. Skins and capes

All calls use `https://api.minecraftservices.com` with `Authorization: Bearer <MC token>`. **Implemented** in `hermes-auth` (`AccountManager::upload_skin` and related, `validate_skin_png`).

### 2.1 Endpoints

| Action | Method and path | Body | Returns |
|---|---|---|---|
| Read profile (skins and capes) | `GET /minecraft/profile` | — | profile |
| Change skin by **file** | `POST /minecraft/profile/skins` | `multipart/form-data`: `variant=classic\|slim`, `file=<PNG>` (`image/png`) | profile |
| Change skin by **URL** | `POST /minecraft/profile/skins` | JSON `{"variant":"slim","url":"https://…/skin.png"}` | profile |
| Reset skin (default) | `DELETE /minecraft/profile/skins/active` | — | profile |
| Activate cape | `PUT /minecraft/profile/capes/active` | JSON `{"capeId":"<cape uuid>"}` | profile. Error 400 "profile does not own cape" if not owned |
| Hide cape | `DELETE /minecraft/profile/capes/active` | — | profile |
| Public textures of any player | `GET https://sessionserver.mojang.com/session/minecraft/profile/<uuid>` (`?unsigned=false` for the signature) | — | `properties[name=textures].value` in Base64 → `textures.SKIN.url` (+ `metadata.model = "slim"`), `textures.CAPE.url` |

Profile response (abbreviated):

```json
{
  "id": "069a79f444e94726a5befca90e38aaf5",
  "name": "Notch",
  "skins": [ { "id": "…", "state": "ACTIVE", "url": "http://textures.minecraft.net/texture/<hash>", "variant": "CLASSIC" } ],
  "capes": [ { "id": "…", "state": "INACTIVE", "url": "http://textures.minecraft.net/texture/<hash>", "alias": "Migrator" } ]
}
```

Notes:

- `variant` is **lowercase when sending** (`classic`/`slim`) and **uppercase in the response** (`CLASSIC`/`SLIM`).
- Upload by URL requires the URL to be publicly reachable by Mojang's servers. Upload by file is the preferred path.
- Rate limits exist (skin changes and session server queries, the latter ~200 req/2 min according to the wiki) **[to be confirmed: skin change limit]**. After changing the skin, the returned profile already reflects the change. No polling needed.
- In game, the new skin only appears after reconnecting or once the game's cache expires. Tell the user in the UI.

### 2.2 Local skin library (UX feature, inspired by Prism)

- The user keeps a local collection (`<data>/skins/<sha1>.png` + `skins.json` with name, variant, date). Apply = upload by file.
- Import from: file, URL, player name (via `api.mojang.com/users/profiles/minecraft/<name>` → UUID → session server) **[to be confirmed: current name→UUID endpoint: `https://api.mojang.com/users/profiles/minecraft/<name>` or `https://api.minecraftservices.com/minecraft/profile/lookup/name/<name>`]**.

### 2.3 Texture cache

- `textures.minecraft.net/texture/<hash>` URLs are **content-addressed** (the hash identifies the image), therefore immutable. Permanent cache in `<cache>/textures/<hash>.png`, no revalidation.
- LRU cleanup by total size (e.g. 50 MB) **[not implemented yet: textures are a few KB each]**.
- Session server requests for third-party avatars (friends/server lists, if any) have a profile cache with a ~10 min TTL, respecting the rate limit.
- Thumbnails (2D head, front body) generated from the texture and cached by `(hash, size, variant)`.

### 2.4 PNG validation before upload

| Rule | Detail |
|---|---|
| Format | Valid PNG (decode with `image`/`png`). Reject APNG or PNGs with inconsistent dimensions. |
| Dimensions | **64×64** (modern format, since 1.8) or **64×32** (legacy, pre-1.8). Other sizes (HD 128×128, etc.) are **not** accepted by Mojang **[to be confirmed whether the API rejects or resizes]**. |
| File size | Keep below ~24 KB **[to be confirmed: real limit]** (implemented check: `MAX_SKIN_BYTES` = 24 KiB). Recompress losslessly (oxipng) if needed. |
| Alpha channel | The base layer must be opaque (the game forces opacity in base regions). Warn if the base has transparency. The overlay layer may have transparency. |
| Variant | The user chooses classic/slim. Suggestion heuristic: if columns x=54–55 on the arm rows (4 px right-arm region) are fully transparent, suggest **slim** **[heuristic, to be validated]**. |

**Legacy 64×32 skins** (for display, the game converts them to 64×64):

1. Copy the first 32 rows into a 64×64 canvas.
2. Generate the left leg and left arm by **mirroring** the right leg and arm faces (for the regions at `y ≥ 48`).
3. Force opaque alpha in base regions and apply the "notch transparency hack" in the hat region: if the hat region has no transparent pixel at all, opaque black pixels become transparent **[to be confirmed: exact rule]**.

The launcher can upload the 64×32 as is (Mojang accepts it) or convert it. Recommendation: **upload as is** and convert only for the preview.

### 2.5 3D preview

#### 2.5.1 Model geometry (units = texture pixels)

| Part | Dimensions (W×H×D) | Base UV origin (64×64) | Overlay UV origin |
|---|---|---|---|
| Head | 8×8×8 | (0, 0) | Hat (32, 0) |
| Torso | 8×12×4 | (16, 16) | Jacket (16, 32) |
| Right arm | **4×12×4 (Steve/classic)** or **3×12×4 (Alex/slim)** | (40, 16) | Sleeve (40, 32) |
| Left arm | same | (32, 48) | Sleeve (48, 48) |
| Right leg | 4×12×4 | (0, 16) | Pants (0, 32) |
| Left leg | 4×12×4 | (16, 48) | Pants (0, 48) |
| Cape | 10×16×1 | own 64×32 texture, front face at (1, 1) | — |

- Each box uses Minecraft's standard "box" UV layout: top/bottom on the upper row, and right/front/left/back on the lower row, with widths derived from W, H and D.
- **Overlay (2nd layer):** the same box **inflated**, by +0.5 px per side on the head and +0.25 px on the torso, arms and legs. Render with alpha test (discard alpha = 0) and **without** back-face culling, so cut-out edges show correctly.
- The elytra uses the cape texture **[out of scope for v1]**.
- UI options: rotate by dragging, toggle overlay, toggle cape, toggle classic/slim, pose (arms still or slightly open), transparent background.

#### 2.5.2 How to render in GPUI

GPUI offers no 3D API nor direct access to the graphics device (the internal backend is Metal on macOS and Blade/Vulkan/DX on the other platforms). Options:

| Option | How | Pros | Cons |
|---|---|---|---|
| **A — Software rasterizer (recommended)** | Minimal Rust rasterizer: ~12 boxes = 72 quads = 144 triangles, perspective/orthographic projection, z-buffer, *nearest* sampling of the 64×64 texture, alpha test. Output: an RGBA buffer (e.g. 256×384 @2x) shown as an image in GPUI (`img()` with an in-memory source / `RenderImage`) **[to be confirmed: exact API of the GPUI version used for dynamic images]**. | Zero heavy dependencies, deterministic, portable, testable with snapshot tests (golden PNGs). Cost on the order of < 1 ms per frame at that size. Reusable to generate thumbnails offline. | Implementing the rasterizer (~300–500 lines). No antialiasing (optional via 2× supersampling). |
| B — wgpu offscreen | Own `wgpu` device, render to a texture, read back to the CPU and hand to GPUI as an image | Real shaders, MSAA, easy to evolve towards elytra/animations | A second GPU device in the process. Readback latency. Bigger binary. May conflict with drivers on weak machines. Overkill for 144 triangles. |
| C — 2D isometric | Compose the 3 visible faces (front, side, top) with affine transforms on the CPU, at a fixed angle | Very simple. Great for thumbnails and lists. | No free rotation. Overlay depth is approximate. |
| D — Integration with GPUI's internal renderer | Custom element with its own primitives | Theoretically the most efficient | Unstable internal API. Would require forking GPUI. **Not recommended.** |

**Recommendation:** **A** for the interactive preview and **C** (or A itself at a fixed angle) for thumbnails and avatars. Isolate rendering in a `hermes-skin-render` crate with no GPUI dependency (input: texture + parameters; output: RGBA), which makes testing and an eventual switch to B easier.

**Implemented (option A):** `crates/hermes-skin-render` (perspective camera, back-face culling of the opaque base layer, z-buffer, perspective-correct nearest sampling, alpha-tested/blended second layer sorted back to front, flat directional shading, optional supersampling). `hermes-app` renders one BGRA frame per animation tick at device resolution into a GPUI `RenderImage` (the previous one is dropped from the atlas). Library tiles use a cached static three-quarter render; avatars paint the 8×8 face + hat with nearest neighbour. Cape textures are fetched with `hermes_auth::TextureCache` (only `textures.minecraft.net/texture/<hash>` URLs, PNG + size validated, cached in `<cache>/textures/<hash>.png`).

---

## 3. Version metadata (Mojang)

**Implemented** in `crates/hermes-meta` (manifest, version JSON, rules, `inheritsFrom` merge, assets, libraries, loader version lists).

### 3.1 Version manifest v2

`GET https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` (the legacy mirror `launchermeta.mojang.com` still answers).

```json
{
  "latest": { "release": "…", "snapshot": "…" },
  "versions": [
    { "id": "1.20.1", "type": "release", "url": "https://piston-meta.mojang.com/v1/packages/<sha1>/1.20.1.json",
      "time": "…", "releaseTime": "2023-06-12T…", "sha1": "<sha1 of the version JSON>", "complianceLevel": 1 }
  ]
}
```

- `type`: `release`, `snapshot`, `old_beta`, `old_alpha`. Pre-releases and release candidates appear as `snapshot`. Experimental versions (e.g. combat tests) are not in the manifest.
- **Numbering change:** since late 2025 Java Edition uses versions in the **year.drop[.hotfix]** format (e.g. `26.1`, `26.1.1`), with snapshots identified differently from `25w14a` **[to be confirmed: exact snapshot ID format in the manifest]**. **Never** compare versions by semantic parsing. Use the **manifest order / `releaseTime`** as the source of truth for "newer than".
- `sha1` lets you verify the downloaded version JSON. `complianceLevel` indicates whether the version supports chat safety features; the official launcher uses that field for warnings.
- Cache: revalidate with `If-Modified-Since`/`ETag` on every start (at most every ~10 min). Version JSONs (addressed by SHA-1) are immutable.

### 3.2 Version JSON (relevant fields)

```json
{
  "id": "1.20.1", "type": "release", "mainClass": "net.minecraft.client.main.Main",
  "arguments": { "game": [ "--username", "${auth_player_name}", { "rules": [ … ], "value": [ … ] } ], "jvm": [ … ] },
  "assetIndex": { "id": "5", "sha1": "…", "size": 0, "totalSize": 0, "url": "…" }, "assets": "5",
  "downloads": { "client": { "sha1": "…", "size": 0, "url": "…" }, "server": { … }, "client_mappings": { … } },
  "javaVersion": { "component": "java-runtime-gamma", "majorVersion": 17 },
  "libraries": [ { "name": "group:artifact:version", "downloads": { "artifact": { "path": "…", "sha1": "…", "url": "…" } }, "rules": [ … ] } ],
  "logging": { "client": { "argument": "-Dlog4j.configurationFile=${path}", "file": { "id": "client-1.12.xml", … } } },
  "minimumLauncherVersion": 21, "releaseTime": "…", "time": "…"
}
```

- **Legacy (< 1.13):** `minecraftArguments` (single string) instead of `arguments`. Native libraries use `natives` + `downloads.classifiers` + `extract.exclude`. Modern versions (1.19+) ship natives as normal libraries with OS/arch `rules`.
- `rules`: `action` allow/disallow with `os.name` (`windows`/`osx`/`linux`), `os.arch`, `features` (`is_demo_user`, `has_custom_resolution`, `has_quick_plays_support`, `is_quick_play_singleplayer` …).
- `inheritsFrom`: used by loader profiles (Fabric, Quilt, modern Forge) to inherit the vanilla version. The launcher performs the *merge* (the child's libraries come first, the child's `mainClass` takes precedence, arguments are concatenated).
- Assets: `assetIndex.url` → `objects: { "<path>": { "hash": "<sha1>", "size": n } }` → `https://resources.download.minecraft.net/<hash[0..2]>/<hash>`. Very old versions (`assets: "legacy"`/`"pre-1.6"`) need `virtual`/`map_to_resources` (copy to `resources/`).
- Libraries: `https://libraries.minecraft.net/`. **Always validate SHA-1.**
- Log4j: versions affected by Log4Shell receive a fixed `logging` in Mojang's own JSON. Honor that field.

### 3.3 Java: `javaVersion` and Mojang's runtime manifest

- Each version JSON has `javaVersion.component` and `majorVersion`. Old versions without the field use **Java 8** (`jre-legacy`).
- Known components: `jre-legacy` (8), `java-runtime-alpha` (16), `java-runtime-beta` (17), `java-runtime-gamma` (17), `java-runtime-gamma-snapshot`, `java-runtime-delta` (21), `java-runtime-epsilon` (25, from 26.1 Snapshot 1 onwards; see `04-java-and-instances.md` §2.1). **Always read it from the JSON. Never hard-code the map** (the `hermes-java` tests include a hypothetical future component to make sure unknown names are handled).
- Runtime index:
  `GET https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json`
  (also on `launchermeta.mojang.com`; the hash in the URL has been fixed for years, but it is an internal detail **[to be confirmed: stability]**).

```json
{
  "windows-x64": {
    "java-runtime-gamma": [ { "availability": { "group": 1, "progress": 100 },
      "manifest": { "sha1": "…", "size": 0, "url": "https://piston-meta.mojang.com/v1/packages/<sha1>/manifest.json" },
      "version": { "name": "17.0.8", "released": "…" } } ]
  },
  "linux": { … }, "linux-i386": { … }, "mac-os": { … }, "mac-os-arm64": { … },
  "windows-x86": { … }, "windows-arm64": { … }, "gamecore": { … }
}
```

- Each runtime's `manifest.json` lists `files: { "<path>": { "type": "file"|"directory"|"link", "executable": bool, "downloads": { "raw": {sha1,size,url}, "lzma": {…} }, "target": "…" } }`. Download `lzma` when present (smaller) and decompress, validate the `raw` SHA-1, apply the executable bit and create symlinks.
- **Gaps:** Mojang does not publish every component for every platform (e.g. `jre-legacy` on `mac-os-arm64` and Linux ARM). Fallback: the **Eclipse Adoptium API** (`https://api.adoptium.net/v3/…`) or Azul Zulu **[to be confirmed: endpoints and licenses]**, plus detection of already-installed JVMs. **Implemented** in `hermes-java` (`RuntimeInstaller`: Mojang with Adoptium fallback, installed under `<data>/java/`).

---

## 4. Mod loaders

Principle: for each loader the launcher needs (1) the list of loader versions compatible with the game version and (2) a "profile" (libraries + mainClass + arguments) to merge with vanilla. **Implemented so far** in `hermes-meta` (`loaders.rs`): version listing for Fabric, Quilt, Forge and NeoForge. Forge/NeoForge installation (official installer with `install_profile.json` and *processors*, run inside the sandbox with networking disabled) is being implemented in `hermes-launch` (`hermes_launch::forge`), which writes the resulting profile back for `hermes-meta` to read.

> **Strategic alternative:** Prism uses its own normalized metadata server (`https://meta.prismlauncher.org/v1/`, generated by the `meta` project), which already resolves Forge/NeoForge/Fabric/Quilt/LiteLoader into a single format. Consuming Prism's meta would save a lot of work, but creates a dependency on third-party infrastructure without an SLA. **It would require asking the Prism team for permission** **[open decision, section 9]**. The alternative is running our own instance of the generator (the `meta` code is open source; check the license).

### 4.1 Fabric — `https://meta.fabricmc.net`

| Endpoint | Use |
|---|---|
| `GET /v2/versions/game` | Supported game versions (`{version, stable}`) |
| `GET /v2/versions/loader` | All loader versions (`{separator, build, maven, version, stable}`) |
| `GET /v2/versions/loader/{game_version}` | Loaders compatible with the game version (includes `intermediary`) |
| `GET /v2/versions/loader/{game_version}/{loader_version}/profile/json` | **Ready-made profile** in version JSON format (`inheritsFrom`, `libraries` with a Maven `url`, `mainClass`) |
| `GET /v2/versions/intermediary/{game_version}` | Intermediary mappings |

Fabric libraries come with `name` + `url` (Maven base, usually `https://maven.fabricmc.net/`). The launcher builds the Maven path. SHA-1 is optional and sometimes absent: download the Maven `.sha1` when missing.

### 4.2 Quilt — `https://meta.quiltmc.org`

Same shape as Fabric, with the `v3` prefix:

- `GET /v3/versions/game`, `GET /v3/versions/loader`, `GET /v3/versions/loader/{game_version}`
- `GET /v3/versions/loader/{game_version}/{loader_version}/profile/json`

Quilt reuses intermediary/hashed mappings and is compatible with most Fabric mods.

### 4.3 Forge (MinecraftForge)

| Resource | URL |
|---|---|
| Promotions (latest/recommended per MC version) | `https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json` → `{"promos": {"1.20.1-latest": "47.x.y", "1.20.1-recommended": "…"}}` |
| All versions | `https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml`. There is also `https://files.minecraftforge.net/net/minecraftforge/forge/maven-metadata.json`, grouped by MC version **[to be confirmed: availability]** |
| Installer | `https://maven.minecraftforge.net/net/minecraftforge/forge/{mc}-{forge}/forge-{mc}-{forge}-installer.jar` |

- The Maven version identifier is `{mc}-{forge}` and, in old versions, may have a branch suffix (`1.7.10-10.13.4.1614-1.7.10`). **Use the exact string from maven-metadata.**
- **Modern (1.13+; installer spec ≥ 1):** the installer contains `install_profile.json` (with `data`, `processors` and `libraries`) and `version.json` (the profile with `inheritsFrom`). The **processors** are Java jars that run at install time: client binpatching, generation of SRG/remapped jars, mapping extraction (downloading Mojang's `client_mappings`). Each processor declares `jar`, `classpath`, `args` (with `{DATA}`, `[maven:coord]` tokens), `outputs` (with the expected SHA-1) and `sides` (`client`/`server`). Implications:
  - Requires **a JVM** at install time (it can be the instance's own runtime).
  - Option 1 (recommended for v1): **run the official installer headless** (`--installClient <dir>`) in a fake `.minecraft` directory and import the resulting `version.json`. Simple, but fragile and slow **[to be confirmed: flags per installer version]**. If it runs on the user's machine, it must run inside the sandbox like any other Java code.
  - Option 2: reimplement the processor *runner* (like Prism/HMCL/ATLauncher). More control and caching, but more complex.
- **Legacy (< 1.13):**
  - 1.6–1.12.2: installer with an `install_profile.json` containing `install` + `versionInfo` (version JSON with `minecraftArguments`, `mainClass = net.minecraft.launchwrapper.Launch`, `--tweakClass`). No processors. Libraries use the `universal` artifact.
  - ≤ 1.5.2: **jar mod** (patching `minecraft.jar` directly, removing `META-INF`) + legacy FML libraries downloaded at runtime (Prism hosts a mirror at `files.prismlauncher.org/fmllibs/`). Optional/late support.
  - Some old versions have libraries with dead URLs (e.g. `typesafe` scala). A **fix-up table** will be needed **[to be surveyed case by case]**.
- Policy: Forge has historically asked for downloads to go through its ad-supported site. Third-party launchers download from Maven. Read Forge's current terms before publishing **[to be confirmed]**.

### 4.4 NeoForge — `https://maven.neoforged.net`

| Resource | URL |
|---|---|
| Versions (JSON) | `https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge` → `{"isSnapshot": false, "versions": [ … ]}` |
| Maven metadata | `https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml` |
| Installer | `https://maven.neoforged.net/releases/net/neoforged/neoforge/{v}/neoforge-{v}-installer.jar` |
| 1.20.1 (old artifact) | `net/neoforged/forge` with versions `1.20.1-47.1.x` |

**NeoForge version → MC version mapping:**

- Up to 1.21.x: `MAJOR.MINOR.PATCH` where `MAJOR.MINOR` = MC without the "1." (`20.4.x` → 1.20.4; `21.0.x` → 1.21; `21.1.x` → 1.21.1).
- From **26.1** (Mojang's new numbering): **4 components**, where the first three are the MC version and the last is the NeoForge release (`26.1.0.10-beta`). Snapshots use something like `26.1.0.0-alpha.N+snapshot-M` **[to be confirmed: final format]**.
- `-beta` suffix = API still unstable. Show a badge in the UI.

Installation uses the same *installer + processors* model as modern Forge.

### 4.5 LiteLoader (optional, legacy)

- Index: `http://dl.liteloader.com/versions/versions.json` **[to be confirmed: availability; the project is abandoned and the URL is HTTP]**.
- Only useful for 1.5.2–1.12.2. Uses `launchwrapper` + a tweaker. **Low** priority; recommendation: **do not support in v1**.

### 4.6 Listing compatible loaders per game version (UI flow)

1. The user picks an MC version (e.g. `1.20.1`).
2. In parallel, with a 1 h cache:
   - Fabric: `/v2/versions/loader/1.20.1` → if empty, Fabric is unavailable.
   - Quilt: `/v3/versions/loader/1.20.1`.
   - Forge: filter `maven-metadata` by the `1.20.1-` prefix and mark *recommended/latest* via `promotions_slim`.
   - NeoForge: for 1.20.1, use the `net/neoforged/forge` artifact (versions `1.20.1-47.1.x`). For ≥ 1.20.2, filter the `neoforge` artifact by the prefix derived from the MC version as in 4.4 (`1.20.4` → `20.4.`; `26.1` → `26.1.0.`).
3. Show tabs per loader with the latest stable version preselected. Flag "unstable/beta".
4. For modpacks, the loader version comes from the pack manifest (see 5.x) and is not chosen by the user.

---

## 5. Content platforms

**Implemented** in `crates/hermes-platforms`: Modrinth and CurseForge clients (search, projects, versions, hash/fingerprint lookup, updates), `.mrpack` and CurseForge pack parsing, Technic/Solder (read-only), FTB (import-only policy), and project icon URLs. They feed the app's **Discover** screen.

### 5.1 Modrinth — API v2

- Base: `https://api.modrinth.com/v2` (staging: `https://staging-api.modrinth.com/v2`).
- **Mandatory, identifiable User-Agent.** The documentation rates `okhttp/4.9.3` as bad and `github_username/project_name/1.56.0 (contact@…)` as ideal. A generic User-Agent increases the chance of being blocked.
- **Rate limit:** 300 req/min per IP (with or without a token). Headers `X-Ratelimit-Limit`, `X-Ratelimit-Remaining`, `X-Ratelimit-Reset` (seconds). Honor 429.
- Reading requires no authentication. A token (PAT, `Authorization` header) is only for writes or private data. **Hermes needs no token.**

#### 5.1.1 Search

```
GET /v2/search?query=sodium&limit=20&offset=0&index=relevance
  &facets=[["categories:fabric","categories:quilt"],["versions:1.20.1"],["project_type:mod"],["client_side:required","client_side:optional"]]
```

- `facets` is an **array of arrays**: elements of an inner array are combined with **OR** and the outer arrays with **AND**. Loaders are faceted as `categories:<loader>`.
- Other facets: `server_side`, `open_source:true`, `license`, `downloads`, `follows`; operators `!=`, `>=`, `<=` (e.g. `["downloads>=1000"]`). Prism uses `disclosure_types!=…` **[to be confirmed: documentation of that facet]**.
- `index`: `relevance`, `downloads`, `follows`, `newest`, `updated`.
- `project_type`: `mod`, `modpack`, `resourcepack`, `shader`, `datapack` (datapacks also appear as versions with the `datapack` loader; Prism handles both), `plugin`.
- Tags to build filters: `GET /v2/tag/category`, `/v2/tag/loader`, `/v2/tag/game_version`, `/v2/tag/project_type`. 24 h cache.

#### 5.1.2 Projects and versions

- `GET /v2/project/{id|slug}`; batch `GET /v2/projects?ids=["…","…"]`.
- `GET /v2/project/{id|slug}/version?loaders=["fabric"]&game_versions=["1.20.1"]` (parameters as a **url-encoded JSON array**).
- `GET /v2/version/{id}`; batch `GET /v2/versions?ids=[…]`.
- Version: `version_number`, `version_type` (`release`/`beta`/`alpha`), `loaders`, `game_versions`, `files[]` (`url`, `filename`, `primary`, `size`, `hashes.sha1`, `hashes.sha512`), `dependencies[]`.
- **Dependencies:** `{ "version_id": …|null, "project_id": …|null, "file_name": …|null, "dependency_type": "required"|"optional"|"incompatible"|"embedded" }`. If only `project_id` is present, resolve the best version compatible with (loader, MC version). `embedded` = already included (jar-in-jar), do not download. `incompatible` = conflict.

#### 5.1.3 Identification by hash

| Endpoint | Use |
|---|---|
| `GET /v2/version_file/{hash}?algorithm=sha1\|sha512` | Version the file belongs to |
| `POST /v2/version_files` `{"hashes":[…],"algorithm":"sha512"}` | Batch → `hash → version` map |
| `POST /v2/version_file/{hash}/update?algorithm=…` `{"loaders":[…],"game_versions":[…]}` | Latest compatible version |
| `POST /v2/version_files/update` `{"hashes":[…],"algorithm":"sha512","loaders":["fabric"],"game_versions":["1.20.1"]}` | **Batch update check** → `hash → newest version` map |

Prefer **sha512** (sha1 is accepted). Batch the requests: the implementation sends at most **500 hashes per request** (`modrinth::HASH_BATCH`) **[to be confirmed: the server-side limit]**.

#### 5.1.4 `.mrpack` format

A zip file with:

```
modrinth.index.json
overrides/              → copied to the instance root (.minecraft)
client-overrides/       → applied after overrides, client only
server-overrides/       → ignored by the launcher
```

```json
{
  "formatVersion": 1, "game": "minecraft", "versionId": "1.2.0", "name": "My Pack", "summary": "…",
  "files": [ {
    "path": "mods/sodium.jar",
    "hashes": { "sha1": "…", "sha512": "…" },
    "env": { "client": "required", "server": "unsupported" },
    "downloads": [ "https://cdn.modrinth.com/data/AANobbMI/versions/…/sodium.jar" ],
    "fileSize": 123456
  } ],
  "dependencies": { "minecraft": "1.20.1", "fabric-loader": "0.15.11" }
}
```

- `dependencies` accepts: `minecraft`, `forge`, `neoforge`, `fabric-loader`, `quilt-loader`.
- `env.client`: `required` (download), `optional` (ask the user, checked by default), `unsupported` (do not download).
- **Security (implemented in `hermes_platforms::pack`):**
  1. Reject absolute `path`s, drive letters/`:`, `..` and Windows reserved components (path traversal), also in the zip entries (zip-slip).
  2. Validate `sha1`/`sha512` after downloading.
  3. The spec restricts `downloads` to allowed domains and says other platforms SHOULD define a whitelist. **Implemented (decision D17, strict by default):** `ALLOWED_DOWNLOAD_DOMAINS` = `cdn.modrinth.com`, `github.com`, `raw.githubusercontent.com`, `gitlab.com` (the same list Prism uses). A URL is accepted only if it is **HTTPS**, its host matches one of these exactly, it has **no user info** and **no non-default port** (so `http://cdn.modrinth.com/…`, `https://cdn.modrinth.com.evil.io/…`, `https://evil.io/cdn.modrinth.com/…`, `https://user@cdn.modrinth.com/…` and `https://cdn.modrinth.com:8443/…` are all rejected). An explicit user override (`MrpackOptions::allow_other_domains`) accepts other **HTTPS** domains, with a localized warning (`platforms-pack-warn-untrusted-domain`) per file.
- Exporting an `.mrpack` from an instance: use hash lookup to fill `downloads`. Files not found go into `overrides/`, with a license warning.

### 5.2 CurseForge — "for Studios" API (Eternal)

- Base: `https://api.curseforge.com` (`/v1/…`). Authentication: **`x-api-key: <key>`** header, **mandatory**. The key is obtained from *CurseForge for Studios / console.curseforge.com* through a form and acceptance of the **3rd Party API Terms and Conditions**.
- The key is **issued per application**. Prism's build comments say: *"CurseForge requires you to change this if you make any kind of derivative work. This key was issued specifically for Prism Launcher"*. **Hermes needs its own key** and must never reuse another launcher's.
- **Implemented:** the key is read from **`HERMES_CURSEFORGE_API_KEY`** (or configuration; an empty value counts as absent). Without it, CurseForge is disabled and Modrinth keeps working.
- **Minecraft gameId = 432.**
- **classIds (Minecraft):** `6` Mods, `4471` Modpacks, `12` Resource Packs, `6552` Shaders, `6945` Data Packs, `17` Worlds (the same ones Prism uses). Query `GET /v1/categories?gameId=432&classesOnly=true` to confirm and discover new ones.
- **ModLoaderType:** `0` Any, `1` Forge, `2` Cauldron, `3` LiteLoader, `4` Fabric, `5` Quilt, `6` NeoForge.
- **FileReleaseType:** `1` Release, `2` Beta, `3` Alpha. **HashAlgo:** `1` SHA1, `2` MD5.

#### 5.2.1 Main endpoints

| Endpoint | Use |
|---|---|
| `GET /v1/mods/search?gameId=432&classId=6&searchFilter=…&gameVersion=1.20.1&modLoaderType=4&sortField=2&sortOrder=desc&index=0&pageSize=50` | Search. `pageSize` ≤ 50, `index + pageSize ≤ 10,000`. `modLoaderType` requires `gameVersion`. Lists: up to 10 categories, 4 versions, 5 loaders. |
| `GET /v1/mods/{modId}` / `POST /v1/mods` `{"modIds":[…]}` | Project(s) |
| `GET /v1/mods/{modId}/files?gameVersion=…&modLoaderType=…` | A project's files |
| `GET /v1/mods/{modId}/files/{fileId}` / `POST /v1/mods/files` `{"fileIds":[…]}` | File(s) |
| `GET /v1/mods/{modId}/files/{fileId}/download-url` | Download URL (may fail if distribution is forbidden) |
| `GET /v1/mods/{modId}/files/{fileId}/changelog` | Changelog (HTML) |
| `POST /v1/fingerprints/432` (or `/v1/fingerprints`) `{"fingerprints":[…]}` | **Identification by fingerprint** → `exactMatches`, `partialMatches`, `unmatchedFingerprints` |
| `POST /v1/fingerprints/fuzzy/432` | Approximate matching (per folder) |
| `GET /v1/minecraft/version`, `GET /v1/minecraft/modloader?version=…`, `GET /v1/minecraft/modloader/{name}` | MC versions and loaders known to CF |
| `GET /v1/categories?gameId=432[&classId=…]` | Categories |

File (`File`): `id`, `modId`, `displayName`, `fileName`, `releaseType`, `hashes[{value,algo}]`, `fileDate`, `fileLength`, `downloadUrl` (**may be `null`**), `gameVersions` (mixes MC versions, loaders and "Client"/"Server"), `dependencies[{modId, relationType}]`, `fileFingerprint` (murmur2), `isServerPack`, `serverPackFileId`.

`relationType`: `1` EmbeddedLibrary, `2` OptionalDependency, `3` RequiredDependency, `4` Tool, `5` Incompatible, `6` Include **[to be confirmed: enum in the docs]**.

The implementation batches `POST /v1/mods`, `POST /v1/mods/files` and `POST /v1/fingerprints/432` in chunks of 500 ids.

#### 5.2.2 Fingerprint (MurmurHash2)

- Algorithm: **32-bit MurmurHash2, seed = 1**, computed over the file's bytes **after removing the whitespace bytes** `0x09` (tab), `0x0A` (LF), `0x0D` (CR) and `0x20` (space). Result as an **unsigned** 32-bit integer.
- Use: identify manually installed mods, rebuild metadata and check for updates. Send in batches.
- **Implemented** in `hermes_platforms::hashes` (own implementation of the public-domain algorithm): `curseforge_fingerprint` for in-memory buffers and `curseforge_fingerprint_reader` for streams (two passes with constant memory, because MurmurHash2 needs the normalized length up front). `FileHashes` computes sha1, sha512 and murmur2 together for identification. Lookup: `CurseForge::versions_from_fingerprints` (`POST /v1/fingerprints/432`, exact matches).
- **Mandatory test:** compare against the `fileFingerprint` of known files returned by the API (the unit tests already include the known fingerprint of an empty/whitespace-only file).

#### 5.2.3 `allowModDistribution` and blocked manual downloads

- Authors can disable third-party distribution. In that case `Mod.allowModDistribution = false` and/or `File.downloadUrl = null`.
- Working around it is **not allowed**, e.g. building the CDN URL `edge.forgecdn.net/files/<id/1000>/<id%1000>/<name>` by hand. That violates the terms.
- **Prism's flow (to reproduce):**
  1. While installing a modpack/mod, collect every file with `downloadUrl == null`.
  2. Show the "**Blocked mods**" dialog, with the mod name, a link to the file page (`{websiteUrl}/download/{fileId}`) and a status (✓ found / pending).
  3. Watch the user's Downloads folder (and configurable extra folders) with a *file watcher*. When a file appears, compute murmur2/SHA-1 and match it against the expected ones.
  4. "Open all links in the browser" and "Add folder…" buttons. Also accept drag and drop.
  5. When all are found, copy (or move, optionally) them to the destination and continue the installation. Allow "continue without these mods", with a warning.
- Check `allowModDistribution` **before** starting the pack download, to inform the user right at the start. (The pack resolver already reports such files as `ManualDownload` entries.)
- **Implemented** (`hermes-app` `services::{manual, missing_files}`, `ui::missing_files`): files not found at install time are kept per instance in `<instance>/.hermes/manual-downloads.json` and listed in the instance's Content tab ("Missing files": open download page, "Locate file…" verified by hash, "Check Downloads again", remove). While anything is pending the Downloads folder is polled every 2 s (own polling watcher, no extra dependency): only complete files (unchanged size and mtime across two polls, `.crdownload`/`.part`/`.tmp` names ignored) whose size matches are hashed, each (path, size, mtime) once; a match is copied zip-slip-safe to its destination, recorded in `hermes.lock` with its CurseForge source, and removed from the list. Files dropped onto an instance are matched against the pending list first. Launching with required files missing asks first ("Show" / "Launch anyway").

#### 5.2.4 Modpack format (zip)

```
manifest.json
modlist.html        (optional, informational)
overrides/          (name defined by manifest.overrides)
```

```json
{
  "minecraft": { "version": "1.20.1", "modLoaders": [ { "id": "forge-47.2.0", "primary": true } ] },
  "manifestType": "minecraftModpack", "manifestVersion": 1,
  "name": "Pack", "version": "1.0.0", "author": "…",
  "files": [ { "projectID": 238222, "fileID": 4712345, "required": true } ],
  "overrides": "overrides"
}
```

- `modLoaders[].id`: `forge-<ver>`, `neoforge-<ver>`, `fabric-<ver>`, `quilt-<ver>` **[to be confirmed: NeoForge prefix in 1.20.1 packs]**.
- Resolve `files` in batch (`POST /v1/mods/files`), determine the destination folder from the project's `classId` (mods/, resourcepacks/, shaderpacks/…) and apply the blocked-file flow (5.2.3).
- `required: false` = optional mod, disabled by default.
- Server packs (`isServerPack`) are irrelevant for the client.

#### 5.2.5 Terms of use (summary of points that affect the design) **[read the current version in full]**

- Personal, non-transferable key, tied to the declared product.
- Honor `allowModDistribution`. Do not redistribute files nor mirror the CDN.
- Attribution: show that the content comes from CurseForge and link to the original project/author page.
- There may be restrictions on caching and storing API data and on monetization (ads) **[to be confirmed]**.

### 5.3 Technic Platform

The API is **not officially documented**. References: the Technic launcher's code, Prism and a community gist.

| Endpoint | Use |
|---|---|
| `GET https://api.technicpack.net/search?build=<build>&q=<term>` | Search |
| `GET https://api.technicpack.net/trending?build=<build>` | Trending |
| `GET https://api.technicpack.net/modpack/<slug>?build=<build>` | Details: `name`, `displayName`, `minecraft`, `url` (pack zip, if it does not use Solder), `solder` (URL or null), `icon`, `logo`, `background`, `platformUrl`… |

- `build`: Prism sends `build=multimc`. The value seems mandatory and identifies the client. Hermes should use its own (`hermes`) and check whether it is accepted **[to be confirmed; it may need to be a build number of the official launcher]**.

**Solder** (the pack author's server; the URL comes from the `solder` field):

- `GET {solder}/modpack/{slug}` → `builds[]`, `recommended`, `latest`.
- `GET {solder}/modpack/{slug}/{build}` → `minecraft`, `java`/`memory` (optional), `mods[{name, version, md5, url}]`.
- Each Solder "mod" is a **zip** extracted at the instance root (it may contain `mods/`, `config/`, `bin/modpack.jar`…). Validate the MD5 (implemented in `hermes_platforms::hashes`).

**Packs without Solder:** a single zip with the same structure.

**Loader detection (legacy structure):**

1. If `bin/modpack.jar` exists:
   - with a `version.json` inside: read the version JSON (packaged Forge 1.6+).
   - without `version.json`: it is a **jar mod** (very old Forge). Read `fmlversion.properties`/`forgeversion.properties` to find the versions.
2. Otherwise, if `bin/version.json` exists, read it.
3. Otherwise: vanilla at the `minecraft` version indicated by the API.
4. When reading the version JSON, identify the loader by its libraries: `net.minecraftforge:forge`/`fmlloader` (Forge), `net.neoforged.fancymodloader` (NeoForge), `net.fabricmc:fabric-loader`, `org.quiltmc:quilt-loader`. The MC version comes from `inheritsFrom`.

(Logic equivalent to Prism's `TechnicPackProcessor`, described here only as behavior.)

### 5.4 Feed The Beast (FTB)

**Policy situation (important):** on **June 8, 2023** FTB asked, and Prism **removed downloading FTB packs inside the launcher**. According to Prism's post, the reason was "launchers trying to monetize FTB packs". In the quoted conversation, FTB states the restriction applies to content from `modpacks.ch` and that content from **`api.feed-the-beast.com`** "is OK". Prism's current code uses `https://api.feed-the-beast.com/v1/modpacks/public` as its base. **The situation is ambiguous: obtain explicit authorization from FTB before implementing downloads [to be confirmed].**

**Update (researched December 2026, behavior only — no Prism code was read into Hermes):**

- Prism re-added in-launcher FTB downloads in **Prism 11.0.0** (2026-04-09, PR #3559, "Add back FTB modpack support"). The PR is a revert of the 2023 removal: same base URL, same CurseForge fallback and blocked-files dialog. The permission is a **private** reply from FTB (Discord ModMail, 2025-12-27) quoted in the PR; Prism committed to removing the feature again if FTB asks. No public terms or developer docs exist for the v1 API. Prism's FTB page now points users to CurseForge for recent FTB packs because the API is considered unstable.
- Prism 8.0 (2023-11) added **FTB App instance import** (local `instance.json` + `.ftbapp/version.json`/`version.json`); see the note below about why Hermes does not.
- Observed flow: list with `GET /modpack/all` (`{"packs":[ids]}`; no server-side search — details are fetched one by one and searched/sorted client-side), details with `GET /modpack/{id}` (`versions[]` oldest first, `art[]` with `type: "square"` as logo), manifest with `GET /modpack/{id}/{versionId}`. No API key or special header (only a User-Agent).
- Install: `targets[]` → game version (`type: "game"`, `name: "minecraft"`) and loader (`type: "modloader"`, by `name`); `files[]` → `.minecraft/<path>/<name>` with a path-traversal check and SHA-1 verification; `serveronly` skipped; `optional` ignored (all downloaded); entries without `url` must carry `curseforge.file` (otherwise the manifest is invalid) and are resolved through the CurseForge API, falling into the blocked-files flow when CF disallows third-party downloads; files under `jarmods/` become jar mods; downloads run **sequentially** (FTB is reported to reject parallel requests). The instance is marked as a managed `ftb` pack (pack id/name, version id/name).
- **Implemented (December 2026, maintainers' decision — D11 revised):** Discover installs FTB packs (experimental source, newest release) without a written authorization from FTB; to be removed if FTB objects. `hermes_platforms::ftb::{FtbClient::version, ftb_plan, resolve_ftb_pack}` build a `PackPlan` (`PackFormat::Ftb`, no overrides): direct `https` URLs, CurseForge-only files resolved through the CurseForge API when a key is configured (else manual downloads matched by the manifest SHA-1, page `https://www.curseforge.com/projects/<id>`), `serveronly` skipped, `jarmods/` entries skipped with a warning, paths sanitized. The app runs the regular modpack install (`pack_import::install_ftb`): files from FTB hosts download one at a time, CurseForge CDN files in parallel; the instance records `ftb` as its source.

API (not officially documented; the old Apiary covered `api.modpacks.ch`):

| Endpoint | Use |
|---|---|
| `GET https://api.feed-the-beast.com/v1/modpacks/public/modpack/{packId}` | Pack details and version list |
| `GET https://api.feed-the-beast.com/v1/modpacks/public/modpack/{packId}/{versionId}` | Version manifest: `targets[]` (game/modloader with versions), `files[]` (`path`, `name`, `url`, `sha1`, `size`, `clientonly`, `serveronly`, `curseforge{project,file}` when there is no `url`) |
| Search/listing (`/modpack/all`, `/modpack/search/{limit}?term=…`, `/modpack/popular/installs/{limit}`) | **[to be confirmed on the new domain]** |

- Files without a `url` and with a CurseForge reference are resolved through the CF API and may fall into the blocked-file flow (5.2.3), as Prism does.
- ~~v1 recommendation: no direct download~~ (superseded by the December 2026 decision above). Discover keeps the **"FTB website"** action (`FtbModpack::website_url`) next to Install.
- **Importing FTB App instances / exports: not supported.** Researched in December 2026: the FTB App's instance folder (`instance.json` + `version.json`) and its export format have **no public specification**. The only descriptions are the FTB App's own source (LGPL-2.1) and GPL launchers' importers, neither of which we may copy or derive from (`CLAUDE.md`). Revisit if FTB publishes the format.

**FTB Legacy** (old packs, from the FTB 1.x launcher era), via the `https://dist.creeper.host/FTB2/` CDN:

- `static/modpacks.xml` (public packs), `static/thirdparty.xml` (third party), `static/<code>.xml` (private packs by code).
- Each `<modpack>` has attributes such as `name`, `author`, `version`, `mcVersion`, `url` (zip), `dir`, `logo`, `image`, `oldVersions`.
- Installation: download the zip (`…/modpacks/<dir>/<version with _>/<url>` **[to be confirmed: path pattern]**), detect jar mod/`instMods`/legacy Forge. FTB said "we will not block access to the legacy packs".
- **Low** priority.

### 5.5 ATLauncher (optional)

- API: `https://api.atlauncher.com/v1/`. Downloads: `https://download.nodecdn.net/containers/atl/` (constants used by Prism).
- Packs are described by a per-version `Configs.json` (mods, loaders, optionals, `colours`, *mod "grouping"*) **[to be confirmed: current structure and a possible GraphQL API]**.
- Recommendation: **out of v1**. In v1, only import ATLauncher instances (`instance.json` in the instance folder).

### 5.6 Importing instances from other launchers

| Source | Indicators | Mapping |
|---|---|---|
| **Prism / MultiMC** | `instance.cfg` (INI) + `mmc-pack.json` (components: `net.minecraft`, `net.minecraftforge`, `net.fabricmc.fabric-loader`, `org.quiltmc.quilt-loader`, `net.neoforged`, `org.lwjgl3`) + a `.minecraft/` or `minecraft/` folder; `mods/.index/*.pw.toml` | Components → MC version + loader. Copy the game directory. Reuse `.pw.toml` (6.3). JVM and memory settings from `instance.cfg`. Custom patches (`patches/*.json`): import with a warning. Also accept Prism's **export zip**. |
| **CurseForge App** | `minecraftinstance.json` in the instance folder (`baseModLoader`, `gameVersion`, `installedAddons[]` with `addonID` and `installedFile`) | Loader and version, mod metadata (projectId/fileId) → generate `.pw.toml`. **[to be confirmed: fields]** |
| **Modrinth App** | Profiles in `…/ModrinthApp/profiles/<name>/`. Metadata in an SQLite database (`app.db`) in current versions **[to be confirmed]** | Read loader and version from the database (read-only) or ask the user. Mods via hash lookup. |
| **ATLauncher** | `instance.json` | **[to be confirmed]** |
| **FTB App** | `instance.json` + instance folder | **[to be confirmed]** |
| **Official launcher** | `launcher_profiles.json` + `versions/<id>/<id>.json` | Import profiles (game directory, version, JVM args). Version JSONs of already-installed loaders can be reused. |

Importing always **copies** (default) or **references** (advanced option, with a warning). It never modifies the source. Imported JVM arguments always go through the sanitizer (`04-java-and-instances.md` §3.5) and imported custom commands are never applied without review.

---

## 6. Mod updates

### 6.1 Per-file local metadata (packwiz format, like Prism)

For each resource, Prism keeps a TOML file in the **packwiz** format at `<resource-folder>/.index/<slug>.pw.toml` (e.g. `mods/.index/sodium.pw.toml`, also used in `resourcepacks/`, `shaderpacks/`). Fields observed in Prism's code:

```toml
name = "Sodium"
filename = "sodium-fabric-0.5.11+mc1.20.1.jar"
side = "client"                                   # client | server | both
x-prismlauncher-loaders = ["fabric", "quilt"]
x-prismlauncher-mc-versions = ["1.20.1"]
x-prismlauncher-release-type = "release"
x-prismlauncher-version-number = "mc1.20.1-0.5.11"
x-prismlauncher-lock-update = false
x-prismlauncher-dependencies = [ { addonId = "P7dR8mSH", type = "required" } ]

[download]
mode = "url"                                      # or "metadata:curseforge"
url = "https://cdn.modrinth.com/data/AANobbMI/versions/…/sodium-….jar"
hash-format = "sha512"                            # Modrinth: sha512; CurseForge: sha1 (or murmur2)
hash = "…"

[update.modrinth]
mod-id = "AANobbMI"
version = "…"
# or:
# [update.curseforge]
# project-id = 394468
# file-id = 4712345
```

**Recommendation for Hermes:** adopt the **same format** (packwiz + `x-*` fields). Advantages: two-way compatibility with Prism and packwiz (import and export instances without loss) and a readable format that can be versioned in git. Use the `x-hermes-*` prefix for our own fields and also **read** `x-prismlauncher-*`. If the file comes from Prism, preserve unknown fields when rewriting.

Alternative considered: a single index (`mods.lock.json`/SQLite) per instance. It is faster for many queries, but loses compatibility. **Hybrid option:** `.pw.toml` as the source of truth and a per-instance SQLite cache for the UI.

### 6.2 Detecting the installed version

For each file in `mods/` (including `.jar.disabled`, the Prism/MultiMC disabling convention):

1. If a `.pw.toml` exists with the same `filename` and the hash matches: already identified.
2. Otherwise compute **sha512** (Modrinth), **sha1** and **murmur2** (CurseForge) in a single read pass (`hermes_platforms::FileHashes`).
3. `POST /v2/version_files` (Modrinth) and `POST /v1/fingerprints/432` (CurseForge), in batches.
4. Write a `.pw.toml` with the provider found. If both find it, prefer **Modrinth** (downloads without blocks, no key), configurable.
5. Not identified: treat as "local". Extract name, version and icon from the jar itself (`fabric.mod.json`, `quilt.mod.json`, `META-INF/mods.toml`, `META-INF/neoforge.mods.toml`, `mcmod.info`) for display only.

Cache hashes by `(path, size, mtime)` so files are not re-hashed on every start.

### 6.3 Update check

- **Modrinth:** `POST /v2/version_files/update` with the hashes, `loaders` (the instance's loader; consider Quilt accepting Fabric) and `game_versions` (the instance's exact version). Filter by the allowed channel (release/beta/alpha, configurable per instance and per mod).
- **CurseForge:** `GET /v1/mods/{modId}/files?gameVersion=…&modLoaderType=…` per project (or `POST /v1/mods` to get `latestFilesIndexes` in batch, more efficient **[to be confirmed: completeness of `latestFilesIndexes`]**). Compare `fileDate`/`id` with the installed one.
- Honor `lock-update = true` (the user "pinned" the version).
- Show a list with current → new version, changelog (Modrinth `changelog` in markdown; CF via the changelog endpoint in HTML, sanitized) and bulk selection.
- Frequency: on demand, plus an optional automatic check (e.g. when opening the instance, at most once a day), always in the background.

### 6.4 Switching versions (update or downgrade)

1. Download the new file to a temporary directory and validate the hash.
2. Transaction: move the old file to `.hermes/backup/<timestamp>/`, move the new one into `mods/` and rewrite `.pw.toml`.
3. If the file name changed, remove the old one (that is part of the backup).
4. Roll back on failure. Backups expire (e.g. keep the last 5).
5. Allowed while the instance is running, but on Windows the game holds its loaded jars open: removing the old file then fails (`InstanceError::InUse`), so the new file is deleted again and the user is asked to close the game. Installing new content always works; mods load at the next start.

### 6.5 Dependency and conflict resolution

- When installing or updating, expand `required` dependencies recursively (Modrinth `dependencies`; CF `relationType = 3`), choosing for each project the newest version compatible with (loader, MC version, channel). Avoid cycles with a visited set.
- Dependency already installed (same project, any compatible version): do not duplicate. If the dependency requires a **specific version** (`version_id`) different from the installed one: report a conflict and offer to switch.
- `optional`: list as a suggestion, unchecked.
- `incompatible`/`Incompatible (5)`: block with an explanation ("X is incompatible with installed Y"), with an option to force.
- `embedded`/`EmbeddedLibrary (1)`: ignore.
- **Cross-platform:** a CF dependency may already be installed via Modrinth (the same mod on another platform). Mitigation: compare the jar's **internal mod id** (`fabric.mod.json`/`mods.toml`) in addition to the project id. Fabric Loader and (Neo)Forge also validate at startup, and the game log is the last line of defense.
- Fabric API vs. Quilted Fabric API (QFAPI) on Quilt instances: treat as equivalent **[rule to be defined]**.
- Show a **plan** before applying (install N, update M, K conflicts).
- **Implemented** (`hermes-app` `ui::content_install::resolve_plan`, shared by Modrinth and CurseForge through the `DependencySource` trait): breadth-first walk of `required` dependencies (Modrinth `dependency_type: required`, resolved to the newest compatible version for the instance's game version + loader, or the pinned `version_id`; CurseForge `relationType 3`, newest compatible file), with a visited set (cycles and diamonds resolve once) and a cap of 64 files. Dependencies already in the instance are skipped by project id (`hermes.lock`) or by SHA-1 of any content file (also files copied in by hand). A required dependency with no compatible version (or a 404) does not fail the install: it is reported in a warning toast; `optional` ones are listed as suggestions; `embedded`/`include` are ignored; installed projects declared `incompatible` are reported. Resource packs and shaders do not walk dependencies. The job detail and the success toast name the dependencies ("Installing X + 2 dependencies: Y, Z"). Cross-platform matching by internal mod id is not done yet.
- **Data packs** (`hermes-app` `services::datapacks`): Discover lists them (Modrinth `project_type:datapack`, only versions published for the `datapack` loader are installed; CurseForge class looked up in `GET /v1/categories?gameId=432&classesOnly=true` by slug `data-packs`, built-in `6945` as fallback), filtered by game version only. Downloads go hash-verified into the instance's data-pack library `<instance>/.hermes/datapacks/` (`index.json` records the source) and are copied into the target world's `datapacks/` ("Browse data packs" in the Worlds tab); without a world they stay in the library, from where the Worlds tab adds them to several worlds at once. Zips with entries escaping the pack are refused; nothing is written while the instance runs.

---

## 7. Caching, rate limiting, User-Agent, compliance and offline mode

### 7.1 User-Agent

A single format for every request:

```
HermesClient/<version> (+https://<project-site>; <contact>)
```

No user data (name, email, UUID). Modrinth requires identification. For the other services it is good practice and makes contact easier in case of abuse. *Current implementation* (`hermes-net`): `HermesClient/<crate version>`; the site/contact suffix will be added once the project page exists.

### 7.2 Common HTTP layer (requirements)

- A single HTTP client (`reqwest` + `rustls`) with per-host pooling, HTTP/2, timeouts (connect 10 s, read 30 s, large downloads with an idle timeout instead of a total one).
- **Per-host rate limiter** (token bucket):
  - `api.modrinth.com`: 300/min, read dynamically from `X-Ratelimit-*`.
  - `api.curseforge.com`: no public limit **[to be confirmed]**. Use a conservative ~10 req/s and prefer batch endpoints.
  - `api.minecraftservices.com`: low. Serialize per account and never repeat a login in a loop.
  - `sessionserver.mojang.com`: ~200 req/2 min.
- **429/503:** honor `Retry-After`. Exponential backoff with jitter (base 1 s, max 60 s, up to 5 attempts). No retry on 4xx (except 408/429).
- **Downloads:** limited parallelism (e.g. 8–16 simultaneous in total, 4–6 per host), resume with `Range` when supported, **mandatory** hash verification when the hash is known, and atomic writes (`.part` file → rename).
- Priority queue: UI actions (search) before bulk downloads.

### 7.3 Cache

| Resource | Strategy | TTL |
|---|---|---|
| Files with a known hash (libs, assets, mods, Java runtimes) | Global **content-addressed store** (`<data>/cache/objects/<sha1[0..2]>/<sha1>`), shared between instances. Hardlink or copy into the instance. | Permanent (GC by reference) |
| Version manifest, loader indexes | Disk + `ETag`/`If-Modified-Since` | 10 min – 1 h |
| Version JSON (Mojang), loader profiles for an exact version | Disk | Immutable |
| Search responses (Modrinth/CF) | Memory (LRU) | 5 min |
| Project/version by id | Disk (SQLite `http_cache`) | 1 h – 24 h |
| Tags and categories | Disk | 24 h |
| Project icons and images | Disk (LRU by size) | 7 days |
| Skin textures | Disk | Permanent (hash in the URL) |

Honor `Cache-Control` when present. For CurseForge, check the terms for any data-retention limit **[to be confirmed]**.

### 7.4 API keys and client IDs in the binary

**Microsoft client ID:** it is a **public** identifier by definition (public client, no secret). It appears in the authorization URL visible to the user. There is nothing to hide, but it is still **not committed** to the public repository, so forks cannot accidentally ship the project's ID.

- **Implemented:** `HERMES_MSA_CLIENT_ID`, read at runtime by `AuthConfig::from_env()` (validated: non-empty, ≤ 64 characters, alphanumerics and `-` only). `hermes-app` loads a local **`.env`** file (next to the executable first, then the current directory; variables already set in the process environment win; a missing file is not an error). The repository ships **`.env.template`** with `HERMES_MSA_CLIENT_ID=`, an optional commented `HERMES_MSA_SCOPE=` and `HERMES_CURSEFORGE_API_KEY=`; `.env` is git-ignored. The README documents the variables.
- For releases, the official value is injected by the release CI. Forks must use their own ID (documented in the README, as Prism does). **Never reuse other launchers' IDs or keys** (§1.2.1).

**CurseForge key:** technically a secret, but **any secret embedded in a distributed desktop app can be extracted** (strings, debugger, MITM proxy with its own CA). Options:

| Option | Description | Pros | Cons |
|---|---|---|---|
| 1 — Embedded in plain text (Prism) | Key in the code/build config | Simple. Broad precedent (Prism even publishes it in the repository). | Trivial extraction. If abused, CF revokes it and **breaks every user**. A public repository exposes the key. |
| 2 — Embedded, obfuscated | Injected in CI (not in the repository), with XOR/split/light obfuscation | Avoids automated scraping of repositories/binaries and leaks through forks | Does not withstand dedicated analysis (it is only friction) |
| 3 — Own proxy | Hermes calls `api.hermes…/cf/*`, which adds the key server-side | The key never leaves the server. Allows rate limiting, central caching and rotation without a new release. | Infrastructure cost and operations, a single point of failure and latency. May require CF's approval (the terms may treat proxies/caches specifically) **[to be confirmed]**. Downloads still go directly to the CDN. |
| 4 — User's key | The user pastes their own key in the settings | Zero risk for the project | Terrible UX. Unworkable for regular users (may exist as an advanced override). |

**Recommendation:** **Option 2 in v1** (key injected in CI from a repository *secret*, never committed, light obfuscation, with a config override for developers and forks), plus a **rotation plan** (the key could be updated through a signed remote configuration endpoint, if CF allows it). Reassess **Option 3** if there is abuse or if CF recommends it. Before deciding, read the terms and, if possible, **ask CF** which model they prefer for open-source desktop apps. *Current implementation:* the key comes from `HERMES_CURSEFORGE_API_KEY` (environment/`.env`); without it CurseForge is disabled. The project's own key still has to be requested.

Others:

- **Modrinth:** no key.
- **Technic:** `build` parameter, no key.
- **FTB:** depends on authorization.

### 7.5 Attribution and compliance

- On every search result and project page (the **Discover** screen), show the **source platform** (Modrinth/CurseForge logo/name), the **author** and a link to the original page. "View on website" button.
- Do not remove ads nor bypass monetization. CurseForge downloads only via the official `downloadUrl`. Honor `allowModDistribution`.
- Do not host or mirror third-party files (except the user's local cache).
- Trademark: "Minecraft" is a trademark of Mojang/Microsoft. Follow the *Minecraft Usage Guidelines* (do not suggest official affiliation; include the notice "NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT." **[to be confirmed: current wording]**).
- Privacy policy: list which services are contacted and what data is sent (tokens only to Microsoft/Mojang; file hashes to Modrinth/CF). Also needed for the client ID approval form.
- Own telemetry: opt-in, if any. None at this stage.

### 7.6 Offline handling

- Detect connectivity **passively**: network failures in real requests set the "offline" state with periodic retries. Do not ping services needlessly.
- **Launching an instance offline:** possible if every file is present and verified (skip update and manifest checks). MSA account with a valid token → normal online. Expired token and no network → launch in offline mode with the profile name (singleplayer/LAN) and warn.
- Content search (Discover): show a "no connection" state and cached results when available.
- Download queues: pause and resume automatically when the network comes back.
- Skins: the preview uses the texture cache. Uploads are **not** queued for later: without a network they fail with a clear message, because an upload is an explicit user action.

---

## 8. Endpoint summary table

| Service | Method | Endpoint | Auth | Purpose |
|---|---|---|---|---|
| Microsoft | GET | `https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize` | — | Auth code + PKCE |
| Microsoft | POST | `https://login.microsoftonline.com/consumers/oauth2/v2.0/token` | client_id | Code exchange, refresh, device code polling |
| Microsoft | POST | `https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode` | client_id | Device code |
| Xbox | POST | `https://user.auth.xboxlive.com/user/authenticate` | RPS `d=<token>` | XBL token + uhs |
| Xbox | POST | `https://xsts.auth.xboxlive.com/xsts/authorize` | XBL | XSTS (RP `rp://api.minecraftservices.com/`) |
| Minecraft | POST | `https://api.minecraftservices.com/authentication/login_with_xbox` | XSTS | MC token (24 h) |
| Minecraft | GET | `https://api.minecraftservices.com/entitlements/mcstore` | Bearer MC | Ownership |
| Minecraft | GET | `https://api.minecraftservices.com/minecraft/profile` | Bearer MC | Profile, skins, capes |
| Minecraft | POST | `https://api.minecraftservices.com/minecraft/profile/skins` | Bearer MC | Change skin (multipart or JSON url) |
| Minecraft | DELETE | `https://api.minecraftservices.com/minecraft/profile/skins/active` | Bearer MC | Reset skin |
| Minecraft | PUT | `https://api.minecraftservices.com/minecraft/profile/capes/active` | Bearer MC | Activate cape |
| Minecraft | DELETE | `https://api.minecraftservices.com/minecraft/profile/capes/active` | Bearer MC | Hide cape |
| Mojang | GET | `https://sessionserver.mojang.com/session/minecraft/profile/{uuid}` | — | Public textures |
| Mojang | GET | `https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` | — | Version list |
| Mojang | GET | `https://piston-meta.mojang.com/v1/packages/{sha1}/{id}.json` | — | Version JSON (URL from the manifest) |
| Mojang | GET | `https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json` | — | Java runtimes |
| Mojang | GET | `https://resources.download.minecraft.net/{hh}/{hash}` | — | Assets |
| Mojang | GET | `https://libraries.minecraft.net/…` | — | Libraries |
| Fabric | GET | `https://meta.fabricmc.net/v2/versions/loader/{mc}` · `…/{mc}/{loader}/profile/json` | — | Versions and profile |
| Quilt | GET | `https://meta.quiltmc.org/v3/versions/loader/{mc}` · `…/{mc}/{loader}/profile/json` | — | Versions and profile |
| Forge | GET | `https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json` | — | Recommended/latest |
| Forge | GET | `https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml` | — | All versions |
| Forge | GET | `https://maven.minecraftforge.net/net/minecraftforge/forge/{v}/forge-{v}-installer.jar` | — | Installer |
| NeoForge | GET | `https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge` | — | Versions |
| NeoForge | GET | `https://maven.neoforged.net/releases/net/neoforged/neoforge/{v}/neoforge-{v}-installer.jar` | — | Installer |
| Modrinth | GET | `https://api.modrinth.com/v2/search` | — (UA mandatory) | Search with facets |
| Modrinth | GET | `/v2/project/{id}` · `/v2/projects` · `/v2/project/{id}/version` · `/v2/version/{id}` · `/v2/versions` | — | Projects and versions |
| Modrinth | GET/POST | `/v2/version_file/{hash}` · `/v2/version_files` | — | Hash lookup |
| Modrinth | POST | `/v2/version_file/{hash}/update` · `/v2/version_files/update` | — | Updates |
| Modrinth | GET | `/v2/tag/{category,loader,game_version,project_type}` | — | Filters |
| CurseForge | GET | `https://api.curseforge.com/v1/mods/search` | `x-api-key` | Search (gameId 432) |
| CurseForge | GET/POST | `/v1/mods/{id}` · `/v1/mods` | `x-api-key` | Projects |
| CurseForge | GET/POST | `/v1/mods/{id}/files` · `/v1/mods/{id}/files/{fileId}` · `/v1/mods/files` | `x-api-key` | Files |
| CurseForge | GET | `/v1/mods/{id}/files/{fileId}/download-url` · `…/changelog` | `x-api-key` | Download and changelog |
| CurseForge | POST | `/v1/fingerprints/432` · `/v1/fingerprints/fuzzy/432` | `x-api-key` | murmur2 identification |
| CurseForge | GET | `/v1/categories?gameId=432` · `/v1/minecraft/version` · `/v1/minecraft/modloader` | `x-api-key` | Metadata |
| Technic | GET | `https://api.technicpack.net/search?build=…&q=…` · `/trending?build=…` · `/modpack/{slug}?build=…` | — | Packs **[unofficial]** |
| Solder | GET | `{solder}/modpack/{slug}` · `{solder}/modpack/{slug}/{build}` | — | Pack builds |
| FTB | GET | `https://api.feed-the-beast.com/v1/modpacks/public/modpack/{id}[/{versionId}]` | — | **[policy to be confirmed]** |
| FTB Legacy | GET | `https://dist.creeper.host/FTB2/static/{modpacks,thirdparty,<code>}.xml` | — | Legacy packs |
| ATLauncher | GET | `https://api.atlauncher.com/v1/…` | — | **[out of v1]** |

---

## 9. Open decisions

| # | Decision | Options | Recommendation / status | Owner / deadline |
|---|---|---|---|---|
| D1 | **Microsoft client ID**: when and how to request approval (`aka.ms/mce-reviewappid`) | Request now / after MVP | **Done:** the project's Entra app is registered and approval has been **requested**; status **pending**. Follow up on the review and the ~24 h propagation after approval. | — |
| D2 | Who "owns" the Entra registration (personal account vs. the project's organization/tenant) | Personal / org | Tenant of a **project organization**, so it does not depend on one person. Document who has access. | — |
| D3 | Plan B if approval is denied or delayed | Offline only / delay the release | Closed beta for developers only, each with their own approved client ID via `HERMES_MSA_CLIENT_ID`. **Never** use third-party IDs. | — |
| D4 | **CurseForge key**: request it, and how to protect it | Plain text / obfuscated via CI / proxy / user's key | Request early. **Obfuscated via CI** in v1 + config override (`HERMES_CURSEFORGE_API_KEY` implemented). Evaluate a proxy if abused. **Ask CF** about the preferred model and caching. | — |
| D5 | Offline account policy | Free / requires MSA owning the game / forbidden | **Requires ≥ 1 MSA with ownership** (Prism model), tolerant of no network — **implemented** | — |
| D6 | Default login flow | PKCE loopback / device code / webview | **PKCE + system browser**, device code as the alternative. No webview — **implemented** | — |
| D7 | Secret storage | One keyring entry per secret / encrypted vault with the key in the keyring | **Encrypted vault** (avoids Windows' 2560-byte limit), also holding the Minecraft session token — **decided and implemented** (`hermes-store`) | — |
| D8 | Loader metadata source | Direct upstream APIs / Prism's meta / own meta | Direct upstream for Fabric/Quilt/NeoForge (version listing implemented). For Forge, evaluate **asking permission for Prism's meta** or hosting our own generator. | — |
| D9 | Installing modern Forge/NeoForge | Run the official installer headless / reimplement processors | v1: **headless installer** (inside the sandbox). v2: own runner with caching. | — |
| D10 | Support for Forge ≤ 1.5.2 (jar mods), LiteLoader, ATLauncher | Yes / no / later | **Later** (out of v1) | — |
| D11 | FTB | Download via `api.feed-the-beast.com` / import only | **Download enabled as an experimental source** (maintainers' decision, Dec 2026, no written authorization; removed if FTB objects) | — |
| D12 | Technic: value of the `build` parameter | `hermes` / other | Test and, if needed, contact Technic | — |
| D13 | Mod metadata format | packwiz `.pw.toml` (Prism-compatible) / own index | **packwiz + `x-hermes-*`**, reading `x-prismlauncher-*`. Optional SQLite cache. | — |
| D14 | Preferred provider when a mod exists on both | Modrinth / CurseForge / ask | **Modrinth** by default, configurable | — |
| D15 | Skin preview rendering | Software / wgpu offscreen / isometric | **Software rasterizer** in an isolated crate | — |
| D16 | Java fallback when Mojang has no runtime for the platform | Adoptium / Zulu / local detection only | **Adoptium API** + local detection **[validate licenses]** — Adoptium fallback implemented in `hermes-java` | — |
| D17 | Allowed domains in `.mrpack` | Strict (spec) / warning | **Strict** with an explicit-warning override — **implemented** (§5.1.4) | — |
| D18 | Trademark notice and privacy policy | — | Draft them (needed for D1's review and for the CurseForge key) | — |

---

## 10. References

- Minecraft Wiki — *Microsoft authentication* (former wiki.vg): https://minecraft.wiki/w/Microsoft_authentication
- Minecraft Wiki — *Mojang API*: https://minecraft.wiki/w/Mojang_API
- Minecraft Wiki — *Game files* / version JSON / *client.json*: https://minecraft.wiki/w/Client.json
- Microsoft — OAuth 2.0 auth code flow: https://learn.microsoft.com/entra/identity-platform/v2-oauth2-auth-code-flow
- Microsoft — Device code flow: https://learn.microsoft.com/entra/identity-platform/v2-oauth2-device-code
- Microsoft — Redirect URI restrictions (localhost/loopback): https://learn.microsoft.com/entra/identity-platform/reply-url
- Microsoft Q&A — "Invalid app registration" / XboxLive.signin: https://learn.microsoft.com/en-us/answers/questions/5768276/
- Minecraft API approval form: https://aka.ms/mce-reviewappid
- minecraft-launcher-lib — Microsoft Login: https://minecraft-launcher-lib.readthedocs.io/en/latest/tutorial/microsoft_login.html
- Modrinth API: https://docs.modrinth.com/api/ · mrpack format: https://support.modrinth.com/en/articles/8802351-modrinth-modpack-format-mrpack
- CurseForge API: https://docs.curseforge.com/rest-api/ · terms: https://support.curseforge.com/en/support/solutions/articles/9000207405
- Fabric Meta: https://meta.fabricmc.net/ · Quilt Meta: https://meta.quiltmc.org/
- NeoForge — versioning: https://docs.neoforged.net/docs/gettingstarted/versioning · 26.1: https://neoforged.net/news/26.1release/
- Prism Launcher — FTB removal: https://prismlauncher.org/news/ftb-removal
- Prism Launcher — source code (behavior reference: `buildconfig/BuildConfig.h`, `CMakeLists.txt`, `launcher/modplatform/*`, `launcher/minecraft/auth/*`): https://github.com/PrismLauncher/PrismLauncher
- Technic Solder: https://github.com/TechnicPack/TechnicSolder · community gist of the Platform API: https://gist.github.com/sleeyax/eb6fecd766f127175cd63c3ad42c52c1
- packwiz (`.pw.toml` format): https://packwiz.infra.link/reference/pack-format/

---

## 11. Local servers (`hermes-local-servers`)

Minecraft servers that run on this PC, created and managed by Hermes. Verified against the live
services on 2026-12-08 (gated e2e tests `crates/hermes-local-servers/tests/e2e.rs`).

### 11.1 Version catalogs and downloads

All metadata goes through `hermes-net`'s `HttpCache` (revalidation, offline fallback, 30 min TTL)
with an 8 MiB cap per response. Ids are validated before they are put in a URL or a file name.

| Kind | Endpoints | Hash | Verified range (2026-12) |
|---|---|---|---|
| Vanilla | `piston-meta.mojang.com/mc/game/version_manifest_v2.json` → version JSON `downloads.server` | SHA-1 | 1.2.5 – 26.4 releases + every snapshot. Versions **without** a server jar in the manifest: 1.0, 1.1, 1.2.1–1.2.4 and every alpha/beta/classic (67 ids). Every version from 1.5.2 up has one. |
| Paper, Folia | `fill.papermc.io/v3/projects/{paper,folia}/versions`, `…/versions/{v}/builds`, `…/builds/{id}` (`downloads["server:default"]`) — the v2 `api.papermc.io` is deprecated. Docs: <https://docs.papermc.io/misc/downloads-api> | SHA-256 | Paper 1.7.10 – 26.4; Folia 1.19.4 – 26.3 |
| Purpur | `api.purpurmc.org/v2/purpur[/{v}[/{build}[/download]]]` | MD5 only → verified **and** SHA-256 pinned (TOFU) | 1.14.1 – 26.3 |
| Fabric | `meta.fabricmc.net/v2/versions/{game,installer,loader/{game}}`; launcher jar `…/loader/{game}/{loader}/{installer}/server/jar` + vanilla `server.jar` (`fabric-server-launcher.properties`) | launcher: none → TOFU; vanilla: SHA-1 | 1.14 – 26.4 |
| Forge | `maven.minecraftforge.net/.../maven-metadata.xml`, `promotions_slim.json`; installer `forge-{mv}-installer.jar` (+`.sha1`) run with `--installServer`; 1.3.2–1.5.2: `forge-{mv}-universal.zip` merged into the vanilla server jar (jar mod) + FML `lib/` files from the verified corrections table | SHA-1 | 1.3.2 – 26.3 (live-tested 1.5.2, 1.7.10, 1.20.1) |
| NeoForge | `maven.neoforged.net/api/maven/versions/releases/net/neoforged/{neoforge,forge}`; installer + `.sha1` | SHA-1 | 1.20.1 – 26.4 |
| Mohist, Youer, Banner | `api.mohistmc.com/project/{p}/versions`, `/{v}/builds`, `/{v}/builds/{id}/download` (OpenAPI at `api.mohistmc.com/docs`; `mohistmc.com/api/v2` answers 410) | SHA-256 | Mohist 1.7.10 – 1.21.4 (1.21.4 has no builds yet), Youer 1.21.1 – 26.3, Banner 1.19.4 – 1.21.1 |
| Magma | GitHub releases of `magmamaintained/MagmaMaintained-{1.12.2,1.18.2,1.19.3,1.20.1}` (the `magmafoundation` API is gone) | none → TOFU | 1.12.2, 1.18.2, 1.19.3, 1.20.1 |
| Crucible | GitHub releases of `CrucibleMC/Crucible` (+ `libraries.zip`, extracted zip-slip safe) | none → TOFU | 1.7.10 |
| Thermos | GitHub releases of `CyberdyneCC/Thermos` (one jar per Forge build + `libraries.zip`) | none → TOFU | 1.7.10 (Java 8) |
| Arclight (Forge/NeoForge/Fabric) | GitHub releases of `IzzelAliz/Arclight`, asset `arclight-{loader}-{game}-{version}.jar` | GitHub asset `digest` (SHA-256) when present (uploads since mid-2025), else TOFU | Forge 1.14 – 1.21.1, NeoForge/Fabric 1.20.4 – 1.21.1 |

Not offered (no trustworthy public source): **MCPC+** and **Cauldron** (GitHub repositories
DMCA-blocked since 2014-09-05), **KCauldron** (its Maven `repo.prok.pw` is gone; only unofficial
re-uploads), **Ketting** (no release artifacts on GitHub; its own Maven is not public), pre-1.3.2
Forge servers. Hybrids are labelled experimental (`ServerKind::is_experimental`).

**TOFU pins** live in `<data>/meta/server-pins.json` (URL → SHA-256). The first download of a
hash-less artifact is pinned; any later download of the same URL must match or it is refused
(`LocalServerError::PinMismatch`).

**Java**: the vanilla version JSON `javaVersion.majorVersion` (Paper's `java.version.minimum`
when higher); Forge-family servers up to 1.16 need exactly Java 8
(`hermes_java::requires_java8_only`). Runtimes are picked/installed with `hermes-java`.

### 11.2 EULA

Verified by scanning the official server jars for the `eula` check: added in **1.7.10-pre1**
(2014-05-14); the 1.8 snapshots **14w20a – 14w28a** still lacked it (it returns in 14w28b).
Older servers ignore `eula.txt`. Hermes never writes `eula=true` on its own: only
`ServerRepo::accept_eula` (after the user's explicit agreement) writes it and records
`eula_accepted_at`. Duplicating a server resets it.

### 11.3 Running

- Default isolation **Job Object only** (`ServerIsolation::JobOnly`): killed with Hermes's Job
  handle only on Quit (servers keep running when the window closes), memory limit
  (Xmx × 1.5 + 512 MiB), no child processes, CPU/RAM accounting.
- `ServerIsolation::AppContainer`: AppContainer with `internetClient`, `internetClientServer` and
  `privateNetworkClientServer` (`hermes_sandbox::SpawnOptions::allow_inbound`), RW only on the
  server folder, data root on the virtual drive. **Measured on Windows 11 26200:** loopback
  isolation blocks connections from this PC in both directions (an unsandboxed client cannot
  reach the sandboxed listener on `127.0.0.1` or on the PC's LAN address, and a sandboxed Hermes
  game cannot reach a server on this PC either); Hermes never installs a loopback exemption
  (needs elevation). So the AppContainer mode only serves remote players, who also need a
  Windows Firewall rule. Vanilla, Paper and Forge 1.20.1 installers/servers run fine inside it.
- Forge/NeoForge installers always run in the AppContainer (network on, writes only to the
  server folder) unless the UI explicitly retries without it (`Installer::sandbox_installers`).

### 11.4 Content

- Plugins: Modrinth (`project_type:plugin`, loaders `paper`/`purpur`/`folia`/`spigot`/`bukkit`),
  Hangar (`hangar.papermc.io/api/v1`, platform `PAPER`, `fileInfo.sha256Hash`; external-only
  versions refused) and CurseForge class 5 "Bukkit Plugins" (SHA-1; `downloadUrl: null` →
  manual download). Mods: Modrinth/CurseForge (class 6 + `modLoaderType`). Data packs:
  Modrinth `datapack`, CurseForge class 6945.
- Data packs (1.13+, `supports_datapacks`): per-world list/enable/disable (`level.dat` when
  stopped; `datapack enable|disable "file/<name>"` while running), one data-pack library per PC
  shared with instances (`<data>/datapacks/`, `hermes_instance::datapack_library`). Packs added
  while the server runs stay disabled until the user applies them (`reload` + `datapack enable`).
- Worlds created in Hermes are pending (seed, type, feature packs) until activated; activation
  writes `level-seed`, `level-type`, `generate-structures` and `initial-enabled-packs`
  (`vanilla,<feature packs>`), and the server generates the world on its next start.

---

## 12. Bedrock Edition (`hermes-bedrock`)

| What | How |
|---|---|
| Install | Package family `Microsoft.MinecraftUWP_8wekyb3d8bbwe` (`PackageManager`). Version `1.26.7101.0` is shown as `26.71`. |
| Get the game | `ms-windows-store://pdp/?PFN=<family>`; Hermes then polls for the package. The Store downloads and updates it. |
| Update check | Before "Play": `store.exe update <family> --apply false --format jsonl` (Store CLI, in `%LOCALAPPDATA%\Microsoft\WindowsApps`). Only `StoreUpdateAvailable` offers the Store page or "Play anyway"; a missing CLI, an error, a timeout or any other status opens the game. Hermes never passes `--apply true`. The status name comes from the CLI's binary **[to be confirmed with a real pending update]**. |
| Account | The game signs in with the Xbox app's account. Hermes cannot set it; `xbox:` opens the app. |
| Ownership | `product_minecraft_bedrock` / `game_minecraft_bedrock` in `/entitlements/mcstore` **[to be confirmed with a real account]**. Advisory only: it never blocks playing. |
| Data | `%APPDATA%\Minecraft Bedrock\Users\<id>\games\com.mojang` (most recently used player): `minecraftWorlds/<id>/{levelname.txt,world_icon.jpeg,level.dat}` and `minecraftpe/external_servers.txt` (`index:name:host:port:timestamp`; the index is the position in the list), `minecraftpe/recentlyPlayed/*.json` (recent experiences and servers). Read only, except the server list: add, edit, remove and reorder rewrite it with the game closed, keep a backup in Hermes' data folder and refuse a file with unknown lines. The format is undocumented **[to be confirmed: the order the game displays]**. |
| Launch | `minecraft://`, `minecraft://connect/?serverUrl=<host>&serverPort=<port>`, `minecraft://?load=<world id>`, `minecraft://joinExperience?experienceId=<uuid>` ([Microsoft](https://learn.microsoft.com/en-us/minecraft/creator/reference/content/deep-links)), `minecraft://openServersTab` ([community list](https://github.com/phasephasephase/MCBEProtocolURIs), read from 1.21.2) **[to be confirmed on current builds]**. |
| Session | Process `Minecraft.Windows.exe`; over when it exits or its window has been gone for 5 s (the process can linger). "Stop" posts `WM_CLOSE`; quitting Hermes leaves the game running. |

`instance.toml` of a Bedrock instance has `game.version = "bedrock"` and a `[bedrock]` table with the target (`menu`, `world`, `server`). The schema stays at version 1: older launchers list the instance but cannot resolve that version.

