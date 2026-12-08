# Instance → Settings → Game & loader (change the Minecraft version and mod loader).

inst-settings-game = Game & loader
instance-chip-change-loader = Change the game version or loader
loader-desc = Change the Minecraft version and add, switch or remove the mod loader.
loader-vanilla = Vanilla
loader-current = current
loader-mc-version = Minecraft version
loader-show-snapshots = Show snapshots
loader-checking = Checking which loaders support this version…
loader-unavailable = Not available for { $version }: { $loaders }
loader-vanilla-note = No loader: mods in the mods folder are not loaded.
loader-pick-recommended = Recommended ({ $version })
loader-pick-latest = Latest ({ $version })
loader-version-warning = Changing Minecraft from { $from } to { $to } can break worlds and mods. A world opened in a newer version cannot be opened in an older one again.
loader-backup-worlds = { $count ->
    [one] Back up the world first
   *[other] Back up the { $count } worlds first
}
loader-remove-warning = { $count ->
    [one] Vanilla loads no mods: 1 enabled mod stays in the mods folder but will not load.
   *[other] Vanilla loads no mods: { $count } enabled mods stay in the mods folder but will not load.
}
loader-switch-warning = { $count ->
    [one] 1 enabled mod was made for another loader and will not load with { $loader }.
   *[other] { $count } enabled mods were made for another loader and will not load with { $loader }.
}
loader-inactive-mods = { $count ->
    [one] 1 enabled mod made for { $made } is inactive with { $loader }. It stays in the mods folder.
   *[other] { $count } enabled mods made for { $made } are inactive with { $loader }. They stay in the mods folder.
}
loader-more = +{ $count } more
loader-disable-mods = Disable them
loader-mods-disabled = { $count ->
    [one] Disabled 1 mod.
   *[other] Disabled { $count } mods.
}
loader-running = Stop the game to change the version or loader.
loader-busy = Another task is working on this instance; wait for it to finish.
loader-reset = Reset
loader-apply = Apply and install
loader-applied = Game version and loader updated.
loader-job-title = Change { $name } to { $target }
