# hermes-instance — English (United States)

## Errors
instance-error-not-found = Instance not found: { $id }
instance-error-running = The instance is running. Close the game to edit it.
instance-error-in-use = "{ $file }" is in use, probably by the running game. Close the game and try again.
instance-error-duplicate-name = An instance named "{ $name }" already exists.
instance-error-name-empty = The name cannot be empty.
instance-error-name-too-long = The name can have at most { $max } characters.
instance-error-name-control-chars = The name contains invalid characters.
instance-error-schema-too-new = This instance was saved by a newer version of Hermes (format { $found }, supported { $supported }). It is opened read-only.
instance-error-invalid-config = The instance configuration file is damaged.
instance-error-group-not-found = Group not found: { $group }
instance-error-duplicate-group-name = A group named "{ $name }" already exists.
instance-error-group-name-too-long = The group name can have at most { $max } characters.
instance-error-enable-conflict = Both "{ $file }" and a disabled copy exist. Remove one of them first.
instance-error-options-without-version = Keybinds will be applied after the first launch of this instance.
instance-error-image-rejected = This image can't be used. Use a PNG, JPEG, WebP or GIF up to 4 MB and 4096×4096 pixels.
instance-error-timeout = The server did not respond in time.
instance-error-ping = Could not reach the server.
instance-error-internal = Unexpected error: { $detail }

## Keybind categories
instance-key-category-movement = Movement
instance-key-category-gameplay = Gameplay
instance-key-category-inventory = Inventory
instance-key-category-multiplayer = Multiplayer
instance-key-category-interface = Interface
instance-key-category-creative = Creative
instance-key-category-misc = Miscellaneous

## Resource pack scanner
instance-scan-path-traversal = "{ $entry }" tries to write outside the pack folder.
instance-scan-executable = "{ $entry }" looks like a program or native library.
instance-scan-font = The pack contains a TrueType/OpenType font ("{ $entry }").
instance-scan-anomalous-font = The font "{ $entry }" is malformed or unusually large.
instance-scan-ttf-provider = "{ $entry }" loads a TrueType font.
instance-scan-core-shader = The pack replaces core shaders ("{ $entry }").
instance-scan-oversized-entry = "{ $entry }" is unusually large ({ $size } bytes).
instance-scan-zip-bomb = The pack expands to a suspicious size ({ $total } bytes).
instance-scan-too-many-entries = The pack has too many files ({ $count }).
instance-scan-unreadable = The pack could not be read.
