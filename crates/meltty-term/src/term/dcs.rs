//! Device control strings (`ESC P params intermediates final data ESC \`).
//!
//! Extension point for DECRQSS (`DCS $ q`), XTGETTCAP (`DCS + q`) and
//! sixel (`DCS … q`). The parser streams the data: [`dcs_hook`] starts a
//! string, [`dcs_put`] receives arbitrary chunks (possibly megabytes for
//! sixel, so never buffer without a cap), [`dcs_unhook`] ends it.
//!
//! [`dcs_hook`]: Terminal::dcs_hook
//! [`dcs_put`]: Terminal::dcs_put
//! [`dcs_unhook`]: Terminal::dcs_unhook

use meltty_vt::Params;

use super::Terminal;

impl Terminal {
    /// A DCS starts.
    pub(crate) fn dcs_hook(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        log::trace!(
            "unhandled DCS {params:?} {:?} {:?}",
            String::from_utf8_lossy(intermediates),
            char::from(action)
        );
    }

    /// A chunk of DCS data.
    pub(crate) fn dcs_put(&mut self, data: &[u8]) {
        let _ = data;
    }

    /// The DCS ended (`aborted` if cancelled instead of terminated by ST).
    pub(crate) fn dcs_unhook(&mut self, aborted: bool) {
        let _ = aborted;
    }
}
