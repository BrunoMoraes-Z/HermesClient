# hermes-app screens — en-US
# New instance, Discover, Icon picker, Accounts & skins and the global settings pages.

## New instance
newinst-title = New instance
newinst-sources = Source
newinst-source-custom = Custom
newinst-source-import = Import file
newinst-source-launcher = MultiMC / Prism
newinst-launcher-title = Instances of MultiMC / Prism Launcher
newinst-launcher-hint = Pick the launcher's folder (with prismlauncher.cfg or multimc.cfg), its instances folder or one instance.
newinst-launcher-choose = Choose folder
newinst-launcher-dialog-title = Choose the MultiMC / Prism Launcher folder
newinst-launcher-reading = Reading instances…
newinst-launcher-none-found = Prism Launcher was not found in its usual place. Choose the folder of your MultiMC or Prism installation.
newinst-launcher-unknown-version = Unknown version
newinst-launcher-count = { $picked } of { $count } selected
newinst-launcher-all = Select all
newinst-launcher-none = Select none
newinst-launcher-import = { $count ->
    [one] Import 1 instance
   *[other] Import { $count } instances
}
newinst-footer-launcher = Each instance is copied (game folder, mods, worlds, jar mods); the original launcher's files are not changed.
newinst-source-modrinth = Modrinth
newinst-source-curseforge = CurseForge
newinst-source-technic = Technic
newinst-source-ftb = FTB
newinst-name = Name
newinst-name-placeholder = Leave empty to use the version name
newinst-icon-change = Change
newinst-group = Group
newinst-group-none = No group
newinst-group-create = + New group…
newinst-group-new-placeholder = Group name (Enter creates, Esc cancels)
newinst-sandbox = Sandbox profile
newinst-sandbox-strict = Strict
newinst-sandbox-balanced = Balanced (recommended)
newinst-sandbox-off = Off (not recommended)
newinst-game-version = Game version
newinst-filter-release = Releases
newinst-filter-snapshot = Snapshots
newinst-filter-beta = Beta
newinst-filter-alpha = Alpha
newinst-version-search = Search version…
newinst-version-loading = Loading versions…
newinst-version-empty = No version matches these filters.
newinst-mod-loader = Mod loader
newinst-loader-none = None
newinst-loader-version = Loader version
newinst-loader-version-of = { $loader } version
newinst-loader-vanilla-note = Vanilla game, no loader
newinst-loader-loading = Loading versions…
newinst-loader-version-none = No version available
newinst-loader-recommended = recommended
newinst-loader-latest = latest
newinst-loader-unstable = unstable
newinst-java = Java
newinst-java-auto = Java { $major } · automatic
newinst-java-detecting = Detecting…
newinst-footer-shared = Game files are downloaded on first launch. Libraries and assets are shared between instances.
newinst-footer-import = Files are downloaded with hash verification; blocked mods are listed for manual download.
newinst-create = Create instance
newinst-job-create = Create { $name }
newinst-import-drop = Drop a modpack here
newinst-import-formats = .mrpack (Modrinth), CurseForge .zip or Prism/MultiMC instance export
newinst-import-choose = Choose file…
newinst-import-dialog-title = Import modpack
newinst-import-filter = Modpacks
newinst-import-reading = Reading the modpack…
newinst-import-unsupported = This Prism/MultiMC export could not be read (no Minecraft version found). Export the instance again, or as .mrpack.
newinst-import-failed = Import failed
newinst-import-io = The file could not be read.
newinst-import-internal = Internal error while importing. Try again.
newinst-format-mrpack = Modrinth modpack
newinst-format-curseforge = CurseForge modpack
newinst-format-ftb = FTB modpack
newinst-format-prism = Prism/MultiMC export
newinst-plan-downloads = Files to download
newinst-plan-overrides = Bundled files
newinst-plan-manual = Manual downloads
newinst-plan-size = Download size
newinst-plan-manual-note = { $count ->
    [one] 1 file must be downloaded manually (blocked by its author for third-party launchers). Click it to open its page and save it to your Downloads folder before creating the instance: Hermes picks it up automatically.
   *[other] { $count } files must be downloaded manually (blocked by their authors for third-party launchers). Click each one to open its page and save them to your Downloads folder before creating the instance: Hermes picks them up automatically.
}

