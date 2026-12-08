//! `server-icon.png`: the server list icon (exactly 64×64 PNG, or the server ignores it).

use std::path::Path;

use crate::error::{LocalServerError, Result};

pub const ICON_FILE: &str = "server-icon.png";
pub const ICON_SIZE: u32 = 64;

/// Validates an untrusted PNG/JPEG/WebP/GIF (size and dimension limits, header checked before
/// decoding), center-crops it to a square and scales it to a 64×64 PNG without metadata.
pub fn convert_icon(bytes: &[u8]) -> Result<Vec<u8>> {
    hermes_instance::icons::process_icon_sized(bytes, ICON_SIZE).map_err(|e| LocalServerError::Image(e.to_string()))
}

/// Converts and writes `server-icon.png` (atomic).
pub fn set_icon(server_dir: &Path, bytes: &[u8]) -> Result<()> {
    let png = convert_icon(bytes)?;
    hermes_store::write_atomic(&server_dir.join(ICON_FILE), &png)?;
    Ok(())
}

/// Removes `server-icon.png` (missing is fine).
pub fn remove_icon(server_dir: &Path) -> Result<()> {
    match std::fs::remove_file(server_dir.join(ICON_FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(crate::error::io_err(&server_dir.join(ICON_FILE))(e)),
    }
}
