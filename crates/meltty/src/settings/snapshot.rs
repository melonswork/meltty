//! Headless rendering of the settings window:
//! `meltty --settings-snapshot OUT.png`.
//!
//! Opens the view on `--settings-page`, plays `--steps` (the
//! `MELTTY_DEBUG_ACTIONS` syntax: `move=XxY` in physical pixels,
//! `press=left`, `release=left`, `wheel=N`, `pixels=N`, `key=COMBO`,
//! `type=TEXT`, `sleep=MS`, `appearance=light|dark` for the system's
//! appearance, dark at first) against it as a window would, and writes
//! the frame as a PNG. Changes are written to the `--config` file like in the
//! window; the clipboard is a private one and "Edit in meltty.toml" only
//! logs.

use std::time::{Duration, Instant};

use anyhow::Context;
use meltty_config::{Appearance, Platform};
use meltty_render::{Renderer, RendererOptions, Scene};
use winit::event::MouseButton;

use super::draw::{Canvas, UiFont};
use super::model::Model;
use super::text_field::MemoryClipboard;
use super::view::{Effect, SettingsView};
use crate::cli::SettingsSnapshotArgs;
use crate::config::{self, Settings};
use crate::paint::fonts::Fonts;
use crate::script::{MouseStep, STEP_GAP, Step, key_event};
use crate::snapshot_mode::write_scene_png;

/// Run the settings snapshot mode.
pub fn run(args: &SettingsSnapshotArgs, settings: &Settings) -> anyhow::Result<()> {
    let start = Instant::now();
    let spec = config::font_spec(&settings.config);
    let index = Fonts::new(None, &spec, args.scale)
        .context("loading fonts")?
        .index()
        .clone();
    let mut font =
        UiFont::new(index.clone(), &spec, args.scale).context("loading the interface font")?;
    log::debug!("settings: interface font {:?}", font.family);
    let mut renderer = Renderer::new_headless(RendererOptions::default())?;
    // A loaded configuration has the dark appearance's colours.
    let model = Model::new(
        &settings.config,
        settings.path.clone(),
        Platform::current(),
        Appearance::Dark,
    );
    let mut view = SettingsView::new(model, args.page);
    let width = (args.width as f32 * args.scale).round() as u32;
    let height = (args.height as f32 * args.scale).round() as u32;
    let mut canvas = Canvas::default();
    let mut scene = Scene::new();
    let mut clipboard = MemoryClipboard::default();
    // Simulated time: steps are STEP_GAP apart, sleeps advance it.
    let mut now = Instant::now();
    let mut frame = |view: &mut SettingsView, font: &mut UiFont, now: Instant| {
        if view.wants_families() {
            view.set_families(
                index
                    .monospace_families()
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            );
        }
        super::build_frame(
            view,
            font,
            &mut renderer,
            &mut canvas,
            &mut scene,
            (width, height),
            now,
        );
    };
    frame(&mut view, &mut font, now);
    for step in &args.steps {
        now += STEP_GAP;
        let effects = match step {
            Step::Mouse(MouseStep::Move(x, y)) => {
                view.pointer_moved(*x as f32, *y as f32);
                Vec::new()
            }
            Step::Mouse(MouseStep::Press(MouseButton::Left)) => view.mouse_button(true, now),
            Step::Mouse(MouseStep::Release(MouseButton::Left)) => view.mouse_button(false, now),
            Step::Mouse(MouseStep::Press(_) | MouseStep::Release(_)) => Vec::new(),
            Step::Mouse(MouseStep::Wheel(lines)) => {
                view.wheel(*lines, false, args.scale);
                Vec::new()
            }
            Step::Mouse(MouseStep::Pixels(px)) => {
                view.wheel(*px as f32, true, args.scale);
                Vec::new()
            }
            Step::Key(combo) => {
                let key = key_event(*combo);
                view.set_modifiers(key.mods);
                let effects = view.key(&key, &mut clipboard, now);
                view.set_modifiers(Default::default());
                effects
            }
            Step::Type(text) => {
                view.text(text);
                Vec::new()
            }
            Step::Sleep(pause) => {
                now += *pause;
                Vec::new()
            }
            Step::Action(action) => {
                log::info!("settings snapshot: {action} is not run headless");
                Vec::new()
            }
            Step::Drop(_) | Step::Modifiers(_) | Step::Menu(_) => Vec::new(),
            Step::Appearance(appearance) => {
                // As the application does when the system switches.
                let config = view.model().config().clone();
                view.set_system_appearance(*appearance, &config)
                    .into_iter()
                    .collect()
            }
        };
        report(effects);
        // Let animations settle as a window would between steps.
        frame(&mut view, &mut font, now);
        for _ in 0..20 {
            if !view.animating() {
                break;
            }
            now += Duration::from_millis(16);
            frame(&mut view, &mut font, now);
        }
    }
    view.settle();
    frame(&mut view, &mut font, now);
    write_scene_png(&mut renderer, &scene, width, height, &args.out)?;
    log::info!(
        "wrote {} ({width}x{height} px) in {:?}",
        args.out.display(),
        start.elapsed()
    );
    Ok(())
}

fn report(effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::Apply(loaded) => {
                for d in &loaded.diagnostics {
                    log::warn!("settings snapshot: {}", d.message);
                }
                log::info!("settings snapshot: the config file was written");
            }
            Effect::Preview(_) => log::info!("settings snapshot: a theme preview (not shown)"),
            other => log::info!("settings snapshot: {other:?} (not run headless)"),
        }
    }
}
