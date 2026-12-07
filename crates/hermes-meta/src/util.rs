//! Internal helpers: hashing, path validation and URL encoding.

use sha1::Digest;

pub(crate) fn sha1_hex(bytes: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(bytes))
}

pub(crate) fn is_sha1_hex(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A single path component that is safe to use as a file/directory name
/// (version ids such as `1.14 Pre-Release 1`, `26.4-rc-2`, `0.16.10`, `b1.7.3`).
pub(crate) fn is_safe_component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && !s.starts_with('.')
        && !s.ends_with(' ')
        && !s.ends_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | ' '))
}

/// Relative path with `/` separators: no `..`, no root, no `\` and no `:`.
pub(crate) fn is_safe_relative_path(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 1024
        && !s.starts_with('/')
        && !s.contains('\\')
        && !s.contains(':')
        && !s.contains('\0')
        && s.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

/// Percent-encodes a URL path segment (RFC 3986: keeps only unreserved characters).
pub(crate) fn encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'+') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn ensure_trailing_slash(base: &str) -> String {
    if base.ends_with('/') {
        base.to_owned()
    } else {
        format!("{base}/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components() {
        assert!(is_safe_component("1.14 Pre-Release 1"));
        assert!(is_safe_component("26.4-rc-2"));
        assert!(is_safe_component("0.25.0+build.1"));
        assert!(!is_safe_component(".."));
        assert!(!is_safe_component("a/b"));
        assert!(!is_safe_component("a\\b"));
        assert!(!is_safe_component("C:"));
    }

    #[test]
    fn relative_paths() {
        assert!(is_safe_relative_path(
            "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar"
        ));
        assert!(!is_safe_relative_path("../x.jar"));
        assert!(!is_safe_relative_path("/abs.jar"));
        assert!(!is_safe_relative_path("a//b"));
        assert!(!is_safe_relative_path("C:/x"));
    }

    #[test]
    fn encode() {
        assert_eq!(
            encode_path_segment("1.14 Pre-Release 1"),
            "1.14%20Pre-Release%201"
        );
        assert_eq!(encode_path_segment("0.16.10"), "0.16.10");
    }
}
