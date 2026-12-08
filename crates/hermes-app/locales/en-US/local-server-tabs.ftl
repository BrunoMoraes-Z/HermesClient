# Local server tabs: Properties, MOTD editor, Worlds and data packs, Plugins/Mods, Files.

local-close = Close

## Properties

local-props-search = Search properties
local-props-adv-filter = Filter keys
local-props-new-key = new-key
local-props-new-value = value
local-props-section-general = General
local-props-section-world = World
local-props-section-network = Network
local-props-section-advanced = Advanced
local-props-file-note = Unknown keys (from plugins or newer versions) and comments are kept when saving.
local-props-open-file = Open file
local-props-restart-title = { $count ->
    [one] Restart to apply 1 saved change
   *[other] Restart to apply { $count } saved changes
}
local-props-restart-detail = { $keys } { $count ->
    [one] is only read
   *[other] are only read
} when the server starts. { $players ->
    [0] No players online.
    [one] 1 player online will be disconnected.
   *[other] { $players } players online will be disconnected.
}
local-props-later = Later
local-props-restart-now = Restart now
local-props-count = { $count ->
    [one] 1 property
   *[other] { $count } properties
}
local-props-no-match = Nothing matches the search.
local-props-live = applies live
local-props-offline-title = Anyone can join with any name
local-props-offline-body = Without checking the Microsoft account, someone can join as you (an operator) and skins do not load. Only use it behind a Velocity/BungeeCord proxy or on a trusted local network.
local-props-rcon-title = Use this RCON in the Hub?
local-props-rcon-body = Creates the connection "{ $name } (RCON)" with localhost:{ $port } and the same password, to reach it from another PC or tools.
local-props-rcon-add = Add RCON connection
local-props-off = Off
local-props-unsaved = not saved
local-props-generate = Generate
local-props-unit-blocks = blocks
local-props-server-ip-empty = empty — every interface
local-props-seed-random = Random
local-props-errors = { $count ->
    [one] 1 error in { $section } › { $key }
   *[other] { $count } errors, first in { $section } › { $key }
}
local-props-after-restart = applied after a restart
local-props-unsaved-count = { $count ->
    [one] 1 unsaved change
   *[other] { $count } unsaved changes
}
local-props-save = Save
local-props-discard = Discard
local-props-filter-all = All
local-props-filter-modified = Modified { $count }
local-props-filter-unknown = Unknown { $count }
local-props-add-key = Add key
local-props-add = Add
local-props-col-key = Key
local-props-col-value = Value
local-props-col-default = Default
local-props-adv-desc = Everything in server.properties that is not in the other sections. Raw values, checked by type.
local-props-unknown-kept = unknown · kept
local-props-modified = modified
local-props-revert = Revert

local-props-key-motd = Message of the day (MOTD)
local-props-key-max-players = Max players
local-props-key-gamemode = Default game mode
local-props-key-difficulty = Difficulty
local-props-key-hardcore = Hardcore
local-props-key-pvp = PvP
local-props-key-online-mode = Online mode (verify accounts)
local-props-key-white-list = Whitelist
local-props-key-level-name = Active world
local-props-key-level-seed = Seed
local-props-key-level-type = World type
local-props-key-generate-structures = Generate structures
local-props-key-spawn-protection = Spawn protection
local-props-key-view-distance = View distance
local-props-key-simulation-distance = Simulation distance
local-props-key-server-port = Port
local-props-key-server-ip = Listen address
local-props-key-enable-rcon = RCON
local-props-key-rcon-port = RCON port
local-props-key-rcon-password = RCON password
local-props-key-enable-query = Query (GameSpy4)

local-props-gamemode-survival = Survival
local-props-gamemode-creative = Creative
local-props-gamemode-adventure = Adventure
local-props-gamemode-spectator = Spectator
local-props-difficulty-peaceful = Peaceful
local-props-difficulty-easy = Easy
local-props-difficulty-normal = Normal
local-props-difficulty-hard = Hard
local-props-level-type-minecraft-normal = Normal (minecraft:normal)
local-props-level-type-minecraft-flat = Flat (minecraft:flat)
local-props-level-type-minecraft-large-biomes = Large biomes (minecraft:large_biomes)
local-props-level-type-minecraft-amplified = Amplified (minecraft:amplified)
local-props-level-type-minecraft-single-biome-surface = Single biome (minecraft:single_biome_surface)
local-props-level-type-default = Normal (default)
local-props-level-type-flat = Flat (flat)
local-props-level-type-amplified = Amplified (amplified)

## MOTD editor

