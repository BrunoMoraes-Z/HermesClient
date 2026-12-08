# Server Hub (opt-in): home, connection dialog, RCON console, panel server pages.

hub-title = Server Hub
hub-subtitle = Manage your servers through RCON or the Pterodactyl/Pelican panel. Experimental.
hub-filter-placeholder = Filter connections
hub-refresh = Refresh
hub-add-connection = Add connection
hub-section-panels = Panels
hub-section-rcon = RCON
hub-vault-note = RCON passwords and API keys are kept in the operating system's encrypted vault. Nothing is synced.
hub-shortcut-hint = { $keys } opens the Hub
hub-connecting = Connecting…
hub-connected = Connected
hub-connected-ms = Connected · { $ms } ms
hub-server-count = { $count ->
    [one] · { $count } server
   *[other] · { $count } servers
}
hub-update-key = Update key
hub-open-panel = Open the panel
hub-edit-connection = Edit connection
hub-delete-connection = Delete connection
hub-col-server = Server
hub-col-status = Status
hub-col-players = Players
hub-col-cpu = CPU
hub-col-memory = Memory
hub-col-name = Name
hub-col-size = Size
hub-col-modified = Modified
hub-col-created = Created
hub-col-address = Address
hub-col-port = Port
hub-col-notes = Notes
hub-node-detail = Node { $node } · { $address }
hub-console = Console
hub-open-console = Open console
hub-hide-server = Hide from the Hub
hub-state-online = Online
hub-state-starting = Starting
hub-state-stopping = Stopping
hub-state-offline = Offline
hub-state-unknown = Unknown
hub-checking = Checking…
hub-auth-failed = Wrong password
hub-no-response = No response
hub-not-checked = Not checked
hub-scope-loopback = This computer
hub-scope-local = Local network
hub-scope-public = Internet · unencrypted connection
hub-scope-public-short = Internet · unencrypted
hub-last-used = · Last used { $when }
hub-ago-now = just now
hub-ago-minutes = { $count } min ago
hub-ago-hours = { $count } h ago
hub-ago-days = { $count ->
    [one] { $count } day ago
   *[other] { $count } days ago
}
hub-today-at = Today, { $time }
hub-uptime-minutes = { $minutes } min
hub-uptime-hours = { $hours } h { $minutes } min
hub-uptime-days = { $days } d { $hours } h
hub-rail-problems = { $count ->
    [one] { $count } connection with a problem
   *[other] { $count } connections with problems
}
hub-palette-open = Open Server Hub
hub-palette-add = Add server connection
hub-palette-connect = Connect to { $name }
hub-error-missing-secret = The password or API key of this connection is not in the vault. Edit the connection and enter it again.

# Empty state
hub-empty-title = No connections yet
hub-empty-desc = Connect a server you manage. Pick the kind of access your server offers.
hub-empty-rcon-title = Server with RCON
hub-empty-rcon-desc = Sends commands straight to the server. Ideal for your own servers or ones on your local network.
hub-empty-rcon-1 = Console with history and shortcuts
hub-empty-rcon-2 = Player list and quick actions
hub-empty-rcon-3 = Requires enable-rcon in server.properties
hub-empty-panel-title = Pterodactyl or Pelican panel
hub-empty-panel-desc = Uses your host's panel client API: console, files, backups and more.
hub-empty-panel-1 = Start, restart and stop servers
hub-empty-panel-2 = Manage files, backups and databases
hub-empty-panel-3 = Requires a client API key
hub-add-rcon = Add RCON
hub-add-panel = Add panel
hub-help-rcon = How to enable RCON on your server
hub-help-key = Where to create the API key
hub-help-rcon-short = How to enable RCON

