# Modpack updates (library badge, instance Update button, update dialog).

status-pack-update = Update { $version }
status-pack-update-tip = Modpack update available: { $version }
pack-update-menu = Modpack versions…
pack-update-button = Update
pack-update-button-tip = Modpack version { $version } is available
pack-update-title = Update modpack
pack-update-installed = Installed
pack-update-installed-tag = installed
pack-update-target = Update to
pack-update-unknown-version = Unknown version
pack-update-unknown-source = This instance was not installed from a known modpack, so its versions cannot be listed.
pack-update-loading-versions = Loading versions…
pack-update-pick-version = Choose a version
pack-update-include-prereleases = Include beta and alpha versions
pack-update-channel-release = Release
pack-update-channel-beta = Beta
pack-update-channel-alpha = Alpha
pack-update-changelog = Changelog
pack-update-loading-changelog = Loading the changelog…
pack-update-no-changelog = This version has no changelog.
pack-update-changes = What changes
pack-update-analyzing = Downloading the modpack and comparing it with this instance…
pack-update-same-version = This version is already installed.
pack-update-no-changes = No files change.
pack-update-loader-change = Switches to { $target }
pack-update-mods-updated = { $count ->
    [one] 1 mod updated
   *[other] { $count } mods updated
}
pack-update-mods-added = { $count ->
    [one] 1 mod added
   *[other] { $count } mods added
}
pack-update-mods-removed = { $count ->
    [one] 1 mod removed
   *[other] { $count } mods removed
}
pack-update-files-changed = Other files: { $added } added, { $changed } changed, { $removed } removed
pack-update-conflicts = { $count ->
    [one] 1 file you changed is also changed by the pack
   *[other] { $count } files you changed are also changed by the pack
}
pack-update-kept-modified = { $count ->
    [one] 1 file you changed is no longer in the pack and will be kept
   *[other] { $count } files you changed are no longer in the pack and will be kept
}
pack-update-manual = { $count ->
    [one] 1 file must be downloaded by hand (listed in the Content tab afterwards)
   *[other] { $count } files must be downloaded by hand (listed in the Content tab afterwards)
}
pack-update-download-size = Download: { $size }
pack-update-reconstructed = The files of the installed version were not recorded; they were compared with that version downloaded again.
pack-update-conflicts-title = Files you changed
pack-update-policy-title = If you changed a file the pack also changes
pack-update-keep-mine = Keep my changes
pack-update-keep-mine-desc = Your edited configs stay as they are. Recommended.
pack-update-use-pack = Use the pack's version
pack-update-use-pack-desc = Replace your edits with the new pack files (they go into the backup).
pack-update-backup = Back up worlds and settings first
pack-update-backup-hint = .hermes/backups
pack-update-downgrade-warning = This is an older version. Going back can break worlds created with newer mods; keep the backup on.
pack-update-running = Close the game to update this instance.
pack-update-user-files-kept = Mods and files you added yourself are kept.
pack-update-action-update = Update to { $version }
pack-update-action-switch = Switch to { $version }
pack-update-action-update-plain = Update
pack-update-job = Update { $name } to { $version }
pack-update-done = Modpack updated to { $version }.
pack-update-done-missing = Modpack updated to { $version }. { $count ->
    [one] 1 file must still be downloaded by hand (Content tab).
   *[other] { $count } files must still be downloaded by hand (Content tab).
}
pack-update-mock-applied = Mock mode: nothing was changed.
pack-update-failed = The modpack could not be updated
pack-update-error-no-file = Version { $version } has no file to download.
pack-reinstall-button = Reinstall
pack-reinstall-title = Reinstall { $name }?
pack-reinstall-body = The installed version of the modpack is downloaded again, and its mods, shaders and resource packs are restored. Pack mods you updated or replaced go back to the pack's version (the other copy is kept in the instance's backups).
pack-reinstall-keeps = Your worlds, options, settings, server list and the files you added are kept.
pack-reinstall-note = Packs without versioned builds are reinstalled with the version published now.
pack-reinstall-job = Reinstalling { $name }
pack-reinstall-done = { $name } was reinstalled ({ $count } files restored).
pack-reinstall-done-missing = { $name } was reinstalled, but { $missing } files must be downloaded by hand (see the Content tab).