local-motd-edit = Edit MOTD…
local-motd-title = Edit MOTD
local-motd-visual = Visual
local-motd-code = § code
local-motd-limit = 2 lines at most · Enter goes to line 2
local-motd-bold = Bold
local-motd-italic = Italic
local-motd-underline = Underline
local-motd-strikethrough = Strikethrough
local-motd-obfuscated = Obfuscated
local-motd-preview = Preview · multiplayer list
local-motd-preview-note = icon, players and ping of the real server
local-motd-raw = § code
local-motd-copy = Copy
local-motd-raw-note = When saving, Hermes writes § as § in server.properties, which works in every version. In § code mode you type the codes directly.
local-motd-selection = Selection: { $styles }
local-motd-default = Restore default
local-motd-apply = Apply
local-motd-color-0 = black
local-motd-color-1 = dark blue
local-motd-color-2 = dark green
local-motd-color-3 = dark aqua
local-motd-color-4 = dark red
local-motd-color-5 = dark purple
local-motd-color-6 = gold
local-motd-color-7 = gray
local-motd-color-8 = dark gray
local-motd-color-9 = blue
local-motd-color-a = green
local-motd-color-b = aqua
local-motd-color-c = red
local-motd-color-d = light purple
local-motd-color-e = yellow
local-motd-color-f = white

## Worlds

local-worlds-count = { $count ->
    [one] 1 world
   *[other] { $count } worlds
}
local-worlds-import = Import…
local-worlds-import-zip = World .zip…
local-worlds-import-folder = World folder…
local-worlds-import-dialog = Import a world
local-worlds-zip-filter = Zip archive
local-worlds-create = Create world
local-worlds-empty = No worlds yet. The server creates one on its first start.
local-worlds-drop = Drop a .zip or a world folder to import it. Hermes checks level.dat first.
local-worlds-select-hint = Select a world to see its data packs and backups. The active list comes from the world's level.dat.
local-worlds-active = Active
local-worlds-active-lower = active
local-worlds-imported-tag = imported
local-worlds-pending-tag = not generated yet
local-worlds-pending-detail = Generated by the server when it starts with this world active
local-worlds-pending-seed = Seed { $seed } · generated when activated
local-worlds-no-packs = no data packs
local-worlds-packs = { $count ->
    [one] 1 data pack
   *[other] { $count } data packs
}
local-worlds-overworld = Overworld
local-worlds-all-dims = Overworld, Nether and End
local-worlds-no-backup = no backup
local-worlds-backups = { $count ->
    [one] 1 backup
   *[other] { $count } backups
}
local-worlds-never-played = Never started here
local-worlds-played-now = Played now
local-worlds-played-ago = Last played { $when }
local-worlds-make-active = Make active
local-worlds-activated = The active world changed. It loads on the next start.
local-worlds-backup-now = Back up now
local-worlds-restore = Restore backup…
local-worlds-restore-short = Restore
local-worlds-rename = Rename
local-worlds-rename-hint = Folder name: letters, digits, dashes. It becomes level-name when active.
local-worlds-export = Export .zip
local-worlds-export-dialog = Export the world to…
local-worlds-export-done = Exported { $file }
local-worlds-delete = Delete world…
local-worlds-discard = Discard
local-worlds-delete-ok = Delete world
local-worlds-delete-title = Delete "{ $name }"?
local-worlds-delete-body = The folder goes to the trash and can be restored from there.
local-worlds-delete-body-nobackup = The folder goes to the trash and can be restored from there. This world has no backup.
local-worlds-discard-body = This world was never generated: only its settings are forgotten.
local-worlds-delete-backup = Back up before deleting ({ $size })
local-worlds-deleted = World moved to the trash
local-worlds-job-backup = Backing up { $name }
local-worlds-backup-done = Backup created
local-worlds-job-export = Exporting { $name }
local-worlds-imported = Imported { $name }
local-worlds-restored = Backup restored as { $name }
local-worlds-created = World { $name } created
local-worlds-backups-title = Backups
local-worlds-backups-of = Backups of "{ $name }"
local-worlds-folder-link = Folder
local-worlds-no-backups = No backups yet.
local-worlds-last-backup = last { $when }
local-worlds-view = View
local-worlds-restore-note = A backup is restored as a new world (nothing is overwritten); restoring needs a stopped server. Make it active to play it.
local-worlds-switch-title = Switch the active world?
local-worlds-switch-body = The server stops (players are warned), "{ $name }" becomes the active world and the server starts again. { $players ->
    [0] Nobody is online.
    [one] 1 player is online.
   *[other] { $players } players are online.
}
local-worlds-switch-ok = Stop, switch and start
local-worlds-new-name = New world
local-worlds-name = Name
local-worlds-folder = Folder
local-worlds-folder-hint = Becomes level-name when activated.
local-worlds-folder-invalid = Use another folder name (already used or not allowed).
local-worlds-seed = Seed
local-worlds-seed-random = Random
local-worlds-seed-roll = Roll
local-worlds-seed-hint = Text or number. Empty = random.
local-worlds-type = World type
local-worlds-type-normal = Normal
local-worlds-type-normal-desc = The game's default
local-worlds-type-flat = Flat
local-worlds-type-flat-desc = Flat ground, good for creative
local-worlds-type-amplified = Amplified
local-worlds-type-amplified-desc = Extreme mountains; heavy
local-worlds-type-large-biomes = Large biomes
local-worlds-type-large-biomes-desc = Biomes 4× larger
local-worlds-structures = Generate structures
local-worlds-structures-desc = Villages, temples, strongholds
local-worlds-activate-now = Make active now
local-worlds-activate-running = Restarts the server ({ $players ->
    [one] 1 player online
   *[other] { $players } players online
}) and generates the world on start
local-worlds-activate-stopped = Generated on the next start. Off: kept for later.
local-worlds-features = Experimental features
local-worlds-features-hint = Chosen once, when the world is generated. Only the features this version has are applied.
local-worlds-gen-time = Generating takes about 30 s to 2 min
local-worlds-create-ok = Create
local-worlds-create-restart = Create and restart

