# Server Hub: local servers (home section, wizard, server page, console, settings, states).

stage-server-download = Downloading the server
stage-server-extract = Extracting the server files

tray-stop-server = Stop server { $name }
tray-tooltip-server = Server running: { $name }

# Tabs
local-tab-properties = Properties
local-tab-worlds = Worlds
local-tab-plugins = Plugins
local-tab-mods = Mods
local-tab-plugins-mods = Plugins & mods

# States and chips
local-state-online-for = Online · for { $time }
local-state-starting-pct = Starting · { $percent }%
local-state-crashed = Crashed · code { $code }
local-state-port-in-use = Did not start · port in use
local-state-eula = Waiting for the EULA
local-state-stopped = Stopped
local-state-installing = Installing
local-chip-local = Local server
local-chip-imported = Local server · imported
local-chip-build = { $kind } { $game } · build { $build }
local-chip-snapshot = { $kind } { $game } (snapshot)
local-chip-java = Java { $major } ({ $mode })
local-java-auto = auto
local-java-managed = Hermes
local-java-custom = custom
local-badge-experimental = Experimental
local-not-found = This server no longer exists.

# Header and menus
local-power-kill = Force
local-open-folder = Open folder
local-change-icon = Change icon…
local-change-icon-tip = Change icon · server-icon.png
local-menu-create-instance = Create an instance to play
local-menu-export-mrpack = Export .mrpack
local-menu-export-zip = Export .zip
local-delete = Delete server…
local-kill-text = The Java process is ended right away: the worlds are not saved and players are disconnected.
local-restart-text = The server saves the worlds, stops and starts again. Players are disconnected.
local-stop-text = The server saves the worlds and stops. Players are disconnected.
local-kill-tip = Prefer Stop: it saves the worlds first.
local-instance-created = Creating an instance with the same version and loader…

# Console
local-command-placeholder = Type a command without the slash…
local-console-start-first = Start the server to send commands
local-console-not-running = The server is not running: the command was not sent.
local-live = Live
local-live-pid = Live · local process (PID { $pid })
local-live-stopped = Not running
local-open-logs = Open the logs folder
local-stat-cpu = CPU (process)
local-stat-cpu-of = of { $limit } % ({ $threads } threads) · peak { $peak } %
local-stat-mem-of = of { $limit } (-Xmx)
local-stat-tps = TPS
local-stat-tps-desc = 1 min average · target 20
local-stat-tps-wait = Measuring…
local-stat-tps-unsupported = { $kind } does not report TPS
local-stat-players = Players
local-stat-auto-restart = Restart if it crashes: { $state }
local-on = on
local-off = off

# Console messages of Hermes
local-log-starting = Starting: { $command }
local-log-appcontainer = Isolated in an AppContainer: only players on other machines can join.
local-log-port-in-use = Not started: port { $port } is in use
local-log-eula = Stopped: eula.txt says eula=false · nothing was changed
local-log-ready = Ready in { $seconds } s
local-log-exited = Process exited with code { $code } after { $seconds } s
local-log-auto-restart = Restarting automatically (attempt { $attempt })
local-log-auto-restart-paused = Automatic restart paused (3 attempts in 10 min)
local-log-stopping = Stopping (saving the worlds)…
local-log-killed = Process ended by Hermes
local-log-plugin-disabled = Disabled the plugin { $name }

# Crashed (frame 58)
local-crash-title = The server crashed and did not come back
local-crash-text = Exit code { $code }.
local-crash-paused = Exit code { $code }. The automatic restart tried { $attempts } times and was paused so it does not loop.
local-cause-detected = found in the log
local-cause-plugin = Probable cause: plugin { $name }
local-cause-plugin-desc = It failed while loading. Plugins made for other server types often do not work on { $kind }.
local-cause-mods = Probable cause: a mod failed to load
local-cause-mods-desc = A mod is missing a dependency or does not match this { $kind } version. Check the Mods tab.
local-cause-memory = Probable cause: out of memory
local-cause-memory-desc = Java ran out of memory (-Xmx). Give the server more memory in Settings.
local-cause-memory-action = Give it more memory
local-cause-java = Probable cause: Java too old
local-cause-java-desc = The server needs a newer Java. Choose "Automatic" in Settings → Java.
local-cause-port = Probable cause: port in use
local-cause-port-desc = Another program already uses the server port.
local-cause-eula = Probable cause: EULA not accepted
local-cause-eula-desc = eula.txt says eula=false.
local-cause-world = Probable cause: the world is locked or damaged
local-cause-world-desc = Another server may be using the same world, or level.dat is damaged. Restore a backup in Worlds.
local-start-without = Start without { $name }
local-crash-tail = Last lines before it stopped
local-full-log = View full log
local-copy-report = Copy report
local-crash-state = State
local-crash-no-process = No Java process running
local-crash-attempts = Attempts
local-crash-attempts-of = { $count } of { $max }
local-crash-mem = Memory at the end
local-crash-mem-of = of { $limit } · { $note }
local-crash-mem-ok = not out of memory
local-crash-mem-oom = out of memory
local-crash-other = Other ways out
local-crash-open-settings = Open settings
local-crash-open-plugins = Open the plugins folder
local-crash-open-reports = Open crash reports