## Discover
discover-type-modpacks = Modpacks
discover-refresh = Search again
discover-type-mods = Mods
discover-type-resourcepacks = Resource packs
discover-type-shaders = Shaders
discover-type-datapacks = Data packs
discover-search-placeholder = Search { $platform }
discover-sort = Sort:
discover-sort-relevance = Relevance
discover-sort-downloads = Downloads
discover-sort-follows = Followers
discover-sort-newest = Newest
discover-sort-updated = Recently updated
discover-results = { $count ->
    [one] 1 compatible result
   *[other] { $count } compatible results
}
discover-context-title = Installing into
discover-context-meta = { $loader } · { $version } · filters locked
discover-context-clear = Change instance
discover-context-world = World: { $world }
discover-toast-datapack-library = { $count ->
    [0] { $name } saved to the downloaded data packs of { $instance }. Add it to worlds from the Worlds tab.
    [one] { $name } + 1 dependency saved to the downloaded data packs of { $instance }: { $list }. Add them to worlds from the Worlds tab.
   *[other] { $name } + { $count } dependencies saved to the downloaded data packs of { $instance }: { $list }. Add them to worlds from the Worlds tab.
}
discover-filter-version = Game version
discover-filter-loader = Loader
discover-filter-any = Any
discover-filter-categories = Categories
discover-filter-environment = Environment
discover-env-client = Client
discover-hide-installed = Hide installed
discover-show-more = Show more
discover-show-less = Show less
discover-by = by { $author }
discover-tag-microphone = Needs microphone
discover-install = Install
discover-retry = Retry
discover-installed = Installed
discover-queued = Queued…
discover-downloading = Downloading… { $percent }%
discover-install-unsupported = Installing from this platform is not supported yet.
discover-install-failed = Install failed
discover-no-instances = Create an instance first
discover-job-install = Install { $name }
discover-job-files = { $count ->
    [one] 1 file (with dependencies)
   *[other] { $count } files (with dependencies)
}
discover-job-installing = { $count ->
    [0] Installing { $name }
    [one] Installing { $name } + 1 dependency: { $list }
   *[other] Installing { $name } + { $count } dependencies: { $list }
}
discover-toast-installed = { $count ->
    [0] { $name } installed in { $instance }
    [one] { $name } + 1 dependency installed in { $instance }: { $list }
   *[other] { $name } + { $count } dependencies installed in { $instance }: { $list }
}
discover-toast-deps-unavailable = { $count ->
    [one] { $name } requires { $list }, which has no version for this game version and loader, so it was not installed. { $name } may not work.
   *[other] { $name } requires { $list }, which have no version for this game version and loader, so they were not installed. { $name } may not work.
}
discover-toast-incompatible = { $name } is marked incompatible with { $list }, which is installed in this instance.
discover-toast-optional = Optional add-ons for { $name } (not installed): { $list }
discover-error-no-compatible = No version of { $project } is compatible with this instance.
discover-error-no-hash = { $project } has no file with a published hash; it was not installed.
discover-error-unsupported = This content type cannot be installed into an instance.
discover-error-bad-file = The file name "{ $file }" is not safe; it was not installed.
discover-curseforge-disabled = CurseForge needs an API key. Set HERMES_CURSEFORGE_API_KEY and restart Hermes to search CurseForge.
discover-curseforge-no-key = CurseForge disabled (no API key)
discover-empty = Nothing found. Try other words or fewer filters.
discover-load-more = Load more
discover-loading = Loading…
discover-ago-today = today
discover-ago-days = { $count ->
    [one] 1 day ago
   *[other] { $count } days ago
}
discover-ago-weeks = { $count ->
    [one] 1 week ago
   *[other] { $count } weeks ago
}
discover-ago-months = { $count ->
    [one] 1 month ago
   *[other] { $count } months ago
}
discover-downloads = downloads
discover-detail-unavailable = Project details are not available for this platform yet.
discover-link-page = Project page
discover-link-source = Source code
discover-link-issues = Issues
discover-link-wiki = Wiki
discover-versions = Versions
discover-versions-empty = No compatible versions.
discover-channel-release = Release
discover-channel-beta = Beta
discover-channel-alpha = Alpha

