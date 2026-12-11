# hermes-launch: launch pipeline messages.

# Forge / NeoForge installer (launch-forge-*)
launch-forge-jar-mod-unsupported = Forge for Minecraft { $game } is a "jar mod" from before the installer era and is not supported. Choose Minecraft 1.6.1 or newer.
launch-forge-unsupported-game-version = { $loader } is not available for Minecraft { $game }.
launch-forge-not-forge-like = { $loader } is not installed with the Forge installer.
launch-forge-installer-not-found = The { $loader } installer for version { $version } was not found. The version may have been removed; pick another one.
launch-forge-invalid-installer = The loader installer is damaged or uses an unknown format ({ $what }).
launch-forge-unsafe-installer = The loader installer contains an unsafe file and was rejected: { $path }.
launch-forge-integrity-failed = A loader file failed integrity verification ({ $what }). Try installing again.
launch-forge-processor-failed = An installation step of the loader failed ({ $processor }). See the log for details.
launch-forge-processor-timeout = An installation step of the loader took too long and was stopped ({ $processor }).
launch-forge-processor-output-mismatch = An installation step of the loader produced an unexpected file ({ $processor }). Try installing again.
launch-forge-missing-library = A file required by the loader is missing: { $library }.
launch-forge-disk-error = Could not read or write a loader file on disk: { $path }.
launch-forge-cancelled = Loader installation was cancelled.

# Launch pipeline (launch-error-*, launch-warning-*, launch-exit-*)
launch-error-unsupported-loader = { $loader } instances cannot be launched by this version of Hermes yet.
launch-error-loader-version-missing = This instance uses { $loader } but no loader version is selected. Pick one in the instance settings.
launch-error-invalid-version = The metadata of Minecraft { $version } is incomplete or invalid.
launch-error-missing-library = A required game file is missing and cannot be downloaded: { $library }.
launch-error-java-not-found = No Java { $major } runtime is available. Install one or let Hermes manage Java for this instance.
launch-error-java-incompatible = The selected Java is version { $actual }, but this game needs Java { $required }.
launch-error-java-outside-data-root = Java { $major } at { $path } cannot run inside the sandbox because it is installed outside the Hermes data folder. Use a Java runtime managed by Hermes.
launch-error-natives = Could not extract the game's native libraries. Try launching again.
launch-error-io = Could not read or write { $path }.
launch-error-command-line-too-long = The game command line is too long ({ $length } characters).
launch-error-cancelled = The launch was cancelled.
launch-warning-java-outside-data-root = Java { $major } at { $path } is outside the Hermes data folder. Hermes runs it in the sandbox from a temporary drive letter; if that fails, copy it into Hermes or use a Java runtime managed by Hermes.
launch-warning-java-newer = Using Java { $actual } for a game made for Java { $required }.
launch-warning-unknown-placeholder = The version metadata uses an unknown argument (${ $name }); it was passed unchanged.
launch-warning-server-list-unavailable = "Only listed servers" is not available yet on this system, so this instance runs with the network blocked (single player works). To play online, allow all connections in the instance's sandbox settings or use the Balanced profile.
launch-warning-library-pinned = { $library } has no published checksum; its hash was recorded on first download and will be verified from now on.
launch-exit-ok = The game closed normally.
launch-broker-rejected-scheme = The game asked to open "{ $target }". Only web links (http and https) can be opened.
launch-broker-rejected-url = The game asked to open an invalid or unsafe link: { $target }
launch-broker-rejected-path = The game asked to open "{ $path }", which is outside the instance folder or does not exist.
launch-exit-killed = The game was stopped.
launch-exit-crashed = The game crashed (code { $code }). A crash report was saved.
launch-exit-early = The game closed right after starting (code { $code }). The sandbox or the graphics driver may be blocking it.
launch-exit-error = The game closed with an error (code { $code }).

# Legacy versions: jar mods, Forge ≤ 1.5.2, FML runtime files, Technic packs (launch-legacy-*)
launch-legacy-jar-mod-missing = The jar mod { $file } listed in this instance was not found. Add it again or remove it from the instance settings.
launch-legacy-jar-mod-unsafe = The jar mod path { $file } points outside the instance folder and was refused.
launch-legacy-jar-mod-integrity = The jar mod { $file } was modified since it was added (checksum mismatch).
launch-legacy-invalid-archive = { $file } is not a valid zip/jar file or contains unsafe entries.
launch-legacy-archive-too-large = { $file } is too large to be applied as a jar mod.
launch-legacy-forge-not-found = Forge { $version } for Minecraft { $game } was not found on the official Forge repository. Pick another Forge version.
launch-legacy-modloader-required = Forge { $version } for Minecraft { $game } needs ModLoader, which is not distributed by Forge. Add the ModLoader zip as a jar mod applied before the loader, or pick Forge 3.2.4 or newer.
launch-legacy-fml-library-unavailable = This Forge version needs the file { $file }, which is no longer available from a verified source.
launch-legacy-technic-invalid = This Technic pack has an unknown or damaged layout and cannot be prepared.
launch-legacy-io = Could not read or write { $path } while preparing a legacy version.
launch-legacy-cancelled = Preparing the legacy version was cancelled.
launch-legacy-modloadermp-unavailable = There is no archived ModLoaderMP build for Minecraft { $game }.
launch-legacy-mmc-invalid = This file is not a MultiMC/Prism instance export Hermes can read.
launch-legacy-mmc-folder-invalid = This folder is not a MultiMC/Prism instance Hermes can read.
launch-legacy-mmc-no-instances = No MultiMC/Prism instances were found in { $path }. Pick the launcher's folder (the one with prismlauncher.cfg or multimc.cfg) or its instances folder.
launch-legacy-jarmod-game-mismatch = { $file } was built for Minecraft { $built }, but this instance uses { $game }. It will probably crash; use the build for { $game }.
launch-legacy-jarmod-verified = { $file } matches the archived official ModLoader release for Minecraft { $game }.
launch-legacy-jarmod-unknown-build = { $file } is not a known ModLoader release. It was added, but only use files from a source you trust.
launch-legacy-jarmod-needs-modloader = { $file } needs ModLoader. Add the ModLoader zip for this Minecraft version too.
launch-legacy-jarmod-replaced = { $file } replaced the ModLoader previously added to this instance.
launch-legacy-jarmod-flattened = The classes of { $file } were inside the folder "{ $folder }"; that folder was removed so the mod applies correctly.
launch-legacy-mmc-unsupported-component = The component { $name } ({ $uid }) is not supported by Hermes and was skipped.
launch-legacy-mmc-missing-jar-mod = The jar mod { $file } is listed by the instance but missing from the file; it was skipped.
launch-legacy-mmc-order-guessed = This old MultiMC instance does not record the jar mod order; they are applied in alphabetical order.
launch-legacy-mmc-custom-jar = The instance replaced the Minecraft jar; the replacement is applied as the first jar mod.
launch-legacy-mmc-extra-loader = The instance lists more than one mod loader; { $uid } was skipped.
launch-error-system-java-sandbox = Java { $major } at { $path } could not start inside the sandbox. Copy it into Hermes to use it sandboxed, or let Hermes manage Java for this instance.
launch-action-import-java = Copy Java { $major } into Hermes