# Connection dialog
hub-form-add-title = Add connection
hub-form-edit-title = Edit connection
hub-form-subtitle = Choose how Hermes talks to the server.
hub-form-name = Name
hub-form-name-placeholder = My server
hub-form-host = Host
hub-form-host-hint = Server IP or domain
hub-form-port = Port
hub-form-port-hint = Default { $port }
hub-form-password = RCON password
hub-form-password-hint = Value of rcon.password in server.properties (with enable-rcon=true).
hub-form-secret-unchanged = Unchanged (stored in the vault)
hub-form-vault-password = The password is saved in the system vault, never in configuration files.
hub-form-url = Panel URL
hub-form-url-hint = The address you open in the browser. HTTPS only.
hub-form-flavor = Panel
hub-form-key = Client API key
hub-form-key-hint = In the panel, open Account → API Credentials and create a key. It starts with ptlc_. Application keys (ptla_) are not accepted.
hub-form-key-link = Open API credentials in the panel
hub-form-panel-name = Name (optional)
hub-form-panel-name-placeholder = Panel host name
hub-form-panel-ok = Connected as { $account } · { $count ->
    [one] { $count } server found
   *[other] { $count } servers found
}
hub-form-show-in-hub = Show in the Hub
hub-form-test = Test connection
hub-form-testing = Testing…
hub-form-test-ok = Authenticated · { $ms } ms
hub-rcon-warning-title = RCON is not encrypted
hub-rcon-warning-public = This address is outside your local network. The password and commands travel in clear text and can be intercepted. Prefer a VPN or an SSH tunnel.
hub-rcon-warning-name = Hermes checks where this name points when connecting. If it is on the internet, the password and commands travel in clear text; prefer a VPN or an SSH tunnel.
hub-learn-more = Learn more

# Confirmations
hub-delete-connection-title = Delete “{ $name }”?
hub-delete-connection-text = The connection and its password or API key are removed from Hermes. Nothing changes on the server.
hub-public-rcon-title = Send the RCON password over the internet?
hub-public-rcon-text = { $address } is outside your local network. RCON has no encryption: the password and every command travel in clear text.
hub-public-rcon-1 = Anyone on the path (Wi-Fi, provider) can read them.
hub-public-rcon-2 = Prefer a VPN or an SSH tunnel. Hermes asks only once for this address.
hub-public-rcon-accept = Connect anyway
hub-public-rcon-continue = Review and connect
hub-awaiting-confirmation = Waiting for confirmation
hub-stop-rcon-title = Stop the server?
hub-stop-rcon-text = Sends “stop”: the server saves the world and shuts down. Players are disconnected; with RCON only, Hermes cannot start it again.
hub-stop-server = Stop server
hub-stop-title = Stop { $name }?
hub-stop-text = The server saves the world and shuts down. Players are disconnected.
hub-restart-title = Restart { $name }?
hub-restart-text = The server saves the world, shuts down and starts again. Players are disconnected for a moment.
hub-kill-title = Force stop { $name }?
hub-kill-text = The process ends immediately, without saving the world. Players are disconnected and everything since the last save may be lost.
hub-kill-players = { $count ->
    [one] { $count } player online
   *[other] { $count } players online
}
hub-kill-tip = Prefer Stop: it saves the world before shutting down.
hub-stop-normally = Stop normally
hub-kill-confirm = Force stop
hub-delete-files-title = { $count ->
    [one] Delete { $count } item?
   *[other] Delete { $count } items?
}
hub-delete-files-text = Files deleted on the panel do not go to a trash and cannot be recovered.
hub-delete-files-confirm = { $count ->
    [one] Delete { $count } item
   *[other] Delete { $count } items
}
hub-delete-backup-first = Create a backup before deleting
hub-restore-title = Restore “{ $name }”?
hub-restore-text = Restoring replaces the current files and stops the server during the operation. Make a fresh backup first if in doubt.
hub-restore-truncate = Delete every current file before restoring
hub-delete-backup-title = Delete the backup “{ $name }”?
hub-delete-backup-text = The backup is deleted from the node and cannot be recovered.
hub-unsaved-title = Discard unsaved changes?
hub-unsaved-text = The file has changes that were not saved to the server.
hub-unsaved-discard = Discard changes
hub-remove-credentials-title = Remove every saved credential?
hub-remove-credentials-text = RCON passwords and API keys are deleted from the vault. The connections stay and ask for them again.
hub-remove-credentials-confirm = Remove credentials
hub-prompt-rename = Rename or move
hub-prompt-rename-label = New name (or a path such as plugins/old/file.yml)
hub-prompt-move = Move
hub-prompt-move-label = Destination folder
hub-prompt-name = Name
hub-prompt-backup-name = Backup name
hub-prompt-ok = Confirm

