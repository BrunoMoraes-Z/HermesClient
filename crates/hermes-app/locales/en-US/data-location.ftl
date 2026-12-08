# Data location: Settings > Downloads and storage > Folders, the "move data" dialog and the
# fallback notice.

data-location-kind-exe-dir = Next to the launcher
data-location-kind-system = System folders
data-location-kind-custom = Custom folder
data-location-kind-override = Set by HERMES_DATA_DIR
data-location-kind-legacy-portable = Portable (older layout)
data-location-desc-exe-dir = Instances, settings and cache live in folders next to hermes.exe.
data-location-desc-system = Hermes uses the application data folders of your user profile.
data-location-desc-custom = Hermes keeps its folders in a location you chose.
data-location-desc-override = The HERMES_DATA_DIR environment variable sets the data folder, so it cannot be changed here.
data-location-desc-legacy-portable = This portable copy keeps everything inside its data folder.
data-location-row = Location
data-location-row-desc = Moving renames or copies every Hermes folder, then Hermes restarts.
data-location-change = Change…
data-location-move-default = Move next to the launcher
data-location-bootstrap = The choice is saved in { $path }.
data-location-fallback-exe = The launcher's folder ({ $path }) is read-only for your user, so Hermes uses the system folders.
data-location-fallback-custom = The folder { $path } is not available, so Hermes uses the system folders this time.
data-location-pick-prompt = Choose folder

data-move-offer-title = Move your Hermes data?
data-move-offer-desc = Hermes now keeps its data in folders next to the launcher. Your instances, accounts and settings from an earlier version are still in the system folders.
data-move-confirm-title = Move Hermes data?
data-move-confirm-desc = Instances, settings and cache will be moved to the new location (folders data, config and cache). Hermes restarts when it finishes.
data-move-from = Current location
data-move-to = New location
data-move-size = { $size } in { $files ->
    [one] { $files } file
   *[other] { $files } files
}
data-move-measuring = Measuring…
data-move-blocked-game = Close running games before moving the data.
data-move-blocked-jobs = Wait for downloads and installs to finish before moving the data.
data-move-start = Move data
data-move-keep = Keep current location
data-move-cancel = Cancel
data-move-moving-title = Moving your data…
data-move-moving-desc = Keep Hermes open. If anything fails, everything stays in the current location.
data-move-progress = { $done } of { $total }
data-move-done-title = Data moved
data-move-done-desc = Hermes now keeps its data in { $path }. Restart Hermes to continue.
data-move-leftovers = Some old files could not be removed because they are in use. You can delete them later: { $path }
data-move-restart = Restart Hermes
data-move-failed-title = Could not move the data
data-move-failed-desc = Your data was left in its current location.
data-move-close = Close
data-move-job = Moving Hermes data
data-move-keep-failed = Could not save the choice in { $path }.

data-notice-title = Using the system folders
data-notice-ok = OK
