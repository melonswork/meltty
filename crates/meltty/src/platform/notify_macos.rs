//! Notifications on macOS: the user notification centre when meltty runs
//! from an app bundle (clicks are reported), `osascript` otherwise (the
//! notification centre needs a bundle; clicks are not reported then).
//!
//! The notification centre neither closes notifications by itself after
//! a timeout nor reports when they are dismissed, and buttons are not
//! offered.

use std::process::{Command, Stdio};
use std::sync::mpsc::{self, SyncSender, TrySendError};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSArray, NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
    UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};

use crate::notify::{Backend, Feedback, FeedbackSink, Toast};

/// The platform's notification backend.
pub fn notification_backend(sink: FeedbackSink) -> Box<dyn Backend> {
    if is_bundled() {
        log::info!("notifications: user notification centre");
        Box::new(CentreBackend::new(sink))
    } else {
        log::info!("notifications: osascript (not running from an app bundle)");
        Box::new(ScriptBackend::spawn())
    }
}

/// Whether meltty runs from an app bundle with an identifier: the
/// notification centre throws an exception otherwise.
fn is_bundled() -> bool {
    let bundle = NSBundle::mainBundle();
    bundle.bundleIdentifier().is_some() && bundle.bundlePath().to_string().ends_with(".app")
}

/// The request identifier for `key`: with this process's id, so clicks on
/// notifications left over from an earlier run are not mistaken for ours.
fn identifier(key: u64) -> String {
    format!("meltty.{}.{key}", std::process::id())
}

/// The key in an identifier of this process.
fn key_of(identifier: &str) -> Option<u64> {
    let rest = identifier.strip_prefix("meltty.")?;
    let (pid, key) = rest.split_once('.')?;
    (pid.parse::<u32>().ok()? == std::process::id())
        .then(|| key.parse().ok())
        .flatten()
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Delegate`
    // does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "MelttyNotificationDelegate"]
    #[ivars = FeedbackSink]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// Show notifications while meltty is the active application too.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            handler: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            handler.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            handler: &DynBlock<dyn Fn()>,
        ) {
            let id = response.notification().request().identifier().to_string();
            // SAFETY: a constant string of the framework.
            let default = unsafe { UNNotificationDefaultActionIdentifier };
            if let Some(key) = key_of(&id)
                && &*response.actionIdentifier() == default
            {
                (self.ivars())(Feedback::Activated { key, button: None });
            }
            handler.call(());
        }
    }
);

impl Delegate {
    fn new(sink: FeedbackSink) -> Retained<Delegate> {
        let this = Delegate::alloc().set_ivars(sink);
        // SAFETY: `init` is NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// The user notification centre.
struct CentreBackend {
    centre: Retained<UNUserNotificationCenter>,
    /// The centre holds its delegate weakly.
    _delegate: Retained<Delegate>,
}

impl CentreBackend {
    fn new(sink: FeedbackSink) -> CentreBackend {
        let centre = UNUserNotificationCenter::currentNotificationCenter();
        let delegate = Delegate::new(sink);
        centre.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        let done = RcBlock::new(|granted: Bool, _error: *mut NSError| {
            if !granted.as_bool() {
                log::info!("notifications are not allowed for meltty (System Settings)");
            }
        });
        centre.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &done,
        );
        CentreBackend {
            centre,
            _delegate: delegate,
        }
    }
}

impl Backend for CentreBackend {
    fn show(&mut self, toast: &Toast) {
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&toast.title));
        content.setBody(&NSString::from_str(&toast.body));
        if toast.sound {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&identifier(toast.key)),
            &content,
            None,
        );
        let done = RcBlock::new(|error: *mut NSError| {
            // SAFETY: the centre passes a valid error or null.
            if let Some(error) = unsafe { error.as_ref() } {
                log::warn!("notification not shown: {}", error.localizedDescription());
            }
        });
        self.centre
            .addNotificationRequest_withCompletionHandler(&request, Some(&done));
    }

    fn close(&mut self, key: u64) {
        let ids = NSArray::from_retained_slice(&[NSString::from_str(&identifier(key))]);
        self.centre
            .removeDeliveredNotificationsWithIdentifiers(&ids);
        self.centre
            .removePendingNotificationRequestsWithIdentifiers(&ids);
    }

    fn reports_close(&self) -> bool {
        false
    }
}

/// Notifications waiting for `osascript`; more are dropped.
const SCRIPT_QUEUE: usize = 16;

/// `osascript -e 'display notification …'`, one at a time on a thread.
struct ScriptBackend {
    queue: SyncSender<Toast>,
}

impl ScriptBackend {
    fn spawn() -> ScriptBackend {
        let (queue, jobs) = mpsc::sync_channel::<Toast>(SCRIPT_QUEUE);
        let worker = std::thread::Builder::new()
            .name("notifications".into())
            .spawn(move || {
                for toast in jobs {
                    show_with_osascript(&toast);
                }
            });
        if let Err(e) = worker {
            log::warn!("notifications: no thread: {e}");
        }
        ScriptBackend { queue }
    }
}

/// Run `osascript` for `toast`. The texts are passed as arguments after
/// `--`, never as script source, so they cannot inject AppleScript.
fn show_with_osascript(toast: &Toast) {
    let sound = if toast.sound {
        r#" sound name "default""#
    } else {
        ""
    };
    let script =
        format!("display notification (item 2 of argv) with title (item 1 of argv){sound}");
    let status = Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv", "-e", &script, "-e", "end run", "--"])
        .arg(&toast.title)
        .arg(&toast.body)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => log::warn!("osascript notification failed: {status}"),
        Err(e) => log::warn!("osascript notification failed: {e}"),
    }
}

impl Backend for ScriptBackend {
    fn show(&mut self, toast: &Toast) {
        match self.queue.try_send(toast.clone()) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => log::info!("notifications: queue full, dropping one"),
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    fn close(&mut self, _key: u64) {}

    fn reports_close(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_carry_the_process() {
        assert_eq!(key_of(&identifier(42)), Some(42));
        assert_eq!(key_of("meltty.1.42"), None, "another process");
        assert_eq!(key_of("other.42"), None);
        assert_eq!(key_of("meltty.x"), None);
    }

    #[test]
    fn tests_do_not_run_from_a_bundle() {
        assert!(!is_bundled());
    }
}
