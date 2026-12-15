//! Secure keyboard entry through Carbon's `EnableSecureEventInput`.

/// The system has secure keyboard entry.
pub const HAS_SECURE_INPUT: bool = true;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn EnableSecureEventInput() -> i32;
    fn DisableSecureEventInput() -> i32;
}

/// Enable or disable secure keyboard entry for this process. The system
/// counts the calls: every enable needs its disable.
pub fn set_secure_input(on: bool) {
    // SAFETY: plain Carbon calls without arguments; the system keeps the
    // count per process.
    let status = unsafe {
        if on {
            EnableSecureEventInput()
        } else {
            DisableSecureEventInput()
        }
    };
    if status != 0 {
        log::warn!("secure keyboard entry: OSStatus {status}");
    }
}
