# Modpack updates

Update detection and whole-pack update / version switch for instances created from a modpack
(Modrinth `.mrpack`, CurseForge zip, installed from Discover or imported from a file).

## What other launchers do (sources)

Only public user documentation, guides, release notes and issue discussions were read; no
GPL launcher source code was read or reused.

- Prism Launcher added a "modpack update page in instance settings" in 6.0
  (<https://prismlauncher.org/news/release-6.0/>). Users update from *Edit → Modrinth/CurseForge →
  pick a version → Update pack*, or *Update from file* for a downloaded zip; files the authors block
  are listed for manual download afterwards
  (<https://www.creeperhost.net/help/docs/minecraft/launchers/prism>,
  <https://official-monsanctuary-wiki.gitbook.io/official-monsanctuary-wiki/tutorials/install-tutorial/prism-launcher/updating-the-modpack-in-prism>,
  <https://moddedmc.wiki/en/project/optimum-fuse/latest/docs/post_installation/updating>).
- The most common complaint is that an update **overwrites the user's config changes** without
  warning (`options.txt`, `config/`); the open request asks for comparing hashes of files the user
  modified since the previous version and letting the user choose
  (<https://github.com/PrismLauncher/PrismLauncher/issues/748>). Later release notes add "ask before
  deleting saves as part of a modpack update" (#4622) and a Modrinth changelog view.
- Pack authors advise not to downgrade (worlds may break) and to back up first.

Takeaways for Hermes: version picker in the same dialog (update, downgrade, switch), changelog,
never overwrite user-modified files silently, keep user-added content, back up first, blocked files
through the existing missing-files flow.

## Recorded provenance

`instance.toml` `[source]` (`hermes_core::SourceSpec`: platform, project id, version id) is kept
as is. New, backwards-compatible file **`<instance>/.hermes/pack.json`**
(`hermes_instance::modpack::PackState`): platform, project id, version id, the pack's own version
label, pack name, game/loader versions, the instance's update channel (`release` default, `beta`,
`alpha`) and the list of files the pack installed (`path`, SHA-1 of the pack's copy, size, origin
`download`/`override`/`manual`, optional flag, project id). Written by the modpack import
(`ui::pack_import::install` → `services::pack_apply::record_install`) and after every update.

- Project identification of imported zips reuses `ui::pack_import::icon::identify` (Modrinth
  `version_file/{sha1}`, CurseForge fingerprint).
- Instances installed before `pack.json` existed: their `[source]` is enough to check for updates;
  at update time the installed version is downloaded again to reconstruct its file list (shown in
  the dialog). Without a version id every pack file counts as new (user files are then conflicts,
  never silently overwritten).

## Update check (`services::pack_updates`)

At startup (+10 s), every 6 h and on demand (channel change in the dialog). Per platform one
batched project lookup (`GET /v2/projects?ids=`, `POST /v1/mods`) gives each project's "updated"
date; a pack's version list (`GET /v2/project/{id}/version`, `GET /v1/mods/{id}/files`) is fetched
only when that date changed since the cached list. Newer = published after the installed version
and allowed by the channel. Packs that publish parallel lines per Minecraft version (Fabulously
Optimized: 6.x for 1.21.1, 14.x for newer releases) stay on their line: the newest newer version
supporting the installed version's game versions is offered first, a newer line only when the
instance is up to date on its own. Results drive the library card status ("Modpack update: 2.14", reusing
`InstanceStatus::UpdateAvailable`) and the instance header **Update** button.

## Update dialog (`ui::pack_update`)

Installed → chosen version (dropdown of every version the channel allows; older ones = switch,
with a downgrade warning), "Include beta and alpha", changelog (Modrinth markdown; CurseForge
`/files/{id}/changelog` HTML reduced to text), a dry-run summary (mods added/updated/removed —
a removed and an added file of the same project count as one update —, other files, files the user
changed, game/loader switch, manual downloads, download size), conflict policy (**Keep my changes**
default / Use the pack's version) and "Back up worlds and settings first" (default on).

## Applying (`services::pack_apply::run`, job `UpdateContent`, instance lock)

1. Take the instance lock (refused while the game runs); download the pack version (cached by hash);
   parse (`.mrpack` / CurseForge resolved through the API).
2. Extract the overrides to `.hermes/pack-update/staging`, list the target files, then the
   three-way plan (`hermes_instance::modpack::plan_update`) of old record × new pack × disk:
   untouched files follow the pack (update/remove), user-changed files the pack also changes are
   conflicts (policy), user-changed files the pack drops are kept, files the pack never installed
   are not touched, disabled mods stay disabled, missing optional files stay missing.
3. Download only the files that change into staging (hash verified); blocked files are picked up
   from Downloads when present, else recorded as pending manual downloads (Content tab).
4. Optional backup (each world zipped + `modpack::backup_settings`), then `apply_plan`: everything
   replaced or removed is moved into a journal first; any error rolls back.
5. Write `pack.json`, `[source]`, rebuild `hermes.lock` with platform sources.
6. If the pack needs another game/loader version, `loader_change::run` installs it; if that fails the
   journal, `instance.toml`, `pack.json` and `hermes.lock` are restored. Then the journal is deleted.

## Verification

- Unit tests: `hermes_instance::modpack` (diff, conflict policy, rollback, manual files, backup),
  `services::pack_updates` (channel filter, ordering, game-version lines, changelog text, batched
  check against fake Modrinth/CurseForge servers), `services::pack_apply` (targets, recording,
  end-to-end update of a `.mrpack` served by a fake CDN, refusal while running).
- Real check (`live_modrinth_pack_update`, ignored by default, temporary data root): Fabulously
  Optimized 6.3.4 installed through the import, update to 6.5.0 detected and applied (50 files
  verified by SHA-1, user mod and user-edited config kept, Fabric loader switched to 0.19.3 by the
  loader-change service).

## Limitations

- Technic, FTB and Prism/MultiMC imports are not updatable (FTB downloads are disabled by policy;
  Technic/Solder builds are not tracked yet).
- Cancelling during the loader install leaves the new files with the loader change not applied; the
  next Play installs it.
- A user who deleted a required (non-optional) pack file gets it back on update.
