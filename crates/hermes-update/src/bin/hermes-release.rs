//! `hermes-release`: maintainer tool for signed releases (see `docs/06-release.md`).
//!
//! ```text
//! hermes-release keygen   --out-dir <dir> [--allow-in-repo]
//! hermes-release manifest --version <semver> --channel <stable|prerelease> --base-url <url>
//!                         --asset <platform>:<installer|portable>:<file> [--asset ...]
//!                         [--notes-file <file>] [--notes-url <url>] [--expires-days <n>] --out <file>
//! hermes-release sign     (--key-env <VAR> | --key-file <file>) --in <file> [--out <file.minisig>]
//!                         [--expect-pubkey <file.pub>]
//! hermes-release verify   --pubkey <file.pub> --in <file> [--sig <file.minisig>]
//! ```
//!
//! Keys and signatures use the minisign format, so `minisign -V -p <pub> -m latest.json` also
//! verifies them. The secret key is never printed.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};

use hermes_core::UpdateChannel;
use hermes_update::{
    Asset, MANIFEST_SCHEMA, Manifest, PlatformAssets, PublicKey, SecretKey, SignatureBox,
};
use sha2::Digest as _;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

type Res<T = ()> = Result<T, Box<dyn Error>>;

struct Args {
    flags: Vec<(String, String)>,
    switches: Vec<String>,
}