# RCON console
hub-disconnect = Disconnect
hub-connect = Connect
hub-disconnected = Disconnected
hub-connection-failed = Connection failed
hub-session = Session { $time }
hub-back-to-hub = Back to the Hub
hub-quick-players = Players
hub-quick-say = Say…
hub-quick-whitelist = Whitelist
hub-quick-weather = Weather
hub-quick-time = Time
hub-quick-save = Save world
hub-hint-complete = complete
hub-hint-send = send
hub-hint-history = history ({ $count })
hub-hint-history-short = history
hub-hint-search = search history
hub-hint-clear = clear
hub-hint-colors = § colours rendered
hub-completions-title = Tab to complete · ↑↓ to choose
hub-rcon-no-output = (no output)
hub-players = Players
hub-players-recent = Recently seen
hub-offline = offline
hub-player-offline = Offline · { $when }
hub-player-message = Message
hub-player-kick = Kick
hub-player-ban = Ban
hub-players-auto = Updated automatically
hub-players-note = Refreshed with the list command every 30 s. Actions fill in commands, visible in the console.
hub-fail-timeout-title = The server did not answer
hub-fail-refused-title = The server refused the connection
hub-fail-auth-title = Wrong RCON password
hub-fail-secret-title = The password is missing
hub-fail-other-title = Could not connect
hub-what-to-check = What to check
hub-check-running = Is the server running?
hub-check-running-desc = Open your host's panel or the VPS terminal and check that the process is running.
hub-check-rcon = RCON enabled
hub-check-rcon-desc = In server.properties: enable-rcon=true, rcon.port={ $port } and an rcon.password. Restart after changing it.
hub-check-firewall = The firewall allows port { $port }/TCP
hub-check-firewall-desc = On the VPS (ufw, iptables) and at the provider. Allow only your IP if possible.
hub-check-port = Port { $port } is the RCON port
hub-check-port-desc = rcon.port in server.properties, not the game port (25565).
hub-check-password = Check the password
hub-check-password-desc = Edit the connection and paste rcon.password from server.properties.
hub-technical-details = Technical details
hub-copy = Copy
hub-retry = Try again
hub-auto-retry = Automatic retry in { $seconds } s
hub-disable = Disable

# Panel server page
hub-tab-console = Console
hub-tab-files = Files
hub-tab-backups = Backups
hub-tab-databases = Databases
hub-tab-schedules = Schedules
hub-tab-network = Network
hub-tab-startup = Startup
hub-tab-settings = Settings
hub-power-start = Start
hub-power-restart = Restart
hub-power-stop = Stop
hub-power-kill = Kill
hub-power-sent = Power action sent: { $signal }
hub-since = · for { $time }
hub-open-in-flavor = Open in { $panel }
hub-log-filter = Filter log
hub-command-placeholder = Type a command without the slash…
hub-waiting-console = Waiting for the console
hub-live-websocket = Live · WebSocket
hub-reconnecting = Reconnecting (attempt { $attempt })…
hub-console-closed = Console closed
hub-console-not-live = The live console is not connected.
hub-console-after-connect = The console is available after connecting
hub-pause = Pause
hub-resume = Resume
hub-copy-log = Copy log
hub-save-log = Save log
hub-clear-log = Clear
hub-chip-node = Node: { $node }
hub-chip-address = Server address: { $address }
hub-connecting-to = Connecting to { $name }
hub-connecting-desc = This usually takes a few seconds.
hub-step-panel = Panel found
hub-step-key = API key accepted
hub-step-console = Opening the live console
hub-step-resources = Loading resources
hub-step-resources-desc = CPU, memory, disk and network
hub-stat-cpu = CPU
hub-stat-memory = Memory
hub-stat-network = Network
hub-stat-disk = Disk
hub-stat-uptime = Uptime
hub-stat-cpu-of = of { $limit } % ({ $cores } vCPU) · peak { $peak } %
hub-stat-cpu-peak = peak { $peak } %
hub-stat-of = of { $limit } · { $percent } %
hub-stat-disk-of = of { $limit } · { $percent } % used
hub-stat-unlimited = no limit
hub-stat-net = ↓ { $rx } in · ↑ { $tx } out
hub-stat-players = { $players } players
hub-fail-key-title = The panel rejected the API key
hub-fail-panel-title = Could not open this server
hub-backup-restored = Backup restored.

