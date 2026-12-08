# Missing files: pending manual downloads ("Blocked mods"), drag and drop, error actions.

missing-title = { $count ->
    [one] 1 file must be downloaded manually
   *[other] { $count } files must be downloaded manually
}
missing-title-optional = { $count ->
    [one] 1 optional file can be downloaded manually
   *[other] { $count } optional files can be downloaded manually
}
missing-desc = Their authors don't allow launchers to download them. Open each download page in your browser; Hermes checks every file by hash and adds it to this instance.
missing-downloads-folder = Downloads
missing-watching = Watching { $folder } for new files
missing-not-watching = Not watching the Downloads folder. Use “Locate file…” or drop the files here.
missing-check-again = Check Downloads again
missing-checking = Checking…
missing-open-all = Open all pages
missing-open-page = Open download page
missing-locate = Locate file…
missing-dismiss = Remove from the list (the file will not be installed)
missing-required = Required
missing-optional = Optional
missing-action-show = Show
missing-action-launch-anyway = Launch anyway
missing-launch-blocked = { $count ->
    [one] 1 file of “{ $instance }” must be downloaded manually before playing.
   *[other] { $count } files of “{ $instance }” must be downloaded manually before playing.
}
missing-toast-found = “{ $file }” was found in Downloads and added to “{ $instance }”.
missing-toast-located = “{ $file }” verified and added to “{ $instance }”.
missing-toast-none-found = No matching files in Downloads yet.
missing-toast-install-pending = { $count ->
    [one] 1 dependency must be downloaded manually.
   *[other] { $count } dependencies must be downloaded manually.
}
missing-toast-drop-resolved = { $count ->
    [one] 1 missing file added to “{ $instance }”.
   *[other] { $count } missing files added to “{ $instance }”.
}
missing-toast-drop-added = { $count ->
    [one] 1 file added to “{ $instance }”.
   *[other] { $count } files added to “{ $instance }”.
}
missing-toast-drop-present = { $count ->
    [one] That file is already installed.
   *[other] { $count } files are already installed.
}
missing-toast-drop-rejected = “{ $file }” was not added: { $reason }
missing-drop-no-instance = Open an instance to add mods or packs by dropping them on the window.
missing-drop-unreadable = the file could not be read.
missing-drop-not-a-file = it is not a file.
missing-drop-datapack = it is a data pack; add it to a world in the Worlds tab.
missing-drop-unsafe = the archive is damaged or contains unsafe paths.
missing-drop-unknown = it is not a mod, resource pack, shader pack or modpack.
missing-drop-bad-name = its file name is not allowed.
missing-drop-exists = another file named “{ $file }” is already installed.
missing-error-mismatch = “{ $file }” is not the expected file (its hash does not match). Download it again from the download page.
missing-error-too-large = “{ $file }” is too large.
missing-error-not-a-file = “{ $file }” is not a file.
missing-error-io = The file could not be copied into the instance.

error-action-download-manually = Download manually
error-action-open-link = Open link
error-action-open-logs = Open logs