## Icon picker
icon-picker-title = Instance icon
icon-picker-preview = Preview
icon-picker-tab-all = All
icon-picker-tab-default = Default
icon-picker-tab-packs = Modpacks
icon-picker-tab-mine = My icons
icon-picker-search = Search icon
icon-picker-section-packs = Modpack icons
icon-picker-section-default = Hermes defaults
icon-picker-section-mine = My icons
icon-picker-packs-note = Saved automatically when installing
icon-picker-manage = Open folder
icon-picker-mine-empty = No custom icons yet. Drop an image or choose a file.
icon-picker-drop = Drop an image here
icon-picker-formats = PNG, JPG, WebP or GIF (up to { $mb } MB). Cropped square, saved at { $size }×{ $size }.
icon-picker-choose = Choose file…
icon-picker-importing = Importing…
icon-picker-dialog-title = Choose an icon
icon-picker-filter = Images
icon-picker-restore = Restore modpack icon
icon-picker-apply = Apply
icon-builtin-grass = Grass
icon-builtin-forest = Forest
icon-builtin-stone = Stone
icon-builtin-ore = Ore
icon-builtin-tnt = TNT
icon-builtin-gear = Gear
icon-builtin-swords = Swords
icon-builtin-castle = Castle

## Accounts & skins
accounts-title = Accounts
accounts-active = ACTIVE
accounts-empty = No accounts yet.
accounts-unavailable = The account registry could not be opened. Check the logs.
accounts-select = Select an account.
accounts-add-microsoft = Add Microsoft account
accounts-add-offline = Create offline account
accounts-microsoft-unavailable-hint = Microsoft login is not configured in this build.
accounts-remove = Remove account
accounts-remove-title = Remove { $name }?
accounts-remove-body = The account and its saved tokens are removed from this computer. You can sign in again at any time.
accounts-status-offline = Offline · local UUID
accounts-status-verified = Microsoft · game verified
accounts-status-renews = { $hours ->
    [one] Microsoft · renews in 1 h
   *[other] Microsoft · renews in { $hours } h
}
accounts-status-relogin = Sign in again
accounts-status-no-game = Game not owned
accounts-variant-classic = Classic · 4px
accounts-variant-slim = Slim · 3px
accounts-second-layer = 2nd layer
accounts-front = Front
accounts-back = Back
accounts-cape = Cape
accounts-library = Skin library
accounts-library-empty = Your library is empty. Upload a PNG skin (64×64).
accounts-upload = Add skin to library
accounts-open-folder = Open skins folder
accounts-import-url = Import skin from URL
accounts-import-url-title = Import skin from URL
accounts-import-url-desc = Paste the direct link to a skin PNG (64×64 or 64×32). The skin is downloaded, checked and added to the library.
accounts-import-url-field = PNG address
accounts-import-url-hint = On NameMC and similar sites: right-click the skin image → Copy image address.
accounts-import-url-name = Name in the library
accounts-import-url-name-hint = Suggested from the link. If the name is taken, a number is added.
accounts-import-url-action = Import
accounts-import-url-busy = Downloading…
accounts-import-url-retry = Try again
accounts-import-url-open-browser = Open in browser
accounts-import-url-downloading = Downloading from { $host }…
accounts-import-url-limit = Time limit: { $seconds } s. You can cancel at any time.
accounts-import-url-blocked-title = The site refused the download
accounts-import-url-page-title = This is a page, not an image
accounts-import-url-failed-title = Could not import the skin
accounts-skin-dialog-title = Choose a skin
accounts-skin-filter = PNG skins
accounts-move-up = Move up
accounts-move-down = Move down
accounts-reorder-hint = Drag to reorder · Alt+↑/↓
accounts-skin-remove = { $count ->
    [one] Remove skin
   *[other] Remove { $count } skins
}
accounts-skin-remove-title = { $count ->
    [one] Remove “{ $name }”?
   *[other] Remove { $count } skins?
}
accounts-skin-remove-body = { $count ->
    [one] The file is moved to the launcher trash. Accounts already using this skin keep it.
   *[other] The files are moved to the launcher trash. Accounts already using these skins keep them.
}
accounts-skin-remove-confirm = Remove
accounts-skin-remove-failed = { $count ->
    [one] 1 skin could not be removed. Check the logs.
   *[other] { $count } skins could not be removed. Check the logs.
}
accounts-skin-selection-hint = Ctrl+click or Shift+click to select several skins; Delete removes them.
accounts-capes = Capes
accounts-cape-none = None
accounts-offline-skin-note = Offline accounts cannot change their skin on the Minecraft servers.
accounts-discard = Discard
accounts-apply = Apply to account
accounts-applying = Applying…
accounts-login-title = Add Microsoft account
accounts-login-subtitle = Official Microsoft login · Hermes never sees your password
accounts-login-browser-title = Waiting for the browser…
accounts-login-browser-body = Finish signing in on the Microsoft page that opened in your browser.
accounts-login-xbox-title = Authenticating with Xbox Live…
accounts-login-xbox-body = You signed in on the browser. Getting the XSTS token for Minecraft.
accounts-login-minecraft-title = Signing in to Minecraft…
accounts-login-minecraft-body = Exchanging the Xbox token and checking game ownership.
accounts-login-profile-title = Reading your profile…
accounts-login-profile-body = Getting your player name, UUID and skins.
accounts-login-reopen = Open browser again
accounts-login-copy = Copy link
accounts-login-other-device = or sign in on another device
accounts-login-device = Go to { $site } and enter the code:
accounts-login-expires = The code expires in { $time }
accounts-login-note = Tokens are encrypted in the credential vault. The game only receives the session token.
accounts-login-retry = Try again
accounts-login-help = Learn more
accounts-offline-title = Create offline account
accounts-offline-policy = Offline accounts play singleplayer and offline-mode servers. They require a Microsoft account that owns Minecraft on this computer.
accounts-offline-placeholder = Player name
accounts-offline-rule = 3 to 16 characters: letters, numbers and _
accounts-offline-uuid = Offline UUID: { $uuid }
accounts-offline-create = Create account

