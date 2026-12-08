//! Pure parts (no OS calls): plan validation, Windows command line and
//! environment block construction, AppContainer profile name. Kept here so
//! they are testable on any platform.

use std::collections::BTreeMap;

use hermes_core::InstanceId;
use hermes_core::launch::{Arg, LaunchPlan};

use crate::SandboxError;

/// `CreateProcessW` `lpCommandLine` limit (including the trailing NUL).
#[cfg_attr(not(windows), allow(dead_code))]
pub const MAX_COMMAND_LINE: usize = 32_767;

/// Maximum AppContainer profile name length.
const MAX_APPCONTAINER_NAME: usize = 64;
const APPCONTAINER_PREFIX: &str = "HermesClient.";

// PROCESS_CREATION_MITIGATION_POLICY_* bits (winbase.h). Each policy uses a
// 4-bit field; value 1 in the field means ALWAYS_ON, value 2 ALWAYS_OFF.
const FORCE_RELOCATE_IMAGES_ALWAYS_ON: u64 = 0x1 << 8;
const HEAP_TERMINATE_ALWAYS_ON: u64 = 0x1 << 12;
const BOTTOM_UP_ASLR_ALWAYS_ON: u64 = 0x1 << 16;
const HIGH_ENTROPY_ASLR_ALWAYS_ON: u64 = 0x1 << 20;
/// Strict handle checks are explicitly **off** (not merely omitted, so an AppContainer default
/// cannot turn them on). With them, any use of an invalid handle raises a non-continuable
/// `STATUS_INVALID_HANDLE` (0xC0000008) and kills the game. GPU drivers and native
/// window/audio/input libraries do close or reuse stale handles on some code paths: LWJGL 2
/// (Minecraft ≤ 1.12.2) died in ~1 of 3 launches during `Display.create` (the same 0xC0000008 was
/// reported for a 1.21.1 pack with the Controlify mod/SDL natives), while the same launches without
/// this policy never failed (`docs/02-sandbox.md` §2.1.6). The policy only hardens handle-reuse exploits; the
/// AppContainer boundary is unaffected.
const STRICT_HANDLE_CHECKS_ALWAYS_OFF: u64 = 0x2 << 24;
const EXTENSION_POINT_DISABLE_ALWAYS_ON: u64 = 0x1 << 32;
const IMAGE_LOAD_NO_REMOTE_ALWAYS_ON: u64 = 0x1 << 52;
const IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON: u64 = 0x1 << 56;

/// JVM-safe mitigations applied to every sandboxed launch (docs §2.1.6).
/// DEP/SEHOP are left out: DEP is always on for x64 and SEHOP only applies to x86.
pub const BASE_MITIGATIONS: u64 = FORCE_RELOCATE_IMAGES_ALWAYS_ON
    | HEAP_TERMINATE_ALWAYS_ON
    | BOTTOM_UP_ASLR_ALWAYS_ON
    | HIGH_ENTROPY_ASLR_ALWAYS_ON
    | STRICT_HANDLE_CHECKS_ALWAYS_OFF
    | EXTENSION_POINT_DISABLE_ALWAYS_ON
    | IMAGE_LOAD_NO_REMOTE_ALWAYS_ON;

/// Refuses to map images (DLLs/EXEs) carrying the **Low** mandatory label, i.e.
/// every file the AppContainer process wrote itself. On in the `Strict` profile
/// only: it also breaks mods that extract natives at runtime.
pub const NO_LOW_LABEL_IMAGES: u64 = IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON;

/// Mitigation bits for a launch.
pub fn mitigations(block_low_label_images: bool) -> u64 {
    if block_low_label_images { BASE_MITIGATIONS | NO_LOW_LABEL_IMAGES } else { BASE_MITIGATIONS }
}

