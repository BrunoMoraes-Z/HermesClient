# hermes-app — en-US (default and fallback)

app-title = Hermes Client

## Navigation
nav-library = Library
nav-discover = Discover
nav-skins = Skins
nav-settings = Settings
topbar-search = Search or run a command…
rail-version = v{ $version }
rail-version-tip = Hermes Client { $version } — About & updates
rail-update-available = Update available: { $version }

## Common actions
action-play = Play
action-stop = Stop
action-cancel = Cancel

## Units and time
hours-short = { $hours } h
duration-hours-minutes = { $hours } h { $minutes } min
time-never = Never played
time-today = Today
time-yesterday = Yesterday
time-days-ago = { $count ->
    [one] { $count } day ago
   *[other] { $count } days ago
}
time-weeks-ago = { $count ->
    [one] { $count } week ago
   *[other] { $count } weeks ago
}
time-months-ago = { $count ->
    [one] { $count } month ago
   *[other] { $count } months ago
}
time-years-ago = { $count ->
    [one] { $count } year ago
   *[other] { $count } years ago
}

## Library
library-subtitle = { $instances ->
    [one] { $instances } instance
   *[other] { $instances } instances
} in { $groups ->
    [one] { $groups } group
   *[other] { $groups } groups
} · { $hours } h played · { $size }
library-instance-count = { $count ->
    [one] { $count } instance
   *[other] { $count } instances
}
library-import = Import
library-new-instance = New instance
library-filter-placeholder = Filter instances
library-filter-all = All
library-group-by = Group:
library-group-groups = Groups
library-group-loader = Loader
library-group-version = Minecraft version
library-group-none = None
library-sort-name = Name
library-sort-play-time = Play time
library-sort-created = Recently added
library-sort-version = Minecraft version
library-sort-ascending = Ascending order (click to reverse)
library-sort-descending = Descending order (click to reverse)
library-section-version = Minecraft { $version }
library-sort-by = Sort:
library-sort-last-played = Last played
library-no-results = No instances match the filter.

## Instance status
status-running = Running
status-update-available = v{ $version } available
status-installing = Installing { $percent }%
status-alerts = { $count ->
    [one] { $count } alert
   *[other] { $count } alerts
}
sandbox-ok = Sandbox active, scanner found nothing
sandbox-alert = The scanner found suspicious files

## Sandbox profiles
sandbox-profile-strict = Strict
sandbox-profile-balanced = Balanced
sandbox-profile-off = Off

## Instance page
instance-not-found = Instance not found
instance-change-icon = Change icon
instance-sandbox-chip = Sandbox: { $profile }
instance-sandbox-chip-overrides = Sandbox: { $profile } +{ $count }
instance-stat-play-time = Play time
instance-stat-last-session = Last session
instance-stat-sessions = Sessions
instance-tab-content = Content
instance-tab-worlds = Worlds
instance-tab-servers = Servers
instance-tab-controls = Controls
instance-tab-logs = Logs
instance-tab-settings = Settings

## Content tab
content-kind-mods = Mods
content-kind-resource-packs = Resource packs
content-kind-shaders = Shaders
content-add-file = Add file
content-browse = Browse content
content-running-hint = The game is running. You can still add content: new mods load the next time you start the game, resource packs and shaders can be turned on in the game's options. Files the game is using can only be removed or updated after you close it.
content-filter-placeholder = { $count ->
    [one] Filter { $count } mod
   *[other] Filter { $count } mods
}
content-filter-all = All
content-filter-updates = Updates · { $count }
content-filter-disabled = Disabled · { $count }
content-filter-alerts = Alerts · { $count }
content-check-updates = Check for updates
content-update-all = Update all
content-col-active = Active
content-col-name = Name
content-col-version = Version
content-col-source = Source
content-col-status = Status
content-source-local = Local
content-local-file = Local file
content-status-verified = Hash verified
content-status-update = Update
content-status-disabled = Disabled
content-status-unverified = Not verified
content-no-results = No mods match the filter.
batch-selected = { $count } selected
batch-update = Update
batch-disable = Disable
batch-change-version = Change version
batch-remove = Remove
batch-esc-hint = Esc to clear