# Files
hub-files-filter = Filter this folder
hub-files-summary = { $count ->
    [one] { $count } item
   *[other] { $count } items
} · { $size }
hub-new-file = New file
hub-new-folder = New folder
hub-upload = Upload
hub-files-up = Back to { $path }
hub-files-empty = This folder is empty.
hub-files-drop-hint = Drop files here to upload · up to { $limit } per file
hub-selected = { $count } selected
hub-move = Move…
hub-compress = Compress
hub-decompress = Extract here
hub-download = Download
hub-rename = Rename
hub-open = Open
hub-edit = Edit
hub-clear-selection = Clear selection
hub-file-too-large = This file is too large to edit here (limit { $limit }). Download it instead.
hub-file-binary = This file is not text and cannot be edited here.
hub-file-saved = { $name } saved.
hub-download-files-only = Folders cannot be downloaded directly: compress them first.
hub-upload-folders-skipped = { $count ->
    [one] { $count } folder was skipped: upload its files or a zip.
   *[other] { $count } folders were skipped: upload their files or a zip.
}
hub-job-upload = Uploading { $name }
hub-job-download = Downloading { $name }
hub-job-backup-download = Downloading backup { $name }
hub-job-backup-delete = Backup, then delete { $count } items
hub-editor-close = Back to the files
hub-unsaved-count = { $count ->
    [one] { $count } unsaved change
   *[other] { $count } unsaved changes
}
hub-discard = Discard
hub-save-restart = Save and restart
hub-editor-position = Ln { $line }, Col { $col }

# Backups
hub-backups-desc = { $used } of { $limit } slots used · { $running } in progress · files listed in .pteroignore are not backed up.
hub-backup-create = Create backup
hub-backup-running-note = Do not worry about closing Hermes: the backup continues on the server
hub-backup-locked-note = Locked · cannot be deleted · sha1 { $hash }
hub-backup-creating = Creating
hub-backup-done = Completed
hub-backup-failed = Failed
hub-backup-restore = Restore
hub-backup-lock = Lock
hub-backup-unlock = Unlock
hub-backups-empty = No backups yet.
hub-backups-restore-note = Restoring replaces the current files and stops the server during the operation. Make a fresh backup first if in doubt.
hub-backup-restore-started = Restore started on the server.

# Databases
hub-databases-desc = { $used } of { $limit } used · MySQL/MariaDB hosted by the panel. Use it for LuckPerms, CoreProtect and the like.
hub-databases-empty = This server has no databases.
hub-db-from-any = connections from any address (%)
hub-db-from = connections from { $from }
hub-db-manage = Manage in the panel
hub-db-address = Address
hub-db-user = User
hub-db-password = Password
hub-db-password-panel = See or rotate it in the panel
hub-db-password-note = Hermes never requests or stores database passwords.

