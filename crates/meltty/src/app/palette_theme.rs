//! The application's side of the command palette's theme list
//! (`select_theme`): every window shows the theme the list has chosen,
//! as the settings window's theme list previews them, and goes back when
//! the list closes; Enter writes the theme to the config file with the
//! settings window's writer, which keeps the rest of the file as it is.

use meltty_config::options::same_theme;
use meltty_config::{Appearance, Platform};

use super::App;
use crate::command_palette::theme_key;
use crate::settings::model::{Change, Model};
use crate::window::TermWindow;

/// A theme from the palette shown in every window.
#[derive(Debug)]
pub(super) struct PaletteTheme {
    /// The theme shown.
    shown: String,
    /// The config file as it was when the preview began: the previews
    /// are it with the theme changed, and the theme is written to it.
    model: Model,
}

impl App {
    /// Show the theme an open theme list has chosen in every window, or
    /// go back to the configuration in effect once no list is open. Runs
    /// before the event loop waits: with no list open and nothing shown
    /// it only asks each window.
    pub(super) fn sync_palette_theme(&mut self) {
        let wanted = self.windows.values().find_map(TermWindow::palette_theme);
        let Some(name) = wanted else {
            if self.palette_theme.take().is_some() {
                self.preview_config(None);
            }
            return;
        };
        match &self.palette_theme {
            Some(theme) if theme.shown == name => return,
            // The list opens on the theme in effect.
            None if self.is_theme_in_effect(name) => return,
            _ => {}
        }
        let name = name.to_owned();
        let model = match self.palette_theme.take() {
            Some(theme) => theme.model,
            None => self.theme_model(),
        };
        let change = theme_change(&model, self.shared.appearance, &name);
        let config = model.preview(std::slice::from_ref(&change));
        log::debug!("command palette: previewing the theme {name}");
        self.palette_theme = Some(PaletteTheme { shown: name, model });
        match config {
            Some(config) => self.preview_config(Some(config)),
            None => log::warn!("command palette: the config file cannot be read, no preview"),
        }
    }

    /// Write `name` to the config file as the theme in effect (`enter` in
    /// the theme list) and apply the file, or go back to the configuration
    /// in effect when that fails.
    pub(super) fn save_palette_theme(&mut self, name: &str) {
        let mut model = match self.palette_theme.take() {
            Some(theme) => theme.model,
            None => self.theme_model(),
        };
        let change = theme_change(&model, self.shared.appearance, name);
        match model.commit(change) {
            Ok(Some(loaded)) => {
                log::info!("command palette: theme {name} written to the config file");
                self.apply_config(loaded);
            }
            // The file says so already.
            Ok(None) => self.preview_config(None),
            Err(message) => {
                log::error!("command palette: cannot write the theme {name}: {message}");
                self.preview_config(None);
                self.show_config_notice(Some(format!("Theme not saved: {message}")));
            }
        }
    }

    /// The settings window's model of the config file, for the theme.
    fn theme_model(&self) -> Model {
        Model::new(
            &self.shared.settings.config,
            self.shared.settings.path.clone(),
            Platform::current(),
            self.shared.appearance,
        )
    }

    /// Whether `name` selects the theme in effect.
    fn is_theme_in_effect(&self, name: &str) -> bool {
        let config = &self.shared.settings.config;
        same_theme(name, config.theme.active(self.shared.appearance))
    }
}

/// Setting the theme in effect while the system appearance is `system` to
/// `name`, in the file `model` holds.
fn theme_change(model: &Model, system: Appearance, name: &str) -> Change {
    Change::Option {
        path: theme_key(&model.config().theme, system),
        value: Some(toml::Value::String(name.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    fn file_model(text: &str) -> (tempfile::TempDir, PathBuf, Model) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, text).unwrap();
        let platform = Platform::current();
        let config = meltty_config::load_for(&path, platform).unwrap().config;
        let model = Model::new(&config, Some(path.clone()), platform, Appearance::Dark);
        (dir, path, model)
    }

    #[test]
    fn a_previewed_theme_is_not_written_and_a_chosen_one_is() {
        let text = "# mine\n[font]\nsize = 14\n";
        let (_dir, path, mut model) = file_model(text);
        let change = theme_change(&model, Appearance::Dark, "Nord");
        let shown = model
            .preview(std::slice::from_ref(&change))
            .expect("a preview");
        assert_eq!(shown.theme.active(Appearance::Dark), "Nord");
        assert_eq!(shown.font.size, 14.0, "the rest of the file holds");
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        // Following the system: the dark appearance's theme, the light
        // one and the mode kept.
        let loaded = model.commit(change).unwrap().expect("written");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "theme = { dark = \"Nord\" }\n\n# mine\n[font]\nsize = 14\n"
        );
        let theme = &loaded.config.theme;
        assert!(theme.follows_system());
        assert_eq!(theme.active(Appearance::Dark), "Nord");
        assert_eq!(theme.active(Appearance::Light), "meltty Light");
    }

    /// Nord's colours on `background`, as a Ghostty theme file.
    fn ghostty_theme(background: &str) -> String {
        let nord = meltty_config::builtin_theme("Nord").unwrap();
        let palette = nord
            .normal
            .to_array()
            .into_iter()
            .chain(nord.bright.to_array());
        let mut text = format!(
            "background = {background}\nforeground = {}\n",
            nord.foreground
        );
        for (i, c) in palette.enumerate() {
            text.push_str(&format!("palette = {i}={c}\n"));
        }
        text
    }

    #[test]
    fn a_theme_file_is_previewed_and_written_by_its_name() {
        let (dir, path, mut model) = file_model("theme = \"Nord\"\n");
        let themes = dir.path().join("themes");
        fs::create_dir(&themes).unwrap();
        fs::write(themes.join("Ember"), ghostty_theme("#102030")).unwrap();
        let change = theme_change(&model, Appearance::Dark, "Ember");
        let shown = model
            .preview(std::slice::from_ref(&change))
            .expect("a preview");
        assert_eq!(
            shown.colors.background,
            meltty_config::Rgb::new(0x10, 0x20, 0x30)
        );
        let loaded = model.commit(change).unwrap().expect("written");
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert_eq!(fs::read_to_string(&path).unwrap(), "theme = \"Ember\"\n");
    }

    #[test]
    fn one_theme_is_replaced_in_place() {
        let (_dir, path, mut model) = file_model("theme = \"Nord\" # mine\n");
        let change = theme_change(&model, Appearance::Light, "One Light");
        model.commit(change).unwrap().expect("written");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "theme = \"One Light\" # mine\n"
        );
        // In light mode the light theme, whatever the system.
        let text = "theme = { mode = \"light\", light = \"One Light\", dark = \"Nord\" }\n";
        let (_dir, path, mut model) = file_model(text);
        let change = theme_change(&model, Appearance::Dark, "Solarized Light");
        let loaded = model.commit(change).unwrap().expect("written");
        assert_eq!(
            loaded.config.theme.active(Appearance::Dark),
            "Solarized Light"
        );
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.contains("dark = \"Nord\""), "{written}");
    }
}
