# Hermes Client — Design system

Visual source of truth: `HermesClient.pen` (variables + components). This document describes the rules for the
GPUI implementation (crate `hermes-theme` + components in `hermes-app`, built on gpui-component 0.13 through
`gpui-kit`; see `01-architecture.md` §3).

## 1. Principles

1. **Functional before decorative.** No gradients, shadows or illustrations without meaning. Color signals state.
2. **State is always visible.** Running, installing, outdated, unsafe: every state has an icon, a color and text.
   Color is never the only signal.
3. **Context is preserved.** Actions that lead to another screen carry the context; for example, "Browse content"
   from an instance locks the game version and loader in Discover.
4. **Destructive actions are reversible or confirmed.** Removing a mod moves it to the instance trash (undo for 10
   s). Turning the sandbox Off requires explicit confirmation.
5. **Level grids.** Every grid item (cards, tiles, themes) has a fixed height defined in the component. Long text is
   truncated and never pushes the height. In GPUI, that is an explicit height on the element, not "hug content".
6. **Tool density.** Compact lists and tables, with 13 px text as the base, as in a desktop app and not a landing
   page.
7. **Every string is localized.** No user-facing text is hard-coded: it comes from Fluent (`en-US` default and
   fallback, `pt-BR`), so layouts must tolerate longer translations (truncation with a tooltip, never clipping a
   control). Numbers, dates and durations follow the locale (`10,532 h` vs `10.532 h`).

## 2. Tokens

All components use **only tokens**, never literal colors. Exceptions: instance art and skins.

| Token | Use | Hermes (default) |
|---|---|---|
| `bg` | Window/content background | `#0E1217` |
| `rail` | Side navigation bar, console | `#0A0D11` |
| `surface` | Cards, tables, panels | `#151A21` |
| `surface2` | Hover, secondary buttons, chips, title bar caption-button hover | `#1B222B` |
| `surface3` | Selected segment, tracks | `#232B36` |
| `border` / `borderStrong` | Dividers / modal borders and soft focus | `#252D38` / `#334050` |
| `text` / `muted` / `subtle` | Primary / secondary / tertiary text | `#E5E9EF` / `#98A3B3` / `#677385` |
| `accent` / `accentHover` / `accentSoft` / `accentFg` | Primary action, selection | `#4F8CFF` / `#6A9EFF` / 12% / `#FFFFFF` |
| `success`/`warning`/`danger` (+ `Soft`) | Semantic states (`danger` is also the close-button hover in the title bar) | `#3DBE7E` / `#E8A93A` / `#F0605D` |
| `overlay` | Modal scrim | `#05070ACC` |