## Data packs

local-dp-title = Data packs
local-dp-active-count = { $on } of { $count } active
local-dp-add = Add
local-dp-from-disk = From disk…
local-dp-from-library = From the server library ({ $count })
local-dp-from-library-plain = From the server library
local-dp-search = Search data packs (MC { $version })
local-dp-disk-dialog = Add data packs
local-dp-pending-running = { $count ->
    [one] 1 pending change · server running
   *[other] { $count } pending changes · server running
}
local-dp-pending-stopped = { $count ->
    [one] 1 pending change
   *[other] { $count } pending changes
}
local-dp-pending-body = Data packs only change on restart or by command. "Apply now" sends /datapack enable or disable for { $count ->
    [one] the pack
   *[other] the { $count } packs
} (after /reload for new packs).
local-dp-apply-now = Apply now
local-dp-restart = Restart
local-dp-undo = Undo
local-dp-applied = Data pack changes sent to the server
local-dp-builtin = built in
local-dp-vanilla-desc = Default Minecraft content
local-dp-active = active
local-dp-will-enable = enables on apply
local-dp-will-disable = disables on apply
local-dp-remove = Remove
local-dp-note = World-generation packs (e.g. Terralith) only change chunks that were not generated yet. Removing a pack in use can delete its items or blocks; back up first.
local-dp-pending-world = This world is generated on activation; add data packs after its first start.
local-dp-unsupported-title = Unavailable in Minecraft { $version }
local-dp-unsupported-body = Data packs exist from 1.13. To use them, change the server version in Settings (the world is converted; back it up first).
local-dp-library-title = From the server library
local-worlds-library-filter = Filter
local-dp-library-empty = No data packs downloaded on this PC yet.
local-dp-in-world = already in the world
local-dp-in-world-off = already in the world · disabled
local-dp-add-to-worlds = Add to worlds
local-dp-running-note = With the server running they arrive disabled; enable them and use "Apply now".
local-dp-search-more = Search more…
local-dp-add-n = Add { $packs } to { $worlds ->
    [one] 1 world
   *[other] { $worlds } worlds
}
local-dp-added = { $count ->
    [one] 1 data pack added
   *[other] { $count } data packs added
}
local-dp-job-install = { $count ->
    [one] Installing a data pack
   *[other] Installing { $count } data packs
}
local-dp-search-title = Search data packs

## Plugins / Mods

local-content-filter-plugins = Filter plugins
local-content-filter-mods = Filter mods
local-content-installed = Installed { $count }
local-content-search-plugins = Search plugins
local-content-search-mods = Search mods
local-content-add-jar = Add .jar…
local-content-add-dialog = Add jars
local-content-check = Check updates
local-content-checking = Checking…
local-content-update-n = Update { $count }
local-content-update-to = Update · { $version }
local-content-restart-title = { $count ->
    [one] 1 change takes effect after a restart
   *[other] { $count } changes take effect after a restart
}
local-content-restart-body = { $names }. { $kind } does not reload jars while it runs.
local-content-col-plugin = Plugin
local-content-col-mod = Mod
local-content-col-source = Source
local-content-col-side = Side
local-content-col-compat = Compatibility
local-content-col-enabled = Enabled
local-content-empty = Nothing installed yet.
local-content-footer = Disabling renames to .jar.disabled · Removing moves to the launcher trash
local-content-disabled = disabled
local-content-removing = removed on restart
local-content-failed = failed to load
local-content-remove = Remove
local-content-manual-source = Manual
local-content-made-for = Made for { $version }
local-content-needs = Needs { $version }+
local-content-not-folia = Not Folia-ready
local-content-client-only = Client-only mod
local-content-no-info = No information
local-content-damaged = Unreadable jar
local-content-side-all = All sides
local-content-side-both = Server + players
local-content-side-server = Server only
local-content-side-client = Players only
local-content-client-title = { $count ->
    [one] { $names } is client-only and was disabled
   *[other] { $names } are client-only and were disabled
}
local-content-client-body = Client mods crash or are ignored on the server. Hermes detected it from the metadata and turned it off.
local-content-job-install = Installing { $name }
local-content-job-update = Updating { $name }
local-content-manual = { $name } can only be downloaded on its page: it opened in the browser.