## Command palette and tasks
palette-placeholder = Search instances, screens and actions
palette-new-instance = New instance
palette-open-instance = Open { $name }
palette-change-theme = Theme: { $name }
palette-kind-screen = Screen
palette-kind-instance = Instance
palette-kind-action = Action
palette-empty = Nothing found.
palette-footer = Enter to run · Esc to close
tasks-title = Tasks
tasks-done = Done

## New instance
new-instance-title = New instance
new-instance-body = The creation wizard (version, loader, sandbox profile) arrives in the next phase.

## Placeholders
under-construction-title = Under construction
under-construction-body = This screen is part of the prototype and will be implemented in the next phases.

## Settings
settings-appearance = Appearance
settings-java = Java and memory
settings-sandbox = Default sandbox
settings-downloads = Downloads and storage
settings-shortcuts = Shortcuts
settings-advanced = Advanced
settings-about = About & updates
appearance-subtitle = Themes are TOML files in themes/ — you can create and share your own.
appearance-accent = Accent color
appearance-accent-desc = Overrides the accent of the current theme.
appearance-accent-reset = Theme default
appearance-language = Language
appearance-language-desc = Interface language. "System" follows the operating system.
language-system = System
appearance-follow-system = Follow system theme
appearance-follow-system-desc = Switches between Hermes and Light following the operating system.
appearance-density = Density
appearance-density-desc = Row height and spacing in lists.
appearance-density-compact = Compact
appearance-density-comfortable = Comfortable
appearance-reduce-motion = Reduce motion
appearance-reduce-motion-desc = Respects the system accessibility preference.

## Built-in theme names
theme-name-hermes = Hermes
theme-name-light = Light
theme-name-dracula = Dracula
theme-name-onedark = One Dark Pro
theme-name-darcula = Darcula
theme-name-classic = Classic

## Window caption buttons
window-minimize = Minimize
window-maximize = Maximize
window-restore = Restore
window-close = Close

## Common actions (services layer)
action-undo = Undo
action-play-offline = Play offline
action-edit = Edit
action-duplicate = Duplicate
action-move-to-group = Move to group
action-open-folder = Open folder
action-delete = Delete
action-stop-instance = Stop instance
action-preparing = Preparing…
action-join-server = Join server
action-open-world = Open world
action-quick-join = Join a server or world
breadcrumb-accounts = Accounts and skins
palette-play-instance = Play { $name }
instance-copy-name = { $name } (copy)

## Errors and notifications
error-title-generic = Something went wrong
error-internal = An internal error occurred. Copy the details and report it if it keeps happening.
toast-instance-duplicated = Created “{ $name }”.
toast-instance-deleted = “{ $name }” moved to the trash.
toast-content-removed = { $count ->
    [one] { $count } file moved to the trash.
   *[other] { $count } files moved to the trash.
}
toast-updates-found = { $count ->
    [0] Everything is up to date.
    [one] { $count } update available.
   *[other] { $count } updates available.
}

## Jobs
job-launch = Preparing { $name }
job-cancelled = Cancelled.
job-check-updates = Checking updates · { $name }
job-update-content = Updating { $name }
stage-preparing = Preparing
stage-resolving-version = Resolving version
stage-downloading-libraries = Downloading libraries
stage-downloading-assets = Downloading assets
stage-downloading-client = Downloading the game
stage-installing-loader = Installing the mod loader
stage-installing-java = Installing Java
stage-extracting-natives = Extracting natives
stage-verifying-files = Verifying files
stage-scanning-content = Checking content
stage-downloading-content = Downloading content
stage-launching = Launching
tasks-active = { $count ->
    [0] Nothing running
    [one] { $count } active
   *[other] { $count } active
}
tasks-empty = No tasks yet.
tasks-clear-finished = Clear finished
tasks-queued = Waiting
tasks-retrying = Retrying (attempt { $attempt })
tasks-paused = Paused
tasks-cancelled = Cancelled
tasks-failed = Failed: { $title }