Themes: `hermes`, `light`, `dracula`, `onedark`, `darcula`, `classic`. The values of each theme are in the `.pen`
variables and in `hermes-theme`'s built-in themes. The accent color chosen by the user overrides `accent*`
(`accentHover` is derived, `accentSoft` keeps the theme's opacity and `accentFg` is picked for contrast) and the
rest of the theme stays the same.

**Contrast:** `text` on `bg` and `surface` must exceed 7:1, and `muted` 4.5:1 (AA). `subtle` is only for
non-essential metadata and never the only label of a control. Imported themes go through the same validator when
they load (`hermes_theme::validate_contrast`).

**Typography:** Inter (UI) and JetBrains Mono (versions, paths, logs, arguments), both embedded in the binary
(SIL OFL 1.1); if registration fails, the UI falls back to the system UI font.

| Role | Size/weight |
|---|---|
| Page title | 22–24 / 700, tracking −0.3 |
| Section title | 15 / 600 |
| Body / controls | 13 / 400–500 |
| Metadata | 12 / 400 |
| Column/section label | 11 / 600, uppercase, tracking +0.5 |

**Spacing:** 4 px scale (4, 6, 8, 10, 12, 14, 16, 18, 20, 24, 28). Page padding `24×28`.
**Radii:** 6 (small controls), 8 (inputs/buttons), 10–12 (cards/panels), 14 (modals).

## 3. Theme format (TOML)

```toml
[meta]
name = "Dracula"
id = "dracula"
base = "dark"          # inherits any missing values
schema = 1

[colors]
bg = "#282A36"
surface = "#2E303E"
accent = "#BD93F9"
# ... other tokens
```

User themes live in `<config>/themes/*.toml` (`DataDirs::themes()`; on Windows under `%APPDATA%\HermesClient`)
and are reloaded live. A missing token takes its value from `base` (`dark`, `light` or a built-in theme id). An
unknown `schema` or `base`, or a file larger than 256 KiB, is rejected. If the contrast is invalid, the UI warns
but loads the theme anyway.

## 4. Components (in the `.pen`)

| Component | Variants / states |
|---|---|
| `App/Shell` | Rail (Library, Discover, Skins; Settings and account at the bottom), top bar with history, breadcrumb, search/commands (Ctrl K), "running" pill with stop, tasks button with badge. Content in a slot. The top bar is also the **custom title bar** (below) |
| Title bar | Drag region over the top bar; caption buttons (minimize, maximize/restore, close) 46 px wide, theme-aware: hover `surface2`, close hover `danger`, Fluent tooltips. Windows: native snap and snap layouts; macOS: native traffic lights, the rail leaves room for them; Linux: client-side decorations |
| `Nav/Item` | Normal, hover (`surface2`), active (`accentSoft` + `accent` icon) |
| `Instance/Card` | **Fixed height (126 px)** across the whole grid, whatever the content. Name on one line with an ellipsis and a tooltip with the full name. Short status (`3 days ago`, `v2.14 available`) plus a play-time badge. States: idle, running (button becomes stop), update, installing (cancel), scanner alert (red shield) |
| `Icon/Tile` | Fixed height. Label on up to 2 lines with an ellipsis, top-aligned, to keep grid rows level. Used by the instance icon picker (screen 15) |
| `Instance/Header` | Art (with a pencil to change the icon), title, chips (MC, loader, Java, sandbox), play-time stats (Play time, Last session, Sessions), Play button with a menu (offline, server, open folder), tabs |
| Buttons | Primary, secondary, ghost, icon; height 34 (30 in dense bars) |
| Inputs | Text, select, numeric with unit, search with shortcut |
| Segmented, Toggle, Checkbox, Radio card | Used to pick the loader, GC, sandbox profiles (Strict/Balanced/Off), themes |
| Table | Uppercase header, 48–52 px rows, selection with `accentSoft`, floating batch bar |
| Keycap | Normal, capturing (`accent`), conflict (`warning`) |
| Banner | Info, success, warning, danger, always with an action when there is one |
| Toast/Task | Progress, paused, error with action, done |

## 5. Interaction patterns

- **Command palette (Ctrl K):** searches instances, installed mods, screens and actions ("Play Cobblemon", "Open
  logs folder", "Change theme"). It is the main shortcut for power users.
- **Context menu** on cards and rows: Play, Play offline, Edit, Duplicate, Move to group, Export, Open folder,
  Delete.
- **Drag and drop:** jars/zip/mrpack onto the window imports them or adds them to the open instance; cards between
  groups; servers to reorder.
- **Editing locked while playing:** while the instance is running, controls, servers and jar mods are read-only, with a
  banner explaining why and a "Stop instance" action. Content (mods, resource packs, shaders, data packs) stays
  editable with an info banner; files the game holds open report "in use".
- **Settings inheritance:** each section shows "Override global". When off, the section shows the inherited values
  read-only, without hiding anything.
- **Early validation:** JVM arguments, offline names, server addresses and Java paths are validated while typing.
  Errors show the line and the reason.
- **Actionable errors:** every failure says what happened and what to do. Example: a mod blocked by CurseForge,
  with a "Download manually" button.
- **Useful empty states:** the empty library offers "Create instance", "Import" and "Explore modpacks".

## 6. Keyboard shortcuts

| Shortcut | Action |
|---|---|
| Ctrl K | Command palette |
| Ctrl N | New instance |
| Enter (focused card) | Play |
| Ctrl F | Filter the current list (library, instance content) |
| Alt ← / Alt → | Back / forward |
| Ctrl , | Settings |
| Del | Remove selection (with undo) |
| Esc | Close modal / clear selection / cancel key capture |

Ctrl K, Ctrl N, Ctrl F, Ctrl , and Alt ← / Alt → are **customizable** in Settings → Shortcuts (⌘ instead of
Ctrl on macOS). Each action has a primary chord plus aliases, persisted in `config.toml` under `[shortcuts]`
(action id → list of GPUI keystrokes, only actions that differ from the defaults). Rules
(`crates/hermes-app/src/shortcuts.rs`):

- A chord needs Ctrl, Alt or ⌘; only F1–F24 work alone. Letters, digits, symbols, Space, Tab, Enter, arrows,
  Backspace/Delete, Home/End/Page keys without a modifier are refused (text input and focus navigation).
- Clipboard/undo chords (Ctrl/⌘ + A C V X Z Y, Shift+Z) and OS chords (Alt+F4, Alt+Tab, Ctrl+Esc, Alt+Esc,
  Alt+Space, Ctrl+Alt+Del, Ctrl+Shift+Esc, any Win/Super combination; ⌘Q ⌘W ⌘H ⌘M ⌘Tab ⌘Space ⌘\` ⌥⌘Esc
  ⇧⌘3/4/5 on macOS) are refused.
- Esc alone stays "close / clear". It may be added to **Back** only, and then runs only when there is nothing to
  close. Esc with a modifier is an ordinary chord.
- A chord belongs to one action; assigning a used chord asks to move it ("Replace") or cancel.
- Tab, Enter and Esc (above) are fixed.

All controls are reachable with Tab, with a 2 px `accent` focus ring. Reduce motion follows the operating system
(and can be set in Settings → Appearance).

## 7. Iconography

Lucide (ISC, with MIT parts) as the single icon library, shipped through `gpui-kit-assets`. App icon: an "H" with a
wing (a reference to Hermes), with a blue gradient `#6AA2FF → #2F5FCB`. Platform logos (Modrinth, CurseForge etc.)
only appear as each brand's official files, following their guidelines. They are never redrawn.