# Port in use (frame 59)
local-port-title = Port { $port } is already in use
local-port-used-by = Used by { $name } (Hermes local server · PID { $pid })
local-port-used-by-other = Used by another program on this PC
local-port-use = Use port { $port }
local-port-none-free = No free port found
local-port-use-desc = The next free one. Changes server-port; friends join on localhost:{ $port }.
local-port-stop-other = Stop { $name }
local-port-stop-other-unknown = Stop the other server
local-port-stop-other-desc = Disconnects { $count } players and frees { $port }.
local-port-custom = Choose another port
local-port-custom-desc = Type a port between 1024 and 65535.
local-port-placeholder = Port (1024–65535)
local-port-remember = Remember: always pick a free port for this server
local-not-now = Not now
local-port-stop-and-start = Stop the other server
local-port-use-and-start = Use { $port } and start
local-recommended = Recommended

# EULA (frames 42, 60)
local-eula-title = This server has not accepted the EULA yet
local-eula-text = Minecraft refuses to start while eula.txt says eula=false. Hermes never changes it without you.
local-eula-read = Read the Minecraft EULA
local-eula-accept = I have read and accept the Minecraft EULA
local-eula-writes = · Hermes writes eula=true in eula.txt
local-eula-accept-start = Accept and start
local-eula-check-first = Tick the box to continue

# Hub home (frames 36, 57)
local-section = Local servers
local-section-here = · on this PC
local-port-conflicts = { $count ->
    [one] 1 port in conflict
   *[other] { $count } ports in conflict
}
local-col-ram = RAM
local-col-port = Port
local-view-log = View log
local-new = New local server
local-empty-title = Run a server on this PC
local-empty-desc = To play with friends on the same network or to test plugins and mods. Takes about 2 minutes.
local-create = Create local server
local-import-existing = Import existing folder
local-empty-1 = Vanilla, Paper, Fabric, NeoForge and more
local-empty-1-desc = Choose plugins or mods; we explain each type.
local-empty-2 = Java, EULA and updates handled by Hermes
local-empty-2-desc = We download the right Java and only write eula.txt if you accept.
local-empty-3 = Configure without editing files
local-empty-3-desc = server.properties as a form, MOTD with colours, worlds and backups.

# Icon picker (frames 37–38)
local-icon-title = Server icon
local-icon-subtitle = { $name } · local server
local-icon-subtitle-new = New local server
local-icon-tab-default = Default
local-icon-section-default = Hermes defaults
local-icon-default-note = Same style as the instance icons
local-icon-open-folder = Open folder
local-icon-in-list = In the multiplayer list
local-icon-motd-sample = Welcome!
local-icon-formats = PNG or JPG, up to 4 MB. Cropped to a square.
local-icon-write = Also save as server-icon.png
local-icon-write-desc = Local server: saved as 64×64 in the server folder. It is the icon players see in the multiplayer list (after a restart).
local-icon-grass = Grass
local-icon-stone = Stone
local-icon-ore = Ore
local-icon-tnt = TNT
local-icon-gear = Gear
local-icon-swords = Swords
local-icon-castle = Castle
local-icon-forest = Forest
local-icon-nether = Nether
local-icon-end = The End
local-icon-ice = Ice
local-icon-desert = Desert
local-icon-shield = Shield
local-icon-crown = Crown
local-icon-heart = Heart
local-icon-server = Server

