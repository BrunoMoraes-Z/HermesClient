//! Package version → the version number players know.

/// `1.26.7101.0` (package) is game version 1.26.71.1, shown by the game as "26.71"; before the
/// 26.x scheme, `1.21.12101.0` is "1.21.121". The third component packs `patch * 100 + hotfix`.
/// Anything unexpected is returned unchanged.
pub fn display_version(package: &str) -> String {
    let mut parts = package.split('.').map(|p| p.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten(), parts.next().flatten()) {
        (Some(1), Some(minor), Some(build)) if build >= 100 => {
            let patch = build / 100;
            if minor >= 26 { format!("{minor}.{patch}") } else { format!("1.{minor}.{patch}") }
        }
        _ => package.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_versions() {
        assert_eq!(display_version("1.26.7101.0"), "26.71");
        assert_eq!(display_version("1.21.12101.0"), "1.21.121");
        assert_eq!(display_version("1.26.3.0"), "1.26.3.0");
        assert_eq!(display_version("weird"), "weird");
    }
}
