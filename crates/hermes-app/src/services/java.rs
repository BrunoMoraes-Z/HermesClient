//! Java helpers for the instance screens (detection through `hermes-java`).

/// Java major the game version most likely needs, without the version JSON (header chip,
/// recommendations). The launcher uses `javaVersion.majorVersion` from the version JSON.
pub fn guess_java_major(game_version: &str) -> u32 {
    let mut parts = game_version.split(['.', '-', ' ']);
    let first = parts.next().unwrap_or("");
    let second = parts.next().and_then(|p| p.parse::<u32>().ok());
    let third = parts.next().and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
    match (first, second) {
        ("1", Some(minor)) if minor >= 21 => 21,
        ("1", Some(20)) if third >= 5 => 21,
        ("1", Some(minor)) if minor >= 18 => 17,
        ("1", Some(17)) => 16,
        ("1", Some(_)) => 8,
        // New year-based versions (26.x) and snapshots: newest LTS.
        (y, _) if y.parse::<u32>().is_ok_and(|y| y >= 26) => 25,
        _ => 8,
    }
}

/// Detected Javas for mock mode (screenshots).
pub fn mock_installs() -> Vec<hermes_java::JavaInstall> {
    use hermes_java::{Arch, JavaInstall, JavaSource, VmKind};
    let j = |home: &str, major: u32, version: &str, vendor: &str, source: JavaSource| JavaInstall {
        path: std::path::PathBuf::from(format!("{home}\\bin\\javaw.exe")),
        home: std::path::PathBuf::from(home),
        major,
        version: version.into(),
        vendor: vendor.into(),
        arch: Arch::X64,
        vm: VmKind::default(),
        source,
        other_sources: Vec::new(),
    };
    vec![
        j("C:\\HermesClient\\java\\temurin-21", 21, "21.0.5", "Eclipse Adoptium", JavaSource::Managed),
        j("C:\\Program Files\\Zulu\\zulu-17", 17, "17.0.13", "Azul Systems, Inc.", JavaSource::Registry),
        j("C:\\Program Files\\Microsoft\\jdk-21.0.4", 21, "21.0.4", "Microsoft", JavaSource::Path),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_major() {
        assert_eq!(guess_java_major("1.21.1"), 21);
        assert_eq!(guess_java_major("1.20.6"), 21);
        assert_eq!(guess_java_major("1.20.1"), 17);
        assert_eq!(guess_java_major("1.17.1"), 16);
        assert_eq!(guess_java_major("1.12.2"), 8);
        assert_eq!(guess_java_major("b1.7.3"), 8);
        assert_eq!(guess_java_major("26.3"), 25);
    }
}