## Settings — Java and memory
settings-java-subtitle = Defaults inherited by every instance. Each instance can override them.
settings-java-installs = Java installations
settings-java-installs-desc = { $count ->
    [one] 1 installation detected. Instances pick the best match automatically.
   *[other] { $count } installations detected. Instances pick the best match automatically.
}
settings-java-detecting = Detecting Java installations…
settings-java-none = No Java installation found. Hermes downloads the right runtime when you play.
settings-java-detect = Detect again
settings-java-managed-tag = Managed by Hermes
settings-java-managed = Managed runtimes
settings-java-managed-desc = Downloaded by Hermes into the data folder.
settings-java-download = Download Java
settings-java-download-desc = Install a runtime in the Hermes data folder. To force it on an instance, pick it in the instance Java settings.
settings-java-download-button = Download and install
settings-java-download-again = Download again (update)
settings-java-downloading = Downloading Java…
settings-java-download-installed = Already installed. Downloading again replaces it with the latest build.
settings-java-dist-mojang = The runtime Minecraft itself uses. Recommended for most players.
settings-java-dist-temurin = Eclipse Adoptium build of OpenJDK, a community standard for modded play.
settings-java-dist-zulu = Azul build of OpenJDK, with long support for older versions.
settings-java-memory = Memory
settings-java-ram = System memory: { $ram }
settings-java-ram-unknown = System memory unknown
settings-java-min = Minimum (-Xms)
settings-java-min-desc = Heap reserved at start.
settings-java-max = Maximum (-Xmx)
settings-java-max-desc = Upper limit of the JVM heap.
settings-java-recommended = Recommended for this computer: { $min } – { $max }
settings-java-apply-recommended = Apply recommendation
settings-java-gc = Garbage collector
settings-java-gc-desc = Presets tested per Java version. Invalid flags are blocked before launch.
settings-java-gc-g1 = G1GC
settings-java-gc-g1-desc = Default, stable
settings-java-gc-zgc = Generational ZGC
settings-java-gc-zgc-desc = Java 21+, minimal pauses
settings-java-gc-shenandoah = Shenandoah
settings-java-gc-shenandoah-desc = Low latency
settings-java-gc-custom = Custom
settings-java-gc-custom-desc = Manual flags only
settings-java-args = Extra JVM arguments
settings-java-args-desc = Added after the preset, separated by spaces. Saved when you press Enter or leave the field.
settings-java-args-placeholder = -XX:+UseStringDeduplication

