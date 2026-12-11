# Discover: Technic install and FTB (read-only)
discover-ftb-open = FTB website
discover-ftb-notice-title = Experimental source
discover-ftb-notice = FTB packs are installed through Feed The Beast's unofficial API, which can change without notice. Installing uses the newest release. Files hosted only on CurseForge are downloaded through the CurseForge API when a key is configured; otherwise, and when an author blocks third-party downloads, they are listed for manual download.
discover-technic-installs = installs
discover-technic-solder = Solder pack
discover-technic-solder-down = Solder server unreachable
discover-technic-zip = Single zip
discover-technic-install-build = Install build { $build }
discover-technic-install-note = Installs as a new instance. Every file from Solder is checked against its published MD5; old packs with bin/modpack.jar are set up as jar mods.
discover-technic-zip-version = This pack is a single download (version { $version }).
discover-technic-recommended = Recommended
discover-no-filters = This source has no search filters; it lists modpacks only.
discover-technic-latest = Latest
technic-error-md5 = "{ $file }" did not match the checksum published by the pack's Solder server. It was not installed; try again later.
technic-error-nothing = This pack has no build to download.
technic-error-no-minecraft = The pack does not say which Minecraft version it needs.

# Instance → Worlds
worlds-title = Worlds
worlds-summary = { $count ->
    [one] 1 world · { $size }
   *[other] { $count } worlds · { $size }
}
worlds-empty = No worlds yet. Play once or restore a backup.
worlds-refresh = Refresh
worlds-open-saves = Open saves folder
worlds-restore = Restore backup
worlds-restore-recent = Recent backups
worlds-restore-file = Choose a zip file…
worlds-restore-dialog = Restore a world backup
worlds-zip-filter = World backup (zip)
worlds-damaged = level.dat unreadable
worlds-mode-survival = Survival
worlds-mode-creative = Creative
worlds-mode-adventure = Adventure
worlds-mode-spectator = Spectator
worlds-mode-hardcore = Hardcore
worlds-mode-unknown = Unknown mode
worlds-field-mode = Game mode
worlds-field-version = Last opened in
worlds-field-played = Last played
worlds-field-size = Size
worlds-field-backup = Last backup
worlds-backup = Back up
worlds-backup-none = Never
worlds-backup-done = Backup saved: { $file }
worlds-restore-done = Restored as "{ $name }"
worlds-copy-to = Copy to instance
worlds-copy-done = World copied to { $instance }
worlds-delete = Move to trash
worlds-deleted = "{ $name }" moved to the trash
worlds-locked = Close the game to change this world.
worlds-job-backup = Back up { $name }
worlds-job-restore = Restore { $file }
worlds-job-copy = Copy { $name } to { $instance }
worlds-datapacks = Data packs
worlds-datapacks-empty = This world has no data packs.
worlds-datapacks-hint = Changes apply the next time the world is opened.
worlds-datapack-add = Add
worlds-datapack-dialog = Add data packs
worlds-datapack-filter = Data pack (zip)
worlds-datapack-remove = Move to trash
worlds-datapack-removed = "{ $name }" moved to the trash
worlds-datapack-from-disk = From disk…
worlds-datapack-from-library = From downloaded data packs…
worlds-datapack-browse = Browse data packs
worlds-datapack-library = Downloaded data packs
worlds-datapack-library-empty = No data packs downloaded for this instance yet. Use "Browse data packs" to find some.
worlds-datapack-library-worlds = Add to worlds
worlds-datapack-library-apply = { $worlds ->
    [one] Add to 1 world
   *[other] Add to { $worlds } worlds
}
worlds-datapack-library-added = { $count ->
    [one] 1 data pack added to { $list }
   *[other] { $count } data packs added to { $list }
}

# Accounts: client ID not approved by Mojang yet
accounts-login-not-approved-title = Minecraft sign-in is not enabled for this build yet
accounts-login-not-approved = Your Microsoft account signed in correctly, but Minecraft's servers refused this copy of Hermes: its app registration (client ID) is still waiting for Mojang's approval. This is not a problem with your account, and trying again will not help until the approval is granted.
accounts-login-not-approved-offline = Meanwhile you can play singleplayer, LAN and offline-mode servers with an offline account.
accounts-login-not-approved-no-offline = Offline accounts unlock after a Microsoft account that owns Minecraft has been added, so for now use a Hermes build whose client ID is approved.
accounts-login-use-offline = Use an offline account
