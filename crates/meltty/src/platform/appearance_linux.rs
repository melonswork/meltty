//! The desktop's light or dark preference on Linux, which winit does not
//! report: the XDG settings portal's `org.freedesktop.appearance`
//! `color-scheme` (GNOME, KDE Plasma and the other desktops with a portal
//! backend), read once at start and then watched for changes.
//!
//! `color-scheme` is 1 for dark, 2 for light and 0 for no preference.
//! No preference is the desktop's default style, which is light: GNOME's
//! "Default" style, and desktops that never set the key. GTK and
//! libadwaita apps read it the same way.
//!
//! D-Bus calls block, so a thread of its own does the reading and the
//! waiting. Without a session bus or a portal there is no answer at all and
//! meltty keeps its default (dark).

use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

use futures_lite::StreamExt;
use meltty_config::Appearance;
use zbus::{OwnedVariant, Variant};

const DESTINATION: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const INTERFACE: &str = "org.freedesktop.portal.Settings";
const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";

/// Variants nested in a value that are unwrapped (`Read`, the portal's
/// older method, wraps the value in one more).
const MAX_NESTING: usize = 4;

/// Watches the desktop's preference on a thread.
pub struct AppearanceWatcher {
    first: Receiver<Appearance>,
}

impl AppearanceWatcher {
    /// Start watching; `on_change` gets the preference as read at start
    /// and each change after that.
    pub fn spawn(on_change: impl Fn(Appearance) + Send + 'static) -> AppearanceWatcher {
        let (first_tx, first) = mpsc::sync_channel(1);
        let spawned = std::thread::Builder::new()
            .name("meltty-appearance".into())
            .spawn(move || {
                if let Err(e) = zbus::block_on(watch(&first_tx, &on_change)) {
                    log::info!("no light or dark preference from the settings portal: {e}");
                }
            });
        if let Err(e) = spawned {
            log::warn!("cannot watch the desktop's appearance: {e}");
        }
        AppearanceWatcher { first }
    }

    /// The preference read at start, waiting at most `wait` for it.
    pub fn initial(&self, wait: Duration) -> Option<Appearance> {
        self.first.recv_timeout(wait).ok()
    }
}

async fn watch(
    first: &SyncSender<Appearance>,
    on_change: &impl Fn(Appearance),
) -> zbus::Result<()> {
    let connection = zbus::Connection::session().await?;
    let proxy = zbus::Proxy::new(&connection, DESTINATION, PATH, INTERFACE).await?;
    let value: OwnedVariant = match proxy.call("ReadOne", &(NAMESPACE, KEY)).await {
        Ok(value) => value,
        // Portals before version 2 only have `Read`.
        Err(_) => proxy.call("Read", &(NAMESPACE, KEY)).await?,
    };
    if let Some(appearance) = appearance(&value) {
        log::info!("desktop appearance: {}", appearance.name());
        let _ = first.try_send(appearance);
        on_change(appearance);
    }
    let mut changes = proxy
        .receive_signal_with_args("SettingChanged", &[(0, NAMESPACE), (1, KEY)])
        .await?;
    while let Some(message) = changes.next().await {
        let body = message.body();
        let Ok((_, _, value)) = body.deserialize::<(&str, &str, OwnedVariant)>() else {
            continue;
        };
        if let Some(appearance) = appearance(&value) {
            on_change(appearance);
        }
    }
    Ok(())
}

/// The appearance a `color-scheme` value asks for: 1 is dark, 2 light and
/// 0 no preference, which is the desktop's default style (light). Other
/// values, which the portal does not define, count as light too.
fn appearance(value: &Variant<'_>) -> Option<Appearance> {
    let mut value = value;
    for _ in 0..MAX_NESTING {
        match value {
            Variant::Variant(inner) => value = inner,
            Variant::U32(1) => return Some(Appearance::Dark),
            Variant::U32(_) => return Some(Appearance::Light),
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_scheme_values() {
        assert_eq!(appearance(&Variant::U32(1)), Some(Appearance::Dark));
        assert_eq!(appearance(&Variant::U32(2)), Some(Appearance::Light));
        // No preference: the desktop's default style, light.
        assert_eq!(appearance(&Variant::U32(0)), Some(Appearance::Light));
        assert_eq!(appearance(&Variant::U32(3)), Some(Appearance::Light));
        let wrapped = Variant::Variant(Box::new(Variant::U32(1)));
        assert_eq!(appearance(&wrapped), Some(Appearance::Dark));
        assert_eq!(appearance(&Variant::Bool(true)), None);
        let mut deep = Variant::U32(1);
        for _ in 0..10 {
            deep = Variant::Variant(Box::new(deep));
        }
        assert_eq!(appearance(&deep), None);
    }
}