/// AppContainer profile name for an instance: `HermesClient.<instance-id>`.
///
/// If longer than 64 characters (ids may be up to 64), truncates and appends a
/// stable FNV-1a hash of the full id to keep names unique (O-5).
pub fn appcontainer_name(instance: &InstanceId) -> String {
    let id = instance.as_str();
    let full = format!("{APPCONTAINER_PREFIX}{id}");
    if full.len() <= MAX_APPCONTAINER_NAME {
        return full;
    }
    let hash = fnv1a64(id.as_bytes());
    let suffix = format!("-{hash:016x}");
    let keep = MAX_APPCONTAINER_NAME - APPCONTAINER_PREFIX.len() - suffix.len();
    // InstanceId is ASCII (validated by `InstanceId::parse`/`from_name`).
    let head: String = id.chars().take(keep).collect();
    format!("{APPCONTAINER_PREFIX}{head}{suffix}")
}

pub(crate) fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub fn validate_plan(plan: &LaunchPlan) -> Result<(), SandboxError> {
    if !plan.java.is_absolute() {
        return Err(SandboxError::InvalidPlan("java path must be absolute".into()));
    }
    if !plan.cwd.is_absolute() {
        return Err(SandboxError::InvalidPlan("working directory must be absolute".into()));
    }
    for p in plan.fs.read_only.iter().chain(&plan.fs.read_write) {
        if !p.is_absolute() {
            return Err(SandboxError::InvalidPlan(format!("filesystem grant with relative path: {}", p.display())));
        }
    }
    if plan.main_class.is_empty() || plan.main_class.contains('\0') {
        return Err(SandboxError::InvalidPlan("empty or invalid main class".into()));
    }
    for a in plan.jvm_args.iter().chain(&plan.game_args) {
        if a.expose().contains('\0') {
            // Never include the value: it may be a secret.
            return Err(SandboxError::InvalidPlan(format!("argument contains NUL: {}", a.display())));
        }
    }
    validate_env(&plan.env)?;
    Ok(())
}

fn validate_env(env: &BTreeMap<String, String>) -> Result<(), SandboxError> {
    let mut seen = std::collections::HashSet::new();
    for (k, v) in env {
        if k.is_empty() || k.contains('=') || k.contains('\0') {
            return Err(SandboxError::InvalidPlan(format!("invalid environment variable name: {k:?}")));
        }
        if v.contains('\0') {
            return Err(SandboxError::InvalidPlan(format!("value of variable {k} contains NUL")));
        }
        // Variable names are case-insensitive on Windows.
        if cfg!(windows) && !seen.insert(k.to_uppercase()) {
            return Err(SandboxError::InvalidPlan(format!("duplicate environment variable (case-insensitive): {k}")));
        }
    }
    Ok(())
}

/// All arguments after the executable, in `jvm_args main_class game_args` order.
pub fn argv(plan: &LaunchPlan) -> impl Iterator<Item = &str> {
    plan.jvm_args
        .iter()
        .map(Arg::expose)
        .chain(std::iter::once(plan.main_class.as_str()))
        .chain(plan.game_args.iter().map(Arg::expose))
}

