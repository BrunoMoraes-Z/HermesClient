//! Placeholder substitution (`${auth_player_name}`, `${classpath}`...) and
//! argument helpers. Pure code (docs/01 §6.10).

use std::collections::BTreeMap;

use hermes_core::{Arg, SecretString};

/// Values for `${name}` placeholders. Secret values turn the whole argument
/// into [`Arg::Secret`].
#[derive(Debug, Clone, Default)]
pub struct Substitutions {
    values: BTreeMap<String, Value>,
}

#[derive(Debug, Clone)]
enum Value {
    Plain(String),
    Secret(SecretString),
}

impl Substitutions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, name: &str, value: impl Into<String>) -> &mut Self {
        self.values.insert(name.to_owned(), Value::Plain(value.into()));
        self
    }

    pub fn set_secret(&mut self, name: &str, value: SecretString) -> &mut Self {
        self.values.insert(name.to_owned(), Value::Secret(value));
        self
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        match self.values.get(name)? {
            Value::Plain(s) => Some(s),
            Value::Secret(s) => Some(s.expose()),
        }
    }

    /// Substitutes every `${name}` in `raw`. Unknown placeholders are kept
    /// literally and their names pushed to `unknown`.
    pub fn apply(&self, raw: &str, unknown: &mut Vec<String>) -> Arg {
        let mut out = String::with_capacity(raw.len());
        let mut secret = false;
        let mut rest = raw;
        while let Some(start) = rest.find("${") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let Some(end) = after.find('}') else {
                out.push_str(&rest[start..]);
                rest = "";
                break;
            };
            let name = &after[..end];
            match self.values.get(name) {
                Some(Value::Plain(v)) => out.push_str(v),
                Some(Value::Secret(v)) => {
                    secret = true;
                    out.push_str(v.expose());
                }
                None => {
                    if !unknown.iter().any(|u| u == name) {
                        unknown.push(name.to_owned());
                    }
                    out.push_str(&rest[start..start + 3 + end]);
                }
            }
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        if secret { Arg::Secret(SecretString::new(out)) } else { Arg::Plain(out) }
    }

    pub fn apply_all<'a>(&self, raw: impl IntoIterator<Item = &'a String>, unknown: &mut Vec<String>) -> Vec<Arg> {
        raw.into_iter().map(|a| self.apply(a, unknown)).collect()
    }
}

/// Removes `--option value` pairs whose value ended up empty (e.g. `--xuid ""`
/// or `--clientId ""` for offline accounts) so the game does not see bogus
/// options.
pub fn drop_empty_options(args: Vec<Arg>) -> Vec<Arg> {
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.next() {
        let is_option = a.expose().starts_with("--");
        if is_option && it.peek().is_some_and(|next| next.expose().is_empty()) {
            it.next();
            continue;
        }
        out.push(a);
    }
    out
}

/// Position of a `-cp`/`-classpath`/`--class-path` option followed by a value.
pub fn classpath_option_index(args: &[String]) -> Option<usize> {
    args.iter()
        .position(|a| matches!(a.as_str(), "-cp" | "-classpath" | "--class-path"))
        .filter(|i| *i + 1 < args.len())
}

/// Contents of a JVM `@argfile` carrying the classpath (Java 9+). Inside
/// quotes `\` is an escape character, so backslashes and quotes are escaped.
pub fn classpath_argfile(classpath: &str) -> String {
    let mut s = String::with_capacity(classpath.len() + 16);
    s.push_str("-cp\n\"");
    for c in classpath.chars() {
        match c {
            '\\' => s.push_str("\\\\"),
            '"' => s.push_str("\\\""),
            _ => s.push(c),
        }
    }
    s.push_str("\"\n");
    s
}

/// `host[:port]` → (host, port). IPv6 literals in brackets are supported.
pub fn split_server(addr: &str) -> (String, Option<u16>) {
    let addr = addr.trim();
    if let Some(rest) = addr.strip_prefix('[')
        && let Some((host, tail)) = rest.split_once(']')
    {
        let port = tail.strip_prefix(':').and_then(|p| p.parse().ok());
        return (host.to_owned(), port);
    }
    match addr.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => match p.parse() {
            Ok(port) => (h.to_owned(), Some(port)),
            Err(_) => (addr.to_owned(), None),
        },
        _ => (addr.to_owned(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subs() -> Substitutions {
        let mut s = Substitutions::new();
        s.set("auth_player_name", "Steve")
            .set("natives_directory", r"Z:\instances\a\natives")
            .set("clientid", "")
            .set_secret("auth_access_token", SecretString::new("tok-123"));
        s
    }

    #[test]
    fn substitutes_plain_and_secret() {
        let s = subs();
        let mut unknown = Vec::new();
        assert_eq!(s.apply("--username", &mut unknown), Arg::plain("--username"));
        assert_eq!(s.apply("${auth_player_name}", &mut unknown), Arg::plain("Steve"));
        assert_eq!(
            s.apply("-Djava.library.path=${natives_directory}/java", &mut unknown),
            Arg::plain(r"-Djava.library.path=Z:\instances\a\natives/java")
        );
        let tok = s.apply("token:${auth_access_token}:x", &mut unknown);
        assert!(matches!(tok, Arg::Secret(_)));
        assert_eq!(tok.expose(), "token:tok-123:x");
        assert_eq!(tok.display(), SecretString::MASK);
        assert!(unknown.is_empty());
    }

    #[test]
    fn unknown_placeholders_are_kept_and_reported_once() {
        let s = subs();
        let mut unknown = Vec::new();
        assert_eq!(s.apply("${foo}-${foo}-${auth_player_name}", &mut unknown), Arg::plain("${foo}-${foo}-Steve"));
        assert_eq!(unknown, vec!["foo".to_owned()]);
        assert_eq!(s.apply("${unterminated", &mut unknown), Arg::plain("${unterminated"));
    }

    #[test]
    fn drops_options_with_empty_values() {
        let s = subs();
        let raw: Vec<String> = ["--clientId", "${clientid}", "--username", "${auth_player_name}", "--demo"]
            .iter()
            .map(|x| x.to_string())
            .collect();
        let args = drop_empty_options(s.apply_all(&raw, &mut Vec::new()));
        let v: Vec<&str> = args.iter().map(Arg::expose).collect();
        assert_eq!(v, ["--username", "Steve", "--demo"]);
    }

    #[test]
    fn argfile_escapes_backslashes() {
        assert_eq!(classpath_argfile(r"Z:\a b\x.jar;Z:\y.jar"), "-cp\n\"Z:\\\\a b\\\\x.jar;Z:\\\\y.jar\"\n");
        let args: Vec<String> = ["-Dx=1", "-cp", "${classpath}"].iter().map(|s| s.to_string()).collect();
        assert_eq!(classpath_option_index(&args), Some(1));
        assert_eq!(classpath_option_index(&args[..2]), None);
    }

    #[test]
    fn server_addresses() {
        assert_eq!(split_server("mc.example.org"), ("mc.example.org".into(), None));
        assert_eq!(split_server("mc.example.org:25570"), ("mc.example.org".into(), Some(25570)));
        assert_eq!(split_server("[::1]:25565"), ("::1".into(), Some(25565)));
        assert_eq!(split_server("::1"), ("::1".into(), None));
    }
}
