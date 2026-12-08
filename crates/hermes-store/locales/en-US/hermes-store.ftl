# hermes-store: local files, settings, secrets and content store.

store-io-error = Could not read or write { $path }. Check that the disk has free space and that the file is not in use.
store-invalid-file = The file { $path } is damaged or has invalid contents.
store-no-data-dir = Could not find a folder to store Hermes data.
store-file-too-new = { $path } was saved by a newer version of Hermes. It was opened read-only; update Hermes to edit it.
store-migration-failed = Could not upgrade a settings file to the current format.
store-secret-keyring-unavailable = The system credential store is unavailable, so your sign-in could not be saved or read.
store-secret-vault-lost = Saved sign-ins could not be unlocked. Please sign in to your accounts again.
store-secret-internal = An internal error occurred while accessing saved credentials.
store-cas-integrity = A stored file failed its integrity check. It will be downloaded again.
store-cas-missing = A stored file is missing. It will be downloaded again.
store-move-same-location = Your data is already in that folder.
store-move-nested = Choose a folder outside the current data folders ({ $path } is inside them, or contains them).
store-move-not-empty = The folder { $path } is not empty. Choose an empty folder.
store-move-not-writable = Hermes cannot write to { $path }. Choose a folder you have permission to change.
store-move-cancelled = The move was cancelled. Your data was left where it was.
