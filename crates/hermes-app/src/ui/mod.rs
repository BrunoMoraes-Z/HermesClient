//! Screens and widgets.
//!
//! Existing screens are `impl HermesApp` render methods (library, instance, settings_view, shell);
//! routed screens added later expose `render(app, window, cx)` free functions (see `crate::app`).

pub mod account_switcher;
pub mod accounts;
pub mod data_location;
pub mod discover;
pub mod icon_picker;
pub mod instance;
pub mod instance_content;
pub mod instance_controls;
pub mod instance_jarmods;
pub mod instance_loader;
pub mod instance_logs;
pub mod instance_servers;
pub mod instance_settings;
pub mod instance_worlds;
pub mod library;
pub mod menu;
pub mod missing_files;
pub mod new_instance;
pub mod server_hub;
pub mod settings_pages;
pub mod settings_view;
pub mod share_world;
pub mod shell;
pub mod tasks;
pub mod widgets;
pub mod window_controls;
// Helpers of the Discover / New instance / Icon picker / Accounts / Settings pages (U2).
pub mod accounts_view;
pub mod bedrock;
pub mod content_install;
pub mod discover_view;
pub mod icon_picker_view;
pub mod kit;
pub mod new_instance_view;
pub mod pack_import;
pub mod pack_reinstall;
pub mod pack_update;
pub mod qr;
pub mod remote_image;
pub mod skin_art;
pub mod skin_store;
pub mod skin_view;
pub mod technic_install;
