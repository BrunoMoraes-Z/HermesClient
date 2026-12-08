//! Hermes Client: Minecraft launcher with a per-instance OS sandbox.

// Release builds on Windows are GUI-subsystem apps (no console window). Debug builds keep the
// console so `tracing` output stays visible during development.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> anyhow::Result<()> {
    hermes_app::run()
}
