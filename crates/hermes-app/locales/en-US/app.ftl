# hermes-app — en-US (default and fallback)

app-title = Hermes Client

## Navigation
nav-library = Library
nav-discover = Discover
nav-skins = Skins
nav-settings = Settings
topbar-search = Search or run a command…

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
library-group-category = Category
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
settings-accounts = Accounts and services
settings-shortcuts = Shortcuts
settings-advanced = Advanced
settings-about = About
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