## Settings — Default sandbox
settings-sandbox-subtitle = Protection applied to new instances. Each instance can change its profile and override single permissions.
settings-sandbox-profile = Default profile for new instances and modpacks
settings-sandbox-profile-desc = Used when you create an instance, import a file or install a modpack (Modrinth, CurseForge, Technic, FTB, MultiMC/Prism), unless you pick another profile there. Existing instances and duplicates keep their own profile.
settings-sandbox-strict = Strict
settings-sandbox-strict-desc = No network outside the server list, no links or clipboard, no server resource packs. Mods cannot load native libraries they extract while running (some voice chat or database mods need Balanced).
settings-sandbox-balanced = Balanced
settings-sandbox-balanced-desc = Network allowed; links, clipboard and server packs ask first. Recommended.
settings-sandbox-off = Off
settings-sandbox-off-desc = The game runs with the same permissions as you. Not recommended.
settings-sandbox-off-warning = With the sandbox off, a malicious mod can read your files and browser data.
settings-sandbox-permissions = Permissions
settings-sandbox-permissions-desc = What the default profile allows. Each instance can override single permissions in Settings → Sandbox, e.g. allow the microphone for voice chat.
settings-sandbox-perm-network = Network
settings-sandbox-perm-network-desc = Connections the game may open.
settings-sandbox-perm-loopback = Servers on this PC
settings-sandbox-perm-loopback-desc = localhost, this PC's network address, Docker and WSL.
settings-sandbox-perm-microphone = Microphone
settings-sandbox-perm-microphone-desc = Needed by voice chat mods. Allow it per instance.
settings-sandbox-perm-packs = Server resource packs
settings-sandbox-perm-packs-desc = Downloaded by the game when joining servers.
settings-sandbox-perm-clipboard = Clipboard
settings-sandbox-perm-clipboard-desc = Mediated by Hermes.
settings-sandbox-perm-links = Open links and files
settings-sandbox-perm-links-desc = The game asks Hermes; you confirm before it opens.
settings-sandbox-perm-processes = Child processes
settings-sandbox-perm-processes-desc = Mods cannot start other programs.
settings-sandbox-allow = Allowed
settings-sandbox-ask = Ask
settings-sandbox-deny = Blocked
settings-sandbox-network-all = Allowed
settings-sandbox-network-list = Server list only
settings-sandbox-network-blocked = Blocked

## Settings — Downloads and storage
settings-downloads-subtitle = Parallel downloads, where Hermes keeps its data and the cache.
settings-downloads-network = Downloads
settings-downloads-parallel = Parallel downloads
settings-downloads-parallel-desc = Total files downloaded at the same time.
settings-downloads-per-host = Per server
settings-downloads-per-host-desc = Simultaneous downloads from the same host.
settings-downloads-folders = Folders
settings-downloads-data = Data folder
settings-downloads-config = Configuration
settings-downloads-cache-dir = Cache
settings-downloads-open = Open
settings-downloads-cache = Cache
settings-downloads-cache-desc = Images, API responses and downloaded modpacks. Safe to clear.
settings-downloads-cache-size = Cache size: { $size }
settings-downloads-measuring = measuring…
settings-downloads-clear = Clear cache
settings-downloads-clearing = Clearing…
settings-mock-note = Mock mode: nothing is written to disk.