# Settings (frame 55)
local-settings-general = General
local-settings-name = Name
local-settings-name-desc = Only in Hermes
local-settings-icon = Icon
local-settings-icon-note = Shown in the Hub and in the multiplayer list
local-settings-folder = Folder
local-settings-version = Version
local-settings-build = build { $build } · installed on { $date }
local-settings-installed = installed on { $date }
local-settings-version-note = New builds of the same Minecraft version are safe. Changing the Minecraft version upgrades the world for good: make a backup first.
local-settings-java = Java and memory
local-settings-java-mode = Java
local-settings-java-mode-desc = Automatic picks the version the server needs
local-java-auto-long = Automatic (detected or downloaded)
local-java-managed-long = Managed by Hermes
local-java-custom-long = Custom path
local-settings-java-path = Java executable
local-settings-memory = Maximum memory
local-settings-memory-desc = -Xmx · your PC has { $total } GB
local-settings-memory-desc-unknown = -Xmx
local-settings-jvm = JVM arguments
local-settings-jvm-desc = Added before -jar
local-jvm-valid = Valid · { $count } arguments
local-jvm-removed = { $count } unsafe arguments will be ignored
local-jvm-aikar = Use the recommended flags (Aikar)
local-settings-behavior = Behaviour
local-settings-auto-restart = Restart if it crashes
local-settings-auto-restart-desc = Up to 3 attempts in 10 min; then it stops and tells you.
local-settings-on-close = When Hermes closes
local-settings-on-close-desc = The server is a child process of Hermes: it keeps running in the background (tray) until you quit Hermes.
local-on-close-keep = Keep running in the background
local-on-close-stop = Stop the server
local-settings-stop-warning = Warn players before stopping
local-settings-stop-warning-desc = Sends /say with a countdown.
local-settings-free-port = Pick a free port automatically
local-settings-free-port-desc = When the port is taken at start, use the next free one.
local-settings-advanced = Advanced
local-settings-isolation = Isolation
local-settings-isolation-desc = Job Object: closes with Hermes and limits memory. AppContainer also keeps the server away from your files.
local-isolation-job = Job Object (recommended)
local-isolation-appcontainer = AppContainer (remote players only)
local-isolation-warning = With AppContainer, Windows blocks connections from this PC: only players on other machines can join, and Java needs a Windows Firewall rule.
local-settings-next-start = Applies on the next start.
local-settings-danger = Danger zone
local-settings-export = Export server
local-settings-export-desc = Creates a .zip with worlds, plugins and settings (no Java).
local-export-zip = Export .zip
local-delete-title-short = Delete server
local-settings-delete-desc = Stops the server and moves the whole folder to the Trash.

# Delete (frame 56)
local-delete-title = Delete “{ $name }”?
local-delete-will-stop = The server will be stopped first.
local-delete-to-trash = The whole folder goes to the Trash: worlds, plugins, settings.
local-delete-backups-kept = You can restore it from the Trash.
local-delete-export-first = Export a .zip before deleting
local-delete-type-name = Type the server name to confirm
local-delete-name-hint = Almost there: type exactly “{ $name }”.
local-delete-name-ok = Name confirmed.
local-delete-confirm = Delete server
local-delete-after-stop = Stopping the server first: delete it again once it has stopped.

# Jobs
local-job-install = Installing server { $name }
local-job-export = Exporting { $name }