## Library (real data)
library-ungrouped = Ungrouped
library-loading = Loading…
library-broken = { $count ->
    [one] { $count } instance could not be read (invalid instance.toml).
   *[other] { $count } instances could not be read (invalid instance.toml).
}
library-empty-title = Your library is empty
library-empty-body = Create an instance, import a modpack file or explore modpacks.
library-explore-modpacks = Explore modpacks

## Instance page (real data)
instance-locked-running = The instance is running: content, controls and servers are read-only until it closes.
instance-read-only = Read-only
content-loading = Loading content…
content-empty = Nothing here yet. Add files or browse content.
content-status-pending = Not checked
batch-enable = Enable

## Servers tab
action-change = Change
action-save = Save
servers-title = Server list
servers-synced = Synced with the game's servers.dat
servers-refresh = Refresh status
servers-add = Add server
servers-import = Import
servers-import-tip = Add the servers of a servers.dat file (the list the game saves when you add a server in Multiplayer)
servers-import-dialog = Import servers from servers.dat
servers-import-filter = Minecraft server list
servers-import-empty = That file has no servers.
servers-import-done = { $added ->
    [0] No new servers: { $duplicates } already in this list.
    [one] 1 server imported{ $duplicates ->
        [0] .
       *[other] ; { $duplicates } already in this list.
    }
   *[other] { $added } servers imported{ $duplicates ->
        [0] .
       *[other] ; { $duplicates } already in this list.
    }
}
servers-edit = Edit server
servers-empty = No servers yet. Add one to join it from the launcher.
servers-join = Join
servers-offline = Offline
servers-pinging = Checking…
servers-auto-join-tag = Auto-join
servers-version-protocol = Java { $version } · protocol { $protocol }
servers-field-name = Name
servers-field-address = Address
servers-address-hint = Optional port (default 25565). SRV records are resolved.
servers-field-textures = Server resource packs
servers-textures-prompt = Ask
servers-textures-enabled = Allow
servers-textures-disabled = Block
servers-auto-join = Join automatically when playing
servers-auto-join-desc = Uses Quick Play (1.20+) or --server on older versions
servers-policy-list = Sandbox network policy: “Only servers in this list”. Other addresses are blocked during the session.
servers-policy-all = Sandbox network policy: network allowed. Servers outside this list can be reached.
servers-policy-blocked = Sandbox network policy: no network. Only singleplayer works.

