//! The meltty application: everything the `meltty` binary runs, as a
//! library so integration tests can drive the painter and the terminal
//! plumbing directly.
//!
//! See `docs/ARCHITECTURE.md` for the crate map and threading model.

pub mod actions;
pub mod app;
pub mod bin_dir;
pub mod cli;
pub mod clipboard;
pub mod command_palette;
pub mod config;
pub mod copy_mode;
pub mod docs;
pub mod editor;
pub mod find;
pub mod find_all;
pub mod hotkey;
pub mod image_out;
pub mod input;
pub mod io;
pub mod layout;
pub mod links;
pub mod menu;
pub mod named_layouts;
pub mod notify;
pub mod paint;
pub mod pane;
pub mod pane_title;
pub mod passwords;
pub mod paste_history;
pub mod paste_preview;
pub mod platform;
pub mod prompts;
pub mod quick_select;
pub mod script;
pub mod scrollback;
pub mod secure_input;
pub mod session;
pub mod sessions;
pub mod settings;
pub mod shell_integration;
pub mod snapshot_mode;
pub mod state_file;
pub mod styled_copy;
pub mod tabs;
pub mod timestamps;
pub mod triggers;
pub mod undo_close;
pub mod watch;
pub mod window;
