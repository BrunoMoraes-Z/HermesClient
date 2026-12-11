# hermes-platforms: Modrinth, CurseForge, Technic, FTB and modpack files.

platforms-error-title = Content platform error
platforms-provider-disabled-title = Platform unavailable
platforms-manual-download-title = Manual download required
platforms-pack-invalid-title = Invalid modpack

platforms-network-error = Could not reach the content platform. Check your internet connection and try again.
platforms-curseforge-key-missing = CurseForge is unavailable because no API key is configured. Set { $env } or enter a key in Settings.
platforms-provider-disabled = { $platform } is currently unavailable.
platforms-not-found = { $what } was not found on { $platform }.
platforms-invalid-response = { $platform } returned an unexpected response. Try again later.
platforms-invalid-input = The request to the content platform was invalid.
platforms-manual-download = The author of "{ $file }" does not allow launchers to download it. Download it from { $url } and Hermes will pick it up.

platforms-pack-invalid = The modpack file is corrupted or incomplete.
platforms-pack-unsafe-path = The modpack was rejected because it contains an unsafe path: { $path }.
platforms-pack-too-large = The modpack was rejected because it is too large or has too many files.
platforms-pack-unknown-format = This file is not a supported modpack (Modrinth .mrpack or CurseForge zip).
platforms-pack-unsupported = This modpack is not supported: { $what }.
platforms-pack-blocked-domain = The modpack was rejected: "{ $path }" would be downloaded from an untrusted site ({ $url }).
platforms-pack-disk-error = Could not write the modpack files to disk.

platforms-pack-warn-unknown-dependency = Ignored unknown modpack dependency: { $name }.
platforms-pack-warn-multiple-loaders = The modpack declares more than one mod loader; using { $loader }.
platforms-pack-warn-unknown-env = { $path }: unknown client environment "{ $value }"; treated as required.
platforms-pack-warn-untrusted-domain = { $path } will be downloaded from a site outside the trusted list ({ $url }).
platforms-pack-warn-file-not-found = File { $file } of project { $project } was not found on CurseForge and will be skipped.
platforms-pack-warn-file-project-mismatch = File { $file } does not belong to project { $project } and will be skipped.
platforms-pack-warn-world-skipped = The world "{ $name }" included in the modpack is not installed automatically.
platforms-pack-warn-ftb-jarmod = { $name } is a jar mod, which FTB packs installed by Hermes do not support yet; it was skipped.
platforms-pack-warn-manual-downloads = { $count ->
    [one] One file cannot be downloaded automatically and must be downloaded manually.
   *[other] { $count } files cannot be downloaded automatically and must be downloaded manually.
}
