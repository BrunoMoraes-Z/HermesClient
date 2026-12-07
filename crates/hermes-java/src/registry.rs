//! Java candidates from the Windows registry (HKCU/HKLM, 64- and 32-bit views).

use std::path::PathBuf;

use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};

/// Known root keys. Each subkey is an installed version.
const ROOTS: [&str; 14] = [
    r"SOFTWARE\JavaSoft\Java Runtime Environment",
    r"SOFTWARE\JavaSoft\Java Development Kit",
    r"SOFTWARE\JavaSoft\JRE",
    r"SOFTWARE\JavaSoft\JDK",
    r"SOFTWARE\AdoptOpenJDK\JRE",
    r"SOFTWARE\AdoptOpenJDK\JDK",
    r"SOFTWARE\Eclipse Foundation\JDK",
    r"SOFTWARE\Eclipse Adoptium\JRE",
    r"SOFTWARE\Eclipse Adoptium\JDK",
    r"SOFTWARE\Semeru\JRE",
    r"SOFTWARE\Semeru\JDK",
    r"SOFTWARE\Microsoft\JDK",
    r"SOFTWARE\Azul Systems\Zulu",
    r"SOFTWARE\BellSoft\Liberica",
];

/// Values that point at the installation directory.
const VALUES: [&str; 3] = ["JavaHome", "InstallationPath", "Path"];
/// Intermediate subkeys used by MSI installers (Adoptium, Microsoft, Semeru).
const MSI_SUBKEYS: [&str; 2] = [r"hotspot\MSI", r"openj9\MSI"];

/// Lists registered `JAVA_HOME` directories.
pub(crate) fn java_homes() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let hive = RegKey::predef(hive);
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            for root in ROOTS {
                let Ok(root_key) = hive.open_subkey_with_flags(root, KEY_READ | view) else { continue };
                for name in root_key.enum_keys().flatten() {
                    let Ok(sub) = root_key.open_subkey_with_flags(&name, KEY_READ | view) else { continue };
                    if let Some(p) = read_home(&sub) {
                        out.push(p);
                    }
                    for msi in MSI_SUBKEYS {
                        if let Ok(msi_key) = sub.open_subkey_with_flags(msi, KEY_READ | view)
                            && let Some(p) = read_home(&msi_key)
                        {
                            out.push(p);
                        }
                    }
                }
            }
        }
    }
    out
}

fn read_home(key: &RegKey) -> Option<PathBuf> {
    VALUES.iter().find_map(|v| {
        key.get_value::<String, _>(v)
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    })
}
