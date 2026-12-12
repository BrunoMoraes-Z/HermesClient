# Hermes Client — Share world

| Field | Value |
|---|---|
| Document | 07-share-world |
| Status | Implemented (opt-in, experimental) |
| Date | 2026-12-11 |
| Scope | The "Share world" feature: peer-to-peer tunnel, invite format, wire protocol, host/guest behaviour, sandbox interaction, persistence |
| Crates | `hermes-tunnel` (no UI), `hermes-app` (`services::share_world`, `ui::share_world`) |

## 1. Goal

Play with friends on a world opened to LAN without opening router ports, renting a server or
installing a mod. The game is unchanged: the host's world listens on its LAN port, and each guest
connects its game to an address on its own PC (`127.0.0.1:<port>`). Hermes carries the bytes
between them over [iroh](https://github.com/n0-computer/iroh) (QUIC with hole punching; n0's public
relays forward encrypted traffic when a direct path cannot be established). Same concept as
`dumbpipe listen-tcp` / `connect-tcp`, with our own invite and handshake (not wire-compatible with
dumbpipe).

The feature is off by default (Settings → Experimental features → Share world, `[features]
share_world` in `config.toml`). Shortcut: Ctrl+Shift+W.

## 2. Architecture

- `hermes-tunnel`: `ShareNode` (one iroh endpoint per process, shared by both roles so the peer ID a
  host blocks is the guest's stable identity), `HostSession`, `GuestSession`, `Ticket`, `Blocklist`,
  `detect_lan_port`. Sessions publish snapshots through `tokio::sync::watch`; errors are typed and
  implement `Localize`. It depends on `hermes-core`, `hermes-store` (secret store trait, atomic JSON),
  `tokio` and `iroh` only.
- `hermes-app`: `services::share_world::ShareWorld` (GPUI entity, global) owns the sessions for the
  whole process; `ui::share_world` renders the two tabs. Lifecycle: tunnels live as long as the
  process (hidden in the tray or headless while a game runs included) and end on quit (guests are
  told the host stopped) or when the feature is turned off.

## 3. Invite ticket

`hermes1` + lowercase base32 (RFC 4648, no padding) of:

```text
version u8 (= 1) | host endpoint id [32] | invite secret [16] | address count u8 | addresses…
address = 0 | ipv4 [4] | port u16be  /  1 | ipv6 [16] | port u16be  /  2 | len u16be | relay URL
```

The host publishes tickets without addresses: the guest finds the host through iroh's address
lookup (n0 DNS/pkarr). This keeps the code stable across network changes and does not reveal the
host's IP. Parsing tolerates whitespace and letter case (copy and paste), and rejects texts over
4 KiB, unknown versions, truncated or trailing data. `Debug` of a ticket never shows the secret.

- **New code** replaces only the invite secret: the old code stops working, connected guests stay.
- **Keep the same code** stores the invite secret in the encrypted vault (`share-world-invite`).
- The endpoint secret key (peer ID) is stored in the vault (`share-world-identity`).

## 4. Wire protocol (ALPN `hermes/share-world/1`)

1. The guest opens a control bidirectional stream: `"HSW1" | secret [16] | nickname len u8 |
   nickname` (1–32 characters, no control characters).
2. The host replies with one status byte: `0` accepted, `1` pending (a second byte follows once the
   host decides), `10` wrong/old code, `11` blocked, `12` declined, `13` not hosting, `14` bad request.
   The secret is compared in constant time. Blocked peers are refused before reading anything else.
3. Each Minecraft TCP connection of the guest is a new bidirectional stream starting with `0x01`;
   the host connects it to `127.0.0.1:<LAN port>` and forwards bytes unchanged.
4. Application close codes: `0` normal, `1` kicked, `2` blocked, `3` refused, `4` host stopped,
   `5` replaced (same peer connected again).

Guests reconnect automatically (up to 5 attempts, exponential backoff 1–16 s) after a lost
connection or a failed attempt; kicked, blocked, refused, wrong code and host stopped are final. The
local address stays the same across reconnections.

## 5. Host

- The LAN port comes from the running game's log (`Started serving on N`, `Local game hosted on
  port N`, `Started on N` for 1.7–1.12; `GameSession::lan_port`) or is typed by the user. Starting
  fails when nothing accepts connections on `127.0.0.1:<port>`.
- Live list of guests (nickname, peer ID, direct/relay path, RTT, connected time) refreshed every
  second; pending requests with accept/decline (expire after 10 minutes).
- Kick closes the connection (the guest may come back with the code). Block adds the peer ID to
  `<data>/share-world/blocklist.json` and refuses it with any code.
- When a forwarded connection cannot reach the world (closed, reopened on another port), the
  screen says so and offers the newly detected port.

## 6. Guest

- The listener binds `127.0.0.1` only (requested port, default 25565; the next 10 ports, then any
  free one, when busy).
- "Add to server list" writes `Shared world (<host id>)` → `localhost:<port>` into the chosen
  instance's `servers.dat` (refused while that instance runs).

## 7. Sandbox

AppContainer network isolation treats every address of the PC as loopback (`02-sandbox.md`,
`hermes-sandbox/README.md`, "Servers on this PC"):

- **Guest:** the game connects *out* to `127.0.0.1`. It needs the instance's "Servers on this PC"
  permission (loopback exemption) and network "Allow all". Balanced allows it; Strict denies it, so
  the screen offers to allow it for the chosen instance (per-instance override, next launch).
- **Host:** the launcher would connect *into* the AppContainer, and inbound loopback stays blocked
  even with the exemption (measured). A world opened to LAN by an isolated game cannot be shared.
  The screen detects it (`GameSession::isolated`) and offers "Relaunch without sandbox to host":
  the instance's next launch only runs Job Object only (`RunningSessions::unsandboxed_once`,
  `LaunchOptions::unsandboxed`); its saved policy does not change.

## 8. Tests

`crates/hermes-tunnel/tests/tunnel.rs` runs host and guests over loopback with relays and address
lookup disabled (no internet): forwarding (several guests, large payloads), wrong/replaced code,
manual approval, kick and block, stop, start errors, unreachable world and port change, busy local
port fallback. Unit tests cover the ticket format, handshake encoding, blocklist and identity
storage, and LAN port detection.