## Controls tab
key-action-forward = Walk Forwards
key-action-left = Strafe Left
key-action-back = Walk Backwards
key-action-right = Strafe Right
key-action-jump = Jump
key-action-sneak = Sneak
key-action-sprint = Sprint
key-action-attack = Attack/Destroy
key-action-use = Use Item/Place Block
key-action-pickItem = Pick Block
key-action-spectatorHotbar = Select Spectator Action
key-action-drop = Drop Selected Item
key-action-inventory = Open/Close Inventory
key-action-swapHands = Swap Item With Offhand
key-action-swapOffhand = Swap Item With Offhand
key-action-hotbar-1 = Hotbar Slot 1
key-action-hotbar-2 = Hotbar Slot 2
key-action-hotbar-3 = Hotbar Slot 3
key-action-hotbar-4 = Hotbar Slot 4
key-action-hotbar-5 = Hotbar Slot 5
key-action-hotbar-6 = Hotbar Slot 6
key-action-hotbar-7 = Hotbar Slot 7
key-action-hotbar-8 = Hotbar Slot 8
key-action-hotbar-9 = Hotbar Slot 9
key-action-repeatRecipeOrTrade = Repeat Last Recipe or Trade
key-action-chat = Open Chat
key-action-playerlist = List Players
key-action-command = Open Command
key-action-socialInteractions = Social Interactions Screen
key-action-otherPlayers = Other Players
key-action-friends = Friends
key-action-quickActions = Quick Actions
key-action-streamStartStop = Start/Stop Stream
key-action-streamPauseUnpause = Pause/Unpause Stream
key-action-streamCommercial = Show Stream Commercials
key-action-streamToggleMic = Push To Talk/Mute
key-action-toggleGui = Toggle HUD
key-action-debug-overlay = Debug Overlay
key-action-debug-modifier = Debug Modifier
key-action-debug-reloadChunk = Reload Chunks
key-action-debug-showHitboxes = Show Hitboxes
key-action-debug-showChunkBorders = Show Chunk Borders
key-action-debug-copyLocation = Copy Location
key-action-debug-crash = Crash Game
key-action-saveToolbarActivator = Save Hotbar Activator
key-action-loadToolbarActivator = Load Hotbar Activator
key-action-fog = Toggle Fog
key-action-screenshot = Take Screenshot
key-action-togglePerspective = Toggle Perspective
key-action-smoothCamera = Toggle Cinematic Camera
key-action-fullscreen = Toggle Fullscreen
key-action-spectatorOutlines = Highlight Players (Spectators)
key-action-advancements = Advancements
key-action-toggleSpectatorShaderEffects = Toggle Spectator Shader Effects
key-unbound = Not bound
key-mouse-left = Left Click
key-mouse-right = Right Click
key-mouse-middle = Middle Click
key-mouse-button = Mouse { $n }
key-space = Space
key-left-shift = Left Shift
key-right-shift = Right Shift
key-left-control = Left Ctrl
key-right-control = Right Ctrl
key-left-alt = Left Alt
key-right-alt = Right Alt
controls-categories = Categories
controls-category-mods = Mods
controls-search-placeholder = Search action or key
controls-format-named = options.txt · 1.13+ format
controls-format-legacy = options.txt · legacy format (LWJGL 2)
controls-restore-defaults = Restore defaults
controls-default = Default
controls-default-is = Default: { $key }
controls-press-key = Press a key…
controls-capture-hint = Esc cancels · Backspace clears
controls-empty = No keybinds here.
controls-footer = Changes are written to options.txt while the game is closed. Unknown lines and mod keybinds are preserved.
controls-conflict = Conflict: “{ $key }” is used by { $actions }.{ $count ->
    [one] {""}
   *[other] {" "}({ $count } conflicts)
}
controls-pending = { $count ->
    [one] { $count } change pending: it is applied when the game closes.
   *[other] { $count } changes pending: they are applied when the game closes.
}

## Logs tab
logs-filter-placeholder = Filter log
logs-current-session = Current session · { $time }
logs-last-session = Last session · { $time }
logs-no-session = No session yet
logs-live = Live session
logs-history = Previous sessions
logs-refresh-history = Refresh list
logs-follow = Follow the end
logs-copy = Copy visible lines
logs-open-folder = Open logs folder
logs-empty = Start the game to see its output here, or pick a previous session.
logs-compressed = This log is compressed (.log.gz). Open the logs folder to read it.
logs-simulated = Simulated session: the launch pipeline is not connected yet, so no game process was started.
logs-running-pid = Running · PID { $pid }
logs-not-running = Not running
logs-line-count = { $count ->
    [one] { $count } line
   *[other] { $count } lines
}
logs-sandbox-events = { $count ->
    [one] { $count } sandbox event in this session
   *[other] { $count } sandbox events in this session
}

