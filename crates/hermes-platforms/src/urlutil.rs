use url::Url;

use crate::{PlatformError, Result};

/// Builds `base` + segments (each segment is percent-encoded; `/` and `..` cannot escape the path).
pub(crate) fn build_url(base: &str, segments: &[&str], query: &[(&str, String)]) -> Result<String> {
    let mut url = Url::parse(base).map_err(|e| PlatformError::InvalidInput(format!("invalid base URL {base}: {e}")))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|_| PlatformError::InvalidInput(format!("base URL cannot have a path: {base}")))?;
        path.pop_if_empty();
        for s in segments {
            if s.is_empty() || *s == "." || *s == ".." {
                return Err(PlatformError::InvalidInput(format!("invalid URL segment: {s:?}")));
            }
            path.push(s);
        }
    }
    if !query.is_empty() {
        let mut q = url.query_pairs_mut();
        for (k, v) in query {
            q.append_pair(k, v);
        }
    }
    Ok(url.into())
}

/// Serializes strings as a JSON array (Modrinth query parameter format).
pub(crate) fn json_array<S: AsRef<str>>(items: &[S]) -> String {
    let v: Vec<&str> = items.iter().map(AsRef::as_ref).collect();
    serde_json::to_string(&v).unwrap_or_else(|_| "[]".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_are_encoded() {
        let u = build_url("https://api.example.com/v2", &["project", "a/b?c"], &[("x", "[\"1\"]".into())]).unwrap();
        assert_eq!(u, "https://api.example.com/v2/project/a%2Fb%3Fc?x=%5B%221%22%5D");
        let u = build_url("https://solder.example.com/api/", &["modpack", "tekkit"], &[]).unwrap();
        assert_eq!(u, "https://solder.example.com/api/modpack/tekkit");
        assert!(build_url("https://x.com", &[".."], &[]).is_err());
    }
}
