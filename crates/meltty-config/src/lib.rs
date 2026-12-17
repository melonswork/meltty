//! Configuration schema, defaults and loading for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities and
//! `docs/CONFIG.md` for the user-facing reference.

pub mod action;
pub mod color;
pub mod default_config;
#[cfg(test)]
mod docs_tests;
pub mod edit;
pub mod keybindings;
mod keys;
pub mod layouts;
pub mod load;
pub mod options;
pub mod path;
pub mod platform;
pub mod schema;
pub mod theme;
mod util;
pub mod watch;

pub use action::Action;
pub use color::{ParseColorError, Rgb};
pub use default_config::{create_config_file, default_config_toml, default_config_toml_for};
pub use keybindings::{Binding, Keybindings, default_bindings, format_combo};
pub use load::{
    ConfigError, Diagnostic, LoadedConfig, Location, Severity, load, load_for, parse, parse_at,
    parse_for,
};
pub use path::{config_path, default_config_path};
pub use platform::Platform;
pub use schema::{
    AnsiColors, Bell, Colors, Config, ConfirmPaste, ContextAction, ContextMenuConfig, ContextOn,
    CursorConfig, CursorStyle, Decorations, FindConfig, FontConfig, FontFeature, LinksConfig,
    MacosConfig, MouseConfig, NewPaneCwd, OptionAsAlt, Osc52, Padding, PaneHandles,
    PaneTitleColors, PanesConfig, ProgressColors, QuickSelectConfig, RunIn, SearchColors,
    StartupMode, TabBarColors, TabBarPosition, TabBarVisibility, TabsConfig, TerminalConfig,
    UnfocusedCursor, WindowConfig,
};
pub use theme::file::{ThemeFile, ThemeFileError, load_theme_file, theme_files, themes_dir};
pub use theme::{
    Appearance, DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME, ThemeColors, ThemeInfo, ThemeMode,
    ThemeSetting, builtin_theme, builtin_theme_aliases, builtin_theme_info, builtin_themes,
    fold_theme_name, is_dracula_pro, theme_colors_by_name,
};
pub use watch::{ConfigUpdate, ConfigWatcher, WatchError};
