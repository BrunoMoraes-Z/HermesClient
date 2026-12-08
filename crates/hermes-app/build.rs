//! Embeds every Fluent resource of the workspace.
//!
//! Scans `crates/*/locales/<locale>/*.ftl` (siblings of this crate) and generates
//! `$OUT_DIR/ftl_resources.rs` with one `include_str!` per file, so the binary carries the strings of
//! every crate (the app and the domain crates that emit `hermes_core::Message`).
//!
//! A crate that adds a `locales/` folder for the first time needs a rebuild trigger (e.g. touch this
//! file); after that, edits to its `.ftl` files are tracked automatically.
//!
//! On Windows targets it also embeds the app icon and version info (see `embed_windows_resources`).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let crates_dir = manifest.parent().expect("crates dir").to_path_buf();
    println!("cargo:rerun-if-changed=build.rs");
    embed_windows_resources(&manifest);

    let mut entries: Vec<(String, String, PathBuf)> = Vec::new();
    let mut crate_dirs: Vec<PathBuf> = read_dirs(&crates_dir);
    crate_dirs.sort();
    for crate_dir in crate_dirs {
        let locales = crate_dir.join("locales");
        if !locales.is_dir() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", locales.display());
        let crate_name = crate_dir.file_name().unwrap_or_default().to_string_lossy().to_string();
        let mut locale_dirs = read_dirs(&locales);
        locale_dirs.sort();
        for locale_dir in locale_dirs {
            let locale = locale_dir.file_name().unwrap_or_default().to_string_lossy().to_string();
            let mut files: Vec<PathBuf> = std::fs::read_dir(&locale_dir)
                .map(|rd| {
                    rd.filter_map(Result::ok)
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|x| x == "ftl"))
                        .collect()
                })
                .unwrap_or_default();
            files.sort();
            for f in files {
                println!("cargo:rerun-if-changed={}", f.display());
                let name = format!("{crate_name}/{}", f.file_name().unwrap_or_default().to_string_lossy());
                entries.push((locale.clone(), name, f));
            }
        }
    }

    let mut out = String::from(
        "/// `(locale, source name, contents)` of every Fluent file in the workspace.\n\
         pub static FTL_RESOURCES: &[(&str, &str, &str)] = &[\n",
    );
    for (locale, name, path) in &entries {
        let _ = writeln!(out, "    ({locale:?}, {name:?}, include_str!({:?})),", path.display().to_string());
    }
    out.push_str("];\n");
    let dest = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("ftl_resources.rs");
    std::fs::write(dest, out).expect("write ftl_resources.rs");
}

fn read_dirs(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default()
}

/// Windows targets: embeds the app icon (`assets/branding/hermes.ico`) and version info in the
/// executable. Needs the Windows SDK resource compiler (`rc.exe`; MSVC toolchains) or `windres`.
/// A missing compiler only warns, unless `HERMES_REQUIRE_RESOURCES=1` (release builds in CI).
fn embed_windows_resources(manifest: &Path) {
    println!("cargo:rerun-if-env-changed=HERMES_REQUIRE_RESOURCES");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = manifest.join("../../assets/branding/hermes.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let mut res = winresource::WindowsResource::new();
    res.set_icon(&icon.to_string_lossy())
        .set("ProductName", "Hermes Client")
        .set("FileDescription", "Hermes Client")
        .set("CompanyName", "Hermes Client contributors")
        .set("LegalCopyright", "Apache-2.0")
        .set("OriginalFilename", "hermes.exe")
        .set("InternalName", "hermes");
    if let Err(e) = res.compile() {
        if std::env::var("HERMES_REQUIRE_RESOURCES").is_ok_and(|v| v == "1") {
            panic!("could not embed the Windows resources: {e}");
        }
        println!("cargo:warning=could not embed the Windows icon/version resources: {e}");
    }
}
