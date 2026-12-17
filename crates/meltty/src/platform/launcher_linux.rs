//! The launcher entry on Linux: the progress programs report (OSC 9;4),
//! across all windows, on meltty's icon in the dock or task manager.
//!
//! It goes out as the `com.canonical.Unity.LauncherEntry` D-Bus signal,
//! which KDE Plasma's task manager, Ubuntu Dock, Dash to Dock and Plank
//! show. The signal names the desktop file (`meltty.desktop`); launchers
//! show it on the icon of the app that has that file. Launchers have no
//! indeterminate progress, so that is an empty bar, and no colours.
//!
//! D-Bus calls block, so a worker thread sends the signals, started with
//! the first progress; a signal goes out only when what the launcher shows
//! changes (whole percents). Launchers drop the entry when meltty quits.

use std::collections::HashMap;
use std::sync::mpsc::{self, SyncSender, TrySendError};

use zbus::Variant;

use crate::tabs::progress::BarShape;

/// The desktop file the entry belongs to.
const APP_URI: &str = "application://meltty.desktop";

/// Where the signal comes from (launchers do not look at it).
const PATH: &str = "/com/canonical/unity/launcherentry/meltty";

/// The launcher entry interface.
const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";

/// Updates waiting for the worker; more are dropped (the next change
/// sends the state again).
const QUEUE: usize = 8;

/// What the launcher shows: the progress in whole percents, if any.
type Entry = Option<u8>;

/// The progress on meltty's launcher icon.
#[derive(Debug, Default)]
pub struct Dock {
    /// What the launcher was last told.
    shown: Entry,
    /// The worker, once there was progress; `None` inside when it could
    /// not be started.
    worker: Option<Option<SyncSender<Entry>>>,
}

impl Dock {
    /// No progress.
    pub fn new() -> Dock {
        Dock::default()
    }

    /// Show `bar` on the launcher icon, or no progress for `None`. Does
    /// nothing when the launcher would show the same.
    pub fn show(&mut self, bar: Option<BarShape>) {
        let entry = bar.map(percent);
        if entry == self.shown {
            return;
        }
        self.shown = entry;
        log::debug!("launcher: {entry:?}");
        let Some(queue) = self.worker.get_or_insert_with(start).as_ref() else {
            return;
        };
        match queue.try_send(entry) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(_)) => log::debug!("launcher: queue full"),
        }
    }
}

/// The percentage the launcher shows for `bar`: its filled part, or none
/// for indeterminate progress (a segment that does not start at 0).
fn percent(bar: BarShape) -> u8 {
    let filled = if bar.start > 0.0 { 0.0 } else { bar.end };
    // In 0..=100 after the clamp, so the cast cannot truncate.
    (filled.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// The properties of the `Update` signal for `entry`.
fn properties(entry: Entry) -> HashMap<&'static str, Variant<'static>> {
    let progress = f64::from(entry.unwrap_or(0)) / 100.0;
    HashMap::from([
        ("progress", Variant::F64(progress)),
        ("progress-visible", Variant::Bool(entry.is_some())),
    ])
}

/// Start the worker that sends the signals.
fn start() -> Option<SyncSender<Entry>> {
    let (queue, entries) = mpsc::sync_channel::<Entry>(QUEUE);
    let spawned = std::thread::Builder::new()
        .name("launcher".into())
        .spawn(move || {
            let connection = match zbus::block_on(zbus::Connection::session()) {
                Ok(connection) => connection,
                Err(e) => {
                    log::info!("launcher progress: no D-Bus session bus: {e}");
                    return;
                }
            };
            for entry in entries {
                let body = (APP_URI, properties(entry));
                let sent = zbus::block_on(
                    connection.emit_signal(None::<()>, PATH, INTERFACE, "Update", &body),
                );
                if let Err(e) = sent {
                    log::debug!("launcher progress: {e}");
                }
            }
        });
    match spawned {
        Ok(_) => Some(queue),
        Err(e) => {
            log::warn!("launcher progress: no thread: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use meltty_term::Rgb;

    use super::*;

    fn bar(start: f32, end: f32) -> BarShape {
        BarShape {
            start,
            end,
            color: Rgb::new(0, 0, 0),
            track: true,
        }
    }

    #[test]
    fn the_launcher_shows_the_filled_part_and_nothing_for_indeterminate_progress() {
        assert_eq!(percent(bar(0.0, 0.42)), 42);
        assert_eq!(percent(bar(0.0, 1.0)), 100);
        assert_eq!(percent(bar(0.35, 0.65)), 0);
    }

    #[test]
    fn the_update_signal_carries_the_progress_and_whether_it_shows() {
        let shown = properties(Some(25));
        assert_eq!(shown["progress"], Variant::F64(0.25));
        assert_eq!(shown["progress-visible"], Variant::Bool(true));
        let hidden = properties(None);
        assert_eq!(hidden["progress-visible"], Variant::Bool(false));
    }
}