/// Builds the Windows command line (MSVCRT parsing rules, which `java.exe`
/// uses). The executable is always quoted.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn windows_command_line<'a>(
    program: &str,
    args: impl IntoIterator<Item = &'a str>,
) -> Result<String, SandboxError> {
    let mut out = String::with_capacity(256);
    out.push('"');
    out.push_str(program);
    out.push('"');
    for a in args {
        out.push(' ');
        quote_arg(a, &mut out);
    }
    let len = out.encode_utf16().count() + 1;
    if len > MAX_COMMAND_LINE {
        return Err(SandboxError::CommandLineTooLong { len });
    }
    Ok(out)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn quote_arg(arg: &str, out: &mut String) {
    let needs_quotes = arg.is_empty() || arg.contains([' ', '\t', '\n', '\x0b', '"']);
    if !needs_quotes {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                out.push(c);
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
}

/// UTF-16 environment block (`CREATE_UNICODE_ENVIRONMENT`): `K=V\0...\0\0`,
/// sorted case-insensitively as Windows requires.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn windows_env_block(env: &BTreeMap<String, String>) -> Vec<u16> {
    let mut pairs: Vec<(&String, &String)> = env.iter().collect();
    pairs.sort_by_cached_key(|(k, _)| k.to_uppercase());
    let mut block = Vec::new();
    for (k, v) in pairs {
        block.extend(k.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(v.encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// Technical description of NTSTATUS codes common in sandbox startup failures.
pub fn ntstatus_hint(code: u32) -> Option<&'static str> {
    Some(match code {
        0xC000_0022 => "STATUS_ACCESS_DENIED: access denied (ACL/AppContainer)",
        0xC000_0135 => "STATUS_DLL_NOT_FOUND: DLL missing or unreadable in the sandbox",
        0xC000_0142 => "STATUS_DLL_INIT_FAILED: DLL initialization failed (e.g. user32/driver)",
        0xC000_0005 => "STATUS_ACCESS_VIOLATION",
        0xC000_0409 => "STATUS_STACK_BUFFER_OVERRUN / fail-fast",
        0xC000_0374 => "STATUS_HEAP_CORRUPTION (heap-terminate mitigation)",
        0xC000_0602 => "STATUS_FAIL_FAST_EXCEPTION",
        0xC000_0428 => "STATUS_INVALID_IMAGE_HASH (image load mitigation)",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_follows_msvcrt_rules() {
        let line = windows_command_line(
            r"C:\Program Files\Java\bin\java.exe",
            ["-Xmx2G", "a b", "", r#"say "hi""#, r"C:\dir with space\", r"back\\slash"],
        )
        .unwrap();
        assert_eq!(
            line,
            r#""C:\Program Files\Java\bin\java.exe" -Xmx2G "a b" "" "say \"hi\"" "C:\dir with space\\" back\\slash"#
        );
    }

    #[test]
    fn command_line_limit() {
        let big = "x".repeat(MAX_COMMAND_LINE);
        assert!(matches!(windows_command_line("j", [big.as_str()]), Err(SandboxError::CommandLineTooLong { .. })));
    }

    #[test]
    fn env_block_sorted_case_insensitive_and_double_nul() {
        let mut env = BTreeMap::new();
        env.insert("b".to_owned(), "2".to_owned());
        env.insert("A".to_owned(), "1".to_owned());
        env.insert("Path".to_owned(), "x".to_owned());
        let block = windows_env_block(&env);
        let s = String::from_utf16(&block).unwrap();
        assert_eq!(s, "A=1\0b=2\0Path=x\0\0");
        assert_eq!(windows_env_block(&BTreeMap::new()), vec![0, 0]);
    }

    #[test]
    fn appcontainer_names_fit_and_are_unique() {
        let short = InstanceId::parse("vanilla-7f3k").unwrap();
        assert_eq!(appcontainer_name(&short), "HermesClient.vanilla-7f3k");
        let a = InstanceId::parse(&format!("{}-aaaa", "x".repeat(59))).unwrap();
        let b = InstanceId::parse(&format!("{}-bbbb", "x".repeat(59))).unwrap();
        let (na, nb) = (appcontainer_name(&a), appcontainer_name(&b));
        assert!(na.len() <= 64 && nb.len() <= 64);
        assert_ne!(na, nb);
        assert!(na.starts_with("HermesClient.xxx"));
    }

    #[test]
    fn mitigations_exclude_acg_cig_win32k() {
        const WIN32K: u64 = 0x1 << 28;
        const ACG: u64 = 0x1 << 36;
        const CIG: u64 = 0x1 << 44;
        assert_eq!(mitigations(true) & (WIN32K | ACG | CIG), 0);
    }

    #[test]
    fn strict_handle_checks_are_explicitly_off() {
        // Field at bits 24..28: 2 = ALWAYS_OFF (1 would kill LWJGL 2 / SDL games, see the constant).
        for block in [false, true] {
            assert_eq!((mitigations(block) >> 24) & 0xF, 0x2);
        }
    }

    #[test]
    fn low_label_image_block_is_a_separate_bit() {
        assert_eq!(mitigations(false) & NO_LOW_LABEL_IMAGES, 0);
        assert_eq!(mitigations(true), mitigations(false) | (0x1 << 56));
        // No-remote-images stays on in both.
        assert_ne!(mitigations(false) & (0x1 << 52), 0);
    }
}