local-search-plugins = Search plugins
local-search-mods = Search mods
local-search-datapacks = Search data packs
local-search-sources = Sources
local-search-configure = needs a key
local-search-compat = Compatibility
local-search-only = Only { $target }
local-search-compat-hint = Off: shows results made for other versions too.
local-search-empty = No results.
local-search-count = { $count ->
    [one] 1 result
   *[other] { $count } results
}
local-search-for = for "{ $query }" on { $sources }
local-search-dest = Installing downloads to { $dest } and checks the hash
local-search-by = by { $author }
local-search-install = Install
local-search-install-anyway = Install anyway
local-search-installing = Installing…
local-search-installed = Installed

## Files

local-files-filter = Filter this folder
local-files-copy-path = Copy path
local-files-summary = { $count ->
    [one] 1 item
   *[other] { $count } items
} · { $size }
local-files-refresh = Refresh
local-files-new-file = New file
local-files-new-folder = New folder
local-files-explorer = Open in Explorer
local-files-col-name = Name
local-files-col-size = Size
local-files-col-modified = Modified
local-files-empty = This folder is empty.
local-files-selected = { $count } selected
local-files-clear = Clear
local-files-delete = Delete
local-files-delete-title = { $count ->
    [one] Delete 1 item?
   *[other] Delete { $count } items?
}
local-files-delete-note = They go to the launcher trash.
local-files-rename = Rename
local-files-create = Create
local-files-invalid-name = Use a name without / \ : * ? " < > |.
local-files-open = Open
local-files-reveal = Show in Explorer
local-files-open-props = Open in Properties
local-files-tag-world = active world
local-files-tag-jar = server jar
local-files-running-note = While the server runs, its jars and active world cannot be renamed or deleted.
local-files-days-ago = { $count ->
    [one] 1 day ago
   *[other] { $count } days ago
}
local-files-error = The file operation failed: { $error }

## Plugin/mod dependencies (confirmation before installing, missing dependencies)
local-deps-title = Install { $name }
local-deps-title-missing = Install missing dependencies
local-deps-summary = { $count ->
    [0] { $name }
    [one] { $name } + 1 dependency: { $list }
   *[other] { $name } + { $count } dependencies: { $list }
}
local-deps-summary-missing = { $count ->
    [0] Nothing can be installed automatically
    [one] 1 dependency: { $list }
   *[other] { $count } dependencies: { $list }
}
local-deps-section-install = Will be installed
local-deps-section-optional = Optional dependencies
local-deps-section-warnings = Needs your attention
local-deps-role-target = Selected
local-deps-role-dependency = Dependency
local-deps-role-optional = Optional
local-deps-optional-hint = Off by default. Ticked ones are installed with their own dependencies.
local-deps-warn-unavailable = { $name } is required, but has no version for { $target }.
local-deps-warn-incompatible = { $name } is installed and declared incompatible.
local-deps-warn-external = { $name } is required and hosted on an external site: download it from its page.
local-deps-warn-external-optional = { $name } (optional) is hosted on an external site.
local-deps-warn-not-found = { $name } was not found on Modrinth, Hangar or CurseForge.
local-deps-warn-manual = { $name } can only be downloaded from its page (the author disabled third-party downloads).
local-deps-warn-truncated = Too many dependencies: the list stopped at { $count } files.
local-deps-open-page = Open page
local-deps-install = { $count ->
    [one] Install 1 file
   *[other] Install { $count } files
}
local-deps-hint = Hash-verified downloads into { $dest }. While the server runs they are applied on the next restart.
local-deps-toast-installed = { $count ->
    [0] Installed { $name }.
    [one] Installed { $name } + 1 dependency: { $list }.
   *[other] Installed { $name } + { $count } dependencies: { $list }.
}
local-deps-toast-missing = { $count ->
    [one] Installed 1 missing dependency: { $list }.
   *[other] Installed { $count } missing dependencies: { $list }.
}
local-deps-toast-manual = Download by hand: { $list }. The pages opened in the browser.
local-deps-missing-title = { $count ->
    [one] 1 required dependency is missing
   *[other] { $count } required dependencies are missing
}
local-deps-missing-needed = { $name } (needed by { $by })
local-deps-missing-install = Install missing dependencies
local-deps-job-resolve = Checking the dependencies of { $name }
local-deps-job-missing = Looking for missing dependencies
local-deps-checking = Checking…