## Settings — Shortcuts
settings-shortcuts-subtitle = Keyboard shortcuts available everywhere in Hermes. Click a shortcut to change it.
settings-shortcuts-global = Global
settings-shortcuts-global-desc = Each action can have several shortcuts; the first one is shown in menus and tooltips.
settings-shortcuts-fixed = Fixed
settings-shortcuts-fixed-desc = Keys used to move around and close dialogs. They cannot be changed.
settings-shortcut-filter = Filter the current list
settings-shortcut-refresh = Refresh (Discover: search again)
settings-shortcuts-not-set = Not set
settings-shortcuts-press = Press keys…
settings-shortcuts-capture-hint = Esc cancels · Backspace removes this shortcut
settings-shortcuts-use-esc = Use Esc
settings-shortcuts-add = Add alternative shortcut
settings-shortcuts-change = Change shortcut
settings-shortcuts-remove = Remove shortcut
settings-shortcuts-reset = Reset to default
settings-shortcuts-reset-all = Reset all
settings-shortcuts-conflict = { $chord } is already used by “{ $action }”. Move it to “{ $target }”?
settings-shortcuts-replace = Replace
settings-shortcuts-cancel = Cancel
settings-shortcuts-rules = Shortcuts need { $os ->
        [mac] ⌃, ⌥ or ⌘
       *[other] Ctrl or Alt
    } (function keys F1–F24 work alone). Esc alone can only be added to Back, and it runs only when there is no dialog, menu or selection to close.
settings-shortcuts-reserved-text = { $chord } types text in input fields. Add Ctrl or Alt.
settings-shortcuts-reserved-navigation = { $chord } moves focus or edits text. Add Ctrl or Alt.
settings-shortcuts-reserved-editing = { $chord } is used to copy, paste and undo in text fields.
settings-shortcuts-reserved-system = { $chord } is used by the operating system.
settings-shortcuts-reserved-escape = Esc alone closes dialogs. It can only be added to Back.
settings-shortcut-palette = Command palette
settings-shortcut-new-instance = New instance
settings-shortcut-settings = Settings
settings-shortcut-back = Back
settings-shortcut-forward = Forward
settings-shortcut-escape = Close dialog / clear selection
settings-shortcut-tab = Move focus to the next control
settings-shortcut-activate = Activate the focused control

## Settings — Advanced
settings-advanced-subtitle = Diagnostics for troubleshooting.
settings-advanced-diagnostics = Diagnostics
settings-advanced-log-level = Log level
settings-advanced-log-level-desc = Default uses the RUST_LOG environment variable ({ $default }). Changes apply immediately.
settings-advanced-log-default = Default
settings-advanced-log-error = Error
settings-advanced-log-warn = Warn
settings-advanced-log-info = Info
settings-advanced-log-debug = Debug
settings-advanced-log-trace = Trace
settings-advanced-logs = Logs folder
settings-advanced-logs-desc = { $path }
settings-advanced-open-logs = Open logs folder

## Settings — About
settings-about-version = Version { $version }
settings-about-license = License
settings-about-license-desc = Free software under the Apache License 2.0.
settings-about-third-party = Third-party components
settings-about-third-party-desc = GPUI Kit (Apache-2.0), Lucide icons (ISC), Inter and JetBrains Mono fonts (SIL OFL 1.1) and other permissive Rust crates.
settings-about-links = Links
settings-about-link-license = Apache License 2.0
settings-about-link-lucide = Lucide icons license
settings-about-link-inter = Inter font license
settings-about-link-gpui = GPUI Kit
settings-about-trademark = Trademarks
settings-about-trademark-body = NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT. Minecraft is a trademark of Mojang AB.
settings-about-name-notice = The "Hermes Client" name and logo are not covered by the software license.

# CurseForge: files whose authors blocked third-party downloads
discover-manual-open-page = Open download page

# New instance: blocked files in the import preview, inline group creation; install state
newinst-plan-manual-found = { $found } of { $count } found
newinst-plan-manual-all-found = { $count ->
    [one] The blocked file was found: it is copied into the instance when it is created.
   *[other] All { $count } blocked files were found: they are copied into the instance when it is created.
}
newinst-manual-status-found = Found
newinst-manual-status-missing = Waiting for download
newinst-manual-download = Download
newinst-manual-watching = Watching your Downloads folder
newinst-group-create-tip = Create group
library-installing-cancel = Installing: Play becomes available when it finishes. Click to cancel.
instance-play-installing-tip = This instance is still installing. Play becomes available when it finishes.
instance-cancel-install = Cancel installation
job-install-java = Installing Java { $major } ({ $vendor })
