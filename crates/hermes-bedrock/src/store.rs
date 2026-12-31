//! Asking the Microsoft Store whether the game has an update, through the Store's command line
//! (`store.exe`, not present on every PC). This module builds the command and reads its JSON
//! Lines output; the caller runs it. The check never installs anything.

use std::path::PathBuf;

use serde_json::Value;

use crate::link::PACKAGE_FAMILY;

/// The status the Store reports for a pending update.
const UPDATE_AVAILABLE: &str = "StoreUpdateAvailable";

/// Arguments of the check.
pub const CHECK_ARGS: [&str; 6] = ["update", PACKAGE_FAMILY, "--apply", "false", "--format", "jsonl"];

/// The Store CLI of the current user. An absolute path, so nothing else on `PATH` can stand in.
pub fn cli_path() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    local.is_absolute().then(|| local.join("Microsoft").join("WindowsApps").join("store.exe"))
}

/// What the output of the check says about the game (`AlreadyUpToDate`, ...). `None` when it says
/// nothing: an error, or output that cannot be read.
pub fn status(output: &str) -> Option<String> {
    output.lines().filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok()).find_map(|line| {
        let data = &line["data"];
        (data["packageId"].as_str() == Some(PACKAGE_FAMILY)).then(|| data["status"].as_str().map(str::to_owned))?
    })
}

/// The output of the check says the game has an update. Anything else (up to date, inconclusive,
/// an error) is `false`: the check never stands in the way of playing.
pub fn has_update(output: &str) -> bool {
    status(output).as_deref() == Some(UPDATE_AVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(package: &str, status: &str) -> String {
        format!(
            r#"{{"schemaVersion":1,"command":"update","type":"result","data":{{"storeId":"9NBLGGH2JHXJ","packageId":"{package}","displayName":"Minecraft for Windows","status":"{status}"}}}}"#
        )
    }

    #[test]
    fn only_a_pending_update_of_the_game_counts() {
        let done = r#"{"type":"completed","data":{"status":"succeeded","count":1}}"#;
        let pending = format!("{}\r\n{done}\r\n", result(PACKAGE_FAMILY, "StoreUpdateAvailable"));
        assert!(has_update(&pending));
        for status in ["AlreadyUpToDate", "UpdateCheckInconclusive", "Failed", "Skipped", "Other"] {
            assert!(!has_update(&result(PACKAGE_FAMILY, status)), "{status}");
        }
        assert!(!has_update(&result("Another.App_1", "StoreUpdateAvailable")));
    }

    #[test]
    fn errors_and_noise_are_no_update() {
        let error = r#"{"type":"error","data":{"code":"command_failed","message":"Could not find installed product metadata."}}"#;
        assert!(!has_update(error));
        assert!(!has_update("Checking updates...\nnot json {"));
        assert!(!has_update(""));
    }
}