# Wizard (frames 39–43)
local-wizard-title = New local server
local-wizard-subtitle = Runs on this PC, started and managed by Hermes
local-wizard-subtitle-kind = { $kind } · runs on this PC, started and managed by Hermes
local-step-type = Type
local-step-version = Version
local-step-basics = Basics
local-step-eula = EULA
local-step-install = Install
local-wizard-which-type = Which type of server?
local-wizard-type-note = Plugins = server-side extensions (players join with normal Minecraft). Mods = players need the same modpack.
local-type-paper-desc = Fast and stable, runs Bukkit/Spigot/Paper plugins. Ideal to play with friends. 1.8 → latest.
local-type-purpur-desc = Based on Paper, with hundreds of extra gameplay options. Same plugins.
local-type-folia-desc = Multithreaded by region, for many players. Most plugins do NOT work.
local-type-vanilla-desc = Mojang's official server, no mods or plugins. Releases and snapshots, 1.5.2 → latest.
local-type-fabric-desc = Light and quick to update. Fabric mods (Modrinth/CurseForge). 1.14 → latest.
local-type-neoforge-desc = Forge's successor for modern versions. NeoForge mods. 1.20.1 → latest.
local-type-forge-desc = The classic loader, with the largest library of older modpacks. 1.5.2 → latest.
local-type-hybrid = Hybrid
local-type-hybrid-desc = Plugins and mods together; less stable.
local-type-import = Import folder
local-type-import-desc = Already have a server? Point to its folder; Hermes detects the type, the version and server.properties.
local-badge-vanilla = No mods/plugins
local-badge-few-plugins = Few plugins
local-badge-any = Any type
local-hybrid-pick = Hybrid server:
local-wizard-type-hint = Not sure? Choose Paper. Arrows ← → ↑ ↓ pick the type.
local-wizard-version-search = Search version (e.g. 1.20)
local-version-show-snapshots = Show snapshots
local-version-snapshots = Snapshots
local-version-older = Older
local-version-newest = Newest
local-version-popular = Popular for modpacks
local-version-snapshot = snapshot
local-version-note = Versions offered for { $kind }. Snapshots only on Vanilla.
local-version-note-vanilla = Vanilla: every release with a server jar, and the snapshots.
local-build-title = { $kind } build
local-build-stable-tab = Stable
local-build-all-tab = All
local-build-recommended = Stable · recommended
local-build-stable = Stable
local-build-experimental = Experimental
local-build-none = This type has a single build per version.
local-java-n = Java { $major }
local-java-auto-desc = Uses one installed on this PC, or Hermes downloads Temurin.
local-plugins-compat = Bukkit, Spigot and Paper plugins made for { $game }.
local-mods-compat = Mods for { $game } (players need the same mods).
local-change-type = Change type
local-wizard-version-hint = The players' version must match the server's ({ $game }).
local-wizard-name-placeholder = My server
local-folder-note = Created now, in Hermes' servers folder.
local-port-taken-note = { $port } is already used by “{ $name }”. Hermes chose { $chosen }, the next free one.
local-memory-note = Recommended for { $kind } with up to { $players } players: { $lo }–{ $hi } GB. Your PC has { $total } GB; leave memory for the game too.
local-memory-note-unknown = Recommended for { $kind } with up to { $players } players: { $lo }–{ $hi } GB.
local-icon-becomes = Becomes server-icon.png (64×64)
local-wizard-max-players = Max players
local-wizard-difficulty = Difficulty
local-difficulty-peaceful = Peaceful
local-difficulty-easy = Easy
local-difficulty-normal = Normal
local-difficulty-hard = Hard
local-wizard-gamemode = Game mode
local-gamemode-survival = Survival
local-gamemode-creative = Creative
local-gamemode-adventure = Adventure
local-wizard-start-after = Start after creating
local-wizard-whitelist = Whitelisted players only
local-wizard-later = All of this can be changed later in Properties.
local-wizard-eula-title = Accept the Minecraft EULA
local-wizard-eula-text = Mojang requires it to run servers 1.7.10 or newer. Hermes never accepts it for you.
local-eula-name = Minecraft End User License Agreement
local-eula-open = Read in the browser
local-eula-required-hint = Required to continue · Space ticks/unticks
local-eula-if-accept = If you accept
local-eula-if-accept-desc = Hermes writes eula=true in the server's eula.txt, with the date you accepted.
local-eula-if-not = If you do not accept
local-eula-if-not-desc = Nothing is written and the server is not created. You can come back to this step later.
local-eula-old-note = Servers 1.5.2 to 1.7.9 do not ask for the EULA; for them this step does not show.
local-eula-to-create = Accept the EULA to create
local-wizard-create = Create server
local-wizard-next = Next
local-wizard-back = Back
local-import-choose = Choose folder…
local-import-title = Choose the server folder
local-install-title = Installing { $name }
local-install-count = { $done } of { $total } done
local-install-download = Download { $kind } { $game } · build { $build }
local-install-download-vanilla = Download { $kind } { $game }
local-install-download-done = Build { $build } · hash verified
local-install-java = Install Java
local-install-java-done = Java { $major } · shared with your instances
local-install-eula = Write eula.txt
local-install-eula-done = eula=true · accepted by you
local-install-eula-skipped = Not needed for this version
local-install-apply = Apply server.properties and server-icon.png
local-install-apply-desc = port { $port } · { $players } players
local-install-first-start = First start: generating the world
local-install-spawn = Starting Java…
local-install-ready = Ready to play
local-install-address = Address: { $address }
local-install-first-start-failed = The first start failed: see the output.
local-install-cancelled = Install cancelled. The folder stays; delete it from the server menu.
local-friends-title = How your friends join
local-friends-this-pc = On this PC
local-friends-lan = Same network (Wi-Fi)
local-friends-internet = Over the internet you need to open the port on the router or use a VPN.
local-friends-sandbox = From Hermes on this PC: instances need the “Servers on this PC” permission (allowed in Balanced, blocked in Strict).
local-install-output = Server output
local-wizard-install-hint = You can close this: the install continues in the tasks panel and the server shows in the Hub.
local-install-cancel = Cancel install
local-install-background = Continue in background
local-install-open = Open console

# Palette
local-palette-new = New local server
local-palette-start = Start server { $name }
local-palette-stop = Stop server { $name }
local-palette-open = Open server { $name }