## Instance settings
settings-override-global = Override global
inst-settings-general = General
inst-settings-java = Java and memory
inst-settings-sandbox = Sandbox and network
inst-settings-read-only = This instance was created by a newer Hermes version: settings are read-only.
inst-settings-general-desc = Name, group, icon and notes of the instance.
inst-settings-name = Name
inst-settings-group = Group
inst-settings-notes = Notes
inst-settings-created = Created on { $date }
java-install-title = Java installation
java-managed-title = Automatic (Java { $major } managed by Hermes)
java-managed-desc = Downloads and updates the right runtime when needed.
java-recommended = Recommended
java-detect = Detect again
java-detecting = Detecting…
java-browse = Browse executable…
memory-title = Memory
memory-min = Minimum (-Xms)
memory-max = Maximum (-Xmx)
memory-apply-recommendation = Apply recommendation
gc-title = Garbage collector and performance
gc-desc = Presets tested per Java version. Flags invalid for the selected JVM are blocked before launch.
gc-g1 = G1GC
gc-g1-desc = Default, stable
gc-zgc = Generational ZGC
gc-zgc-desc = Java 21+, minimal pauses
gc-shenandoah = Shenandoah
gc-shenandoah-desc = Low latency
gc-custom = Custom
gc-custom-desc = Only manual flags
args-title = Custom arguments
args-desc = Added after the preset. One argument per line or separated by spaces.
args-global = Global arguments (applied first): { $args }
args-line-error = Line { $line }: { $message }
args-check = Check with the selected Java
env-title = Environment variables
env-add = Add variable
sandbox-status-on = This instance runs isolated
sandbox-status-off = This instance runs without isolation
sandbox-tech-windows = Windows AppContainer + Job Object
sandbox-tech-unix = bubblewrap / Landlock (Linux) · App Sandbox (macOS)
advisory-title = Known vulnerability in Minecraft { $version }: Minecraft2Shell
advisory-body = Crafted fonts in resource packs can run native code. Keep server resource packs disabled; the sandbox contains the rest.
advisory-action = Disable server packs
toast-server-packs-disabled = Server resource packs disabled for this instance.
sandbox-profile-title = Isolation profile
sandbox-profile-desc = Sets the defaults below. You can adjust individual permissions.
sandbox-profile-strict-desc = No network outside the list, no links/clipboard, no server packs, no extra folders, and mods cannot load native libraries they extract themselves.
sandbox-profile-balanced-desc = Network allowed for servers; links and clipboard ask for confirmation. Recommended.
sandbox-profile-off-desc = The game runs with the same permissions as you. Not recommended.
sandbox-off-confirm = Without the sandbox, mods can read your files, browsers and credentials. Turn it off anyway?
sandbox-off-ok = Turn off
perm-title = Permissions
perm-desc = Each permission follows the profile unless you override it for this instance. Enforced by the operating system; changes apply on the next launch.
perm-files = Files
perm-files-desc = Only the instance folder (read and write). mods/, Java, libraries and assets are read-only.
perm-network = Network
perm-network-desc = Servers in the list + Mojang/Microsoft services. The strict list on Windows needs the helper service.
perm-loopback = Servers on this PC
perm-loopback-desc = Join servers running on this computer: localhost, its own network address and Docker or WSL. Also lets the game reach other local services, so Strict blocks it.
perm-gpu = GPU and audio
perm-gpu-desc = Access to the graphics driver and audio output.
perm-microphone = Microphone
perm-microphone-desc = Needed by voice chat mods (Simple Voice Chat, Plasmo Voice).
perm-server-packs = Server resource packs
perm-server-packs-desc = Downloaded by the game when joining servers. Fonts and shaders are scanned between sessions.
perm-clipboard = Clipboard
perm-clipboard-desc = Mediated by Hermes: reading asks for confirmation.
perm-links = Open links and files
perm-links-desc = The game asks Hermes; you confirm before it opens.
perm-children = Child processes
perm-children-desc = Mods, resource packs or exploits cannot start other programs. Always follows the profile: it is the main barrier against malware.
perm-allow = Allowed
perm-ask = Ask
perm-deny = Blocked
perm-isolated = Isolated
perm-net-all = Allowed
perm-net-list = Restricted
perm-net-blocked = Blocked
perm-profile-default = Profile { $profile }: { $value }
perm-source-profile = From profile: { $profile }
perm-source-override = Overridden for this instance
perm-source-locked = Locked to the profile, cannot be overridden
perm-reset = Use profile default
perm-reset-all = Reset all
perm-microphone-windows-note = Windows applies its own microphone privacy setting to all desktop apps, so “Blocked” cannot stop the game from using the microphone yet.
perm-microphone-strict-note = Strict blocks native libraries that mods extract. If voice chat does not start, use Balanced.
perm-network-list-windows-note = “Restricted” needs the helper service, which is not available yet: on Windows the game runs with the network blocked.
perm-loopback-network-note = Only applies while the network is “Allowed”.
perm-off-note = The sandbox is off: overrides are kept, but only enforced when the instance runs isolated.
mounts-title = Extra folders
mounts-desc = Mapped into the instance. Useful to share screenshots or schematics.
mounts-add = Add folder
mount-read-only = Read-only
mount-write-only = Write-only
mount-read-write = Read and write
scanner-title = Check before playing
scanner-desc = Scans new or changed jars and resource packs: platform hashes, known signatures and suspicious content.
scanner-block = Block launch on a critical finding
scanner-quarantine = Move suspicious files to quarantine
java-install-desc = Minecraft { $version } needs Java { $major }. { $count ->
    [0] No installation detected.
    [one] { $count } installation detected.
   *[other] { $count } installations detected.
}
memory-desc = JVM heap (-Xms / -Xmx). System memory: { $ram }.
memory-recommendation = Recommended for { $mods } mods: { $min }–{ $max } GB. Values above 12 GB tend to increase GC pauses.