# Schedules
hub-schedules-desc = Run by the panel even with Hermes closed. Times follow the node's time zone.
hub-manage-in-panel = Manage in the panel
hub-schedules-empty = No schedules.
hub-schedule-paused = Paused
hub-schedule-next = Next: { $when }
hub-schedule-last = Last run: { $when }
hub-schedule-never = Never run
hub-schedule-only-online = Only run when the server is online
hub-schedule-tasks = Tasks · { $count }
hub-cron-daily = Every day at { $time }
hub-cron-minutes = Every { $count } minutes
hub-cron-hourly = Every hour
hub-cron-minute = Minute
hub-cron-hour = Hour
hub-cron-day = Day
hub-cron-month = Month
hub-cron-weekday = Day of week
hub-task-command = Send command
hub-task-power = Power action
hub-task-backup = Create backup
hub-task-immediately = Immediately
hub-task-after = After { $seconds } s

# Network
hub-network-title = Ports
hub-network-desc = { $used } of { $limit } allocations used. The main port is the one players use to join.
hub-alloc-no-alias = no alias
hub-alloc-primary = Main
hub-alloc-rcon-warning = RCON — do not expose without a firewall
hub-srv-note = To use a domain without a port ({ $domain }), create an SRV record _minecraft._tcp pointing to port { $port }.
hub-copy-srv = Copy SRV record

# Startup
hub-startup-command = Startup command
hub-startup-command-desc = Built by the panel from the egg and the variables below.
hub-startup-image = Docker image
hub-startup-image-desc = The container's Java environment.
hub-startup-variables = Variables
hub-startup-variables-desc = Saved automatically when you leave the field. Changes apply on the next start.
hub-var-readonly = Read only
hub-var-readonly-desc = Read only — { $desc }
hub-var-saved = Saved
hub-restart-to-apply = Restart to apply
hub-restart-to-apply-desc = You changed { $vars }. The server applies it on the next start; make a backup first.
hub-restart-now = Restart now

# Settings tab
hub-settings-local = In this Hub
hub-settings-local-desc = Local preferences, not sent to the panel.
hub-settings-alias = Local name
hub-settings-alias-desc = Only Hermes shows this name; the panel keeps its own.
hub-settings-hide = Hide from the Hub
hub-settings-hide-desc = The server stays on the panel.
hub-sftp = SFTP access
hub-sftp-desc = Use your panel account password.
hub-sftp-open = Open in the SFTP client
hub-info = Information
hub-info-desc = For your host's support.
hub-info-node = Node
hub-info-id = Server ID
hub-info-identifier = Short ID

# Settings → Experimental features
settings-experimental = Experimental features
settings-experimental-subtitle = Optional features, off by default. They may change between versions.
settings-experimental-note = Experimental features may be removed. Send feedback from the About page.
settings-shortcut-server-hub = Server Hub
hub-experimental = Experimental
hub-feature-desc = Manage Minecraft servers through RCON and the Pterodactyl or Pelican panel: console, players, files, backups and power. An icon appears in the sidebar, between Library and Discover.
hub-enabled = On
hub-disabled = Off
hub-pref-confirm = Warn before destructive commands
hub-pref-confirm-desc = Confirms stop, deleting files and restoring backups. Force stop always asks.
hub-pref-background = Refresh status in the background
hub-pref-background-desc = Checks the panels every 60 s while the Hub is open. Never while a game is running.
hub-pref-vault = Credentials in the system vault
hub-pref-vault-desc = RCON passwords and API keys are stored encrypted by the operating system, never in configuration files or logs. Turning the feature off does not delete them.
hub-pref-vault-windows = Credential Manager (DPAPI)
hub-pref-remove-credentials = Remove credentials ({ $count })
hub-key-rejected = API key rejected (401)
hub-form-vault-key = Key saved in the system vault
hub-alloc-connect-rcon = Connect via RCON
hub-fail-timeout-desc = We tried { $address } and got no answer. This is usually a firewall or RCON being off — the password was not even tested.
hub-latest-backup = Most recent backup: { $when }