impl Args {
    fn parse(raw: &[String]) -> Res<Self> {
        let mut flags = Vec::new();
        let mut switches = Vec::new();
        let mut it = raw.iter().peekable();
        while let Some(a) = it.next() {
            let Some(name) = a.strip_prefix("--") else {
                return Err(format!("unexpected argument {a}").into());
            };
            match it.peek() {
                Some(v) if !v.starts_with("--") => {
                    flags.push((name.to_owned(), (*v).clone()));
                    it.next();
                }
                _ => switches.push(name.to_owned()),
            }
        }
        Ok(Self { flags, switches })
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.flags
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn all(&self, name: &str) -> Vec<&str> {
        self.flags
            .iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    fn req(&self, name: &str) -> Res<&str> {
        self.get(name)
            .ok_or_else(|| format!("missing --{name}").into())
    }

    fn has(&self, name: &str) -> bool {
        self.switches.iter().any(|s| s == name)
    }
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let result = match raw.split_first() {
        Some((cmd, rest)) => Args::parse(rest).and_then(|a| match cmd.as_str() {
            "keygen" => keygen(&a),
            "manifest" => manifest(&a),
            "sign" => sign(&a),
            "verify" => verify(&a),
            other => Err(format!("unknown command {other}").into()),
        }),
        None => Err("usage: hermes-release <keygen|manifest|sign|verify> [options] (see docs/06-release.md)".into()),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

/// `true` when `dir` (or a parent) is a git work tree.
fn inside_git_repo(dir: &Path) -> bool {
    let abs = std::path::absolute(dir).unwrap_or_else(|_| dir.to_owned());
    abs.ancestors().any(|p| p.join(".git").exists())
}

fn keygen(a: &Args) -> Res {
    let dir = PathBuf::from(a.req("out-dir")?);
    std::fs::create_dir_all(&dir)?;
    if inside_git_repo(&dir) && !a.has("allow-in-repo") {
        return Err(format!(
            "{} is inside a git repository; generate the secret key somewhere else (or pass --allow-in-repo)",
            dir.display()
        )
        .into());
    }
    let sk_path = dir.join("hermes-update.key");
    let pk_path = dir.join("hermes-update.pub");
    if sk_path.exists() || pk_path.exists() {
        return Err(format!(
            "{} already contains a key; refusing to overwrite it",
            dir.display()
        )
        .into());
    }
    let sk = SecretKey::generate()?;
    std::fs::write(&sk_path, sk.to_file_string())?;
    std::fs::write(&pk_path, sk.public_key().to_file_string())?;
    println!(
        "secret key: {} (store it in the HERMES_UPDATE_SIGNING_KEY secret; never commit it)",
        sk_path.display()
    );
    println!(
        "public key: {} (copy it to crates/hermes-update/keys/release.pub)",
        pk_path.display()
    );
    println!("key id:     {}", sk.public_key().key_id());
    Ok(())
}

fn sha256_file(path: &Path) -> Res<(u64, String)> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut h = sha2::Sha256::new();
    let n = std::io::copy(&mut f, &mut h)?;
    Ok((n, hex::encode(h.finalize())))
}

fn manifest(a: &Args) -> Res {
    let version = a.req("version")?.trim_start_matches('v').to_owned();
    let parsed = semver::Version::parse(&version)?;
    let channel = match a.req("channel")? {
        "stable" => UpdateChannel::Stable,
        "prerelease" => UpdateChannel::Prerelease,
        other => return Err(format!("unknown channel {other}").into()),
    };
    if (channel == UpdateChannel::Stable) != parsed.pre.is_empty() {
        return Err("pre-release versions must use --channel prerelease and stable versions --channel stable".into());
    }
    let base = a.req("base-url")?.trim_end_matches('/').to_owned();
    let mut platforms: BTreeMap<String, PlatformAssets> = BTreeMap::new();
    for spec in a.all("asset") {
        let mut parts = spec.splitn(3, ':');
        let (Some(platform), Some(kind), Some(file)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err(format!(
                "--asset expects <platform>:<installer|portable>:<file>, got {spec}"
            )
            .into());
        };
        let path = Path::new(file);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("asset file name")?;
        let (size, sha256) = sha256_file(path)?;
        let asset = Asset {
            url: format!("{base}/{name}"),
            size,
            sha256,
        };
        let entry = platforms.entry(platform.to_owned()).or_default();
        match kind {
            "installer" => entry.installer = Some(asset),
            "portable" => entry.portable = Some(asset),
            other => return Err(format!("unknown asset kind {other}").into()),
        }
    }
    if platforms.is_empty() {
        return Err("at least one --asset is required".into());
    }
    let notes = match a.get("notes-file") {
        Some(f) => std::fs::read_to_string(f)?,
        None => String::new(),
    };
    let now = OffsetDateTime::now_utc().replace_nanosecond(0)?;
    let expires = match a.get("expires-days") {
        Some(d) => Some((now + time::Duration::days(d.parse()?)).format(&Rfc3339)?),
        None => None,
    };
    let m = Manifest {
        schema: MANIFEST_SCHEMA,
        version,
        channel,
        pub_date: Some(now.format(&Rfc3339)?),
        expires,
        notes,
        notes_url: a.get("notes-url").map(str::to_owned),
        platforms,
    };
    let out = a.req("out")?;
    std::fs::write(out, serde_json::to_vec_pretty(&m)?)?;
    println!("wrote {out}");
    Ok(())
}

fn load_secret(a: &Args) -> Res<SecretKey> {
    let text = if let Some(var) = a.get("key-env") {
        std::env::var(var).map_err(|_| format!("environment variable {var} is not set"))?
    } else {
        std::fs::read_to_string(a.req("key-file")?)?
    };
    Ok(SecretKey::parse(&text)?)
}

fn sign(a: &Args) -> Res {
    let sk = load_secret(a)?;
    if let Some(expected) = a.get("expect-pubkey") {
        let expected = PublicKey::parse(&std::fs::read_to_string(expected)?).map_err(|_| {
            format!("{expected} does not contain a public key (configure it first)")
        })?;
        if expected != sk.public_key() {
            return Err("the signing key does not match the expected public key".into());
        }
    }
    let input = a.req("in")?;
    let data = std::fs::read(input)?;
    let file_name = Path::new(input)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let ts = OffsetDateTime::now_utc().unix_timestamp();
    let sig = sk.sign(&data, &format!("timestamp:{ts}\tfile:{file_name}\thashed"));
    sk.public_key().verify(&data, &sig)?;
    let out = a
        .get("out")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{input}.minisig"));
    std::fs::write(&out, sig.to_file_string())?;
    println!("wrote {out} (key id {})", sk.public_key().key_id());
    Ok(())
}

fn verify(a: &Args) -> Res {
    let pk = PublicKey::parse(&std::fs::read_to_string(a.req("pubkey")?)?)?;
    let input = a.req("in")?;
    let sig_path = a
        .get("sig")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{input}.minisig"));
    let sig = SignatureBox::parse(&std::fs::read_to_string(&sig_path)?)?;
    pk.verify(&std::fs::read(input)?, &sig)?;
    println!(
        "signature OK (key id {}); trusted comment: {}",
        pk.key_id(),
        sig.trusted_comment()
    );
    Ok(())
}