## Launch
launch-no-account = Add an account (Accounts and skins) before playing, or use “Play offline”.
launch-loopback-failed = Windows did not let Hermes allow this instance to reach servers on this PC (error { $code }), so localhost and this PC's address will not connect. An administrator can allow it with: CheckNetIsolation LoopbackExempt -a -n={ $container }
game-link-title = Open a link from the game?
game-link-prompt = { $instance } wants to open this website in your browser:
game-link-warning = Only open it if you trust this site. Hermes does not check what the page contains.
game-link-opened = Opened { $url } in your browser.
game-link-declined = Did not open { $url } (declined).
game-link-ignored = Ignored a request from the game to open { $target }: answer the open question first, or wait a minute (at most 3 requests per minute).
game-link-folder-opened = Opened { $path } in the file explorer.

## Logs console: selection and copy
logs-copied = Copied
logs-jump-latest = Jump to latest
logs-menu-copy = Copy
logs-menu-copy-all = Copy all
logs-menu-select-all = Select all
logs-selected-count = { $count } lines selected

## Account switcher (rail avatar) and command palette
switcher-title = Accounts
switcher-empty = No accounts yet
switcher-microsoft = Microsoft account
switcher-offline = Offline profile
switcher-add-microsoft = Add Microsoft account
switcher-create-offline = Create offline profile
switcher-manage = Manage accounts…
switcher-switched = Now playing as { $name }
palette-switch-account = Switch account: { $name }
palette-kind-account = Account
palette-kind-active = Active
palette-manage-accounts = Manage accounts

## Play offline / create offline profile dialog
offline-play-title = Play offline
offline-play-desc = Choose the player name for this offline session of { $instance }. Offline sessions cannot join online-mode servers.
offline-create-title = Create offline profile
offline-create-desc = Offline profiles play without signing in. They are saved with your accounts and can be switched from the account menu.
offline-name-label = Player name
offline-name-placeholder = e.g. Steve
offline-name-rule = 3 to 16 characters: letters, numbers and _
offline-name-length = Use 3 to 16 characters.
offline-name-characters = Only letters (A–Z), numbers and _ are allowed.
offline-name-ok = Valid name
offline-uuid = Offline UUID
offline-profiles = Offline profiles
offline-profile-active = Active
offline-save-profile = Save as an offline profile
offline-create-action = Create profile

# Library groups (header menu, inline rename, delete)
library-new-group = New group
library-group-rename = Rename group
library-group-delete = Delete group…
library-collapse-all = Collapse all
library-expand-all = Expand all
library-group-name-placeholder = Group name
library-group-edit-hint = Enter to save · Esc to cancel
library-group-name-empty = Type a name.
library-group-name-too-long = The name can have at most { $max } characters.
library-group-name-invalid = The name cannot contain tabs or line breaks.
library-group-name-duplicate = A group with this name already exists.
library-group-delete-title = Delete “{ $name }”?
library-group-delete-body = { $count ->
    [0] The group is empty. No instance is affected.
    [one] Its instance is not deleted: it moves to “Ungrouped”.
   *[other] Its { $count } instances are not deleted: they move to “Ungrouped”.
}
library-group-delete-action = Delete group
toast-group-deleted = { $count ->
    [0] Group “{ $name }” deleted.
    [one] Group “{ $name }” deleted. 1 instance moved to “Ungrouped”.
   *[other] Group “{ $name }” deleted. { $count } instances moved to “Ungrouped”.
}
toast-group-busy = “{ $name }” cannot be deleted now: “{ $instance }” is being installed or updated. Try again when it finishes.
palette-rename-group = Rename group: { $name }
palette-delete-group = Delete group: { $name }
