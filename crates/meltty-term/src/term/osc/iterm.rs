//! iTerm2's proprietary escape codes, `OSC 1337 ; Key [= value] ST`
//! (<https://iterm2.com/documentation-escape-codes.html>). Supported:
//!
//! - `SetUserVar=name=base64`: a user variable (shown in status bars,
//!   usable in titles); queues [`TermEvent::UserVarChanged`].
//! - `CurrentDir=path` and `RemoteHost=user@host`: the working directory.
//! - `ClearScrollback`: like `CSI 3 J`.
//! - `SetMark`: a navigation mark on the cursor row ([`RowFlags::MARK`]).
//! - `StealFocus`, `RequestAttention=yes|once|no|fireworks`: events.
//! - `Copy=:base64`: a clipboard store, like OSC 52.
//! - `ReportCellSize`: replies with the cell size.
//! - `SetColors=tab=VALUE`: the tab colour (see `tab_color.rs`); other
//!   `SetColors` keys are ignored.
//! - `File=`, `MultipartFile=`, `FilePart=`, `FileEnd`: inline images,
//!   routed to the graphics module.

use std::path::PathBuf;

use super::sanitize_text;
use crate::base64;
use crate::event::{Attention, ClipboardKind, TermEvent, Terminator, WorkingDirectory};
use crate::row::RowFlags;
use crate::term::Terminal;

/// Most user variables kept; new names beyond this are ignored.
pub(crate) const MAX_USER_VARS: usize = 256;
/// Longest user variable name, in bytes.
const MAX_USER_VAR_NAME: usize = 128;
/// Longest user variable value, in bytes.
const MAX_USER_VAR_VALUE: usize = 64 * 1024;

impl Terminal {
    /// OSC 1337.
    pub(super) fn osc_iterm(&mut self, rest: &[u8], terminator: Terminator) {
        let (key, value) = match rest.iter().position(|&b| b == b'=') {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        match (key, value) {
            (b"SetUserVar", Some(v)) => self.set_user_var(v),
            (b"CurrentDir", Some(v)) => self.iterm_current_dir(v),
            (b"RemoteHost", Some(v)) => {
                let host = v.rsplit(|&b| b == b'@').next().unwrap_or_default();
                let host = sanitize_text(host, 255);
                self.remote_host = (!host.is_empty()).then_some(host);
            }
            (b"ClearScrollback", None) => self.clear_scrollback_from_app(),
            (b"SetMark", None) => self.set_mark(),
            (b"StealFocus", None) => self.push_event(TermEvent::StealFocus),
            (b"RequestAttention", Some(v)) => {
                let attention = match v {
                    b"yes" => Attention::Continuous,
                    b"once" => Attention::Once,
                    b"no" => Attention::Cancel,
                    b"fireworks" => Attention::Fireworks,
                    _ => return,
                };
                self.push_event(TermEvent::RequestAttention(attention));
            }
            (b"Copy", Some(v)) => {
                // `Copy=:base64`; the part before `:` names a pasteboard.
                let data = v.splitn(2, |&b| b == b':').last().unwrap_or_default();
                if let Some(bytes) = base64::decode(data) {
                    self.push_event(TermEvent::ClipboardStore {
                        clipboard: ClipboardKind::Clipboard,
                        text: String::from_utf8_lossy(&bytes).into_owned(),
                    });
                }
            }
            (b"SetColors", Some(v)) => match v.iter().position(|&b| b == b'=') {
                Some(i) if &v[..i] == b"tab" => self.iterm_tab_color(&v[i + 1..]),
                _ => log::trace!("unhandled OSC 1337 SetColors"),
            },
            (b"ReportCellSize", None) => {
                let s = self.size;
                if s.cell_width > 0 && s.cell_height > 0 {
                    self.reply(format!(
                        "\x1b]1337;ReportCellSize={}.0;{}.0;1.0{}",
                        s.cell_height,
                        s.cell_width,
                        terminator.as_str()
                    ));
                }
            }
            (b"File", Some(v)) => self.iterm_file(v),
            (b"MultipartFile", Some(v)) => self.iterm_multipart_start(v),
            (b"FilePart", Some(v)) => self.iterm_file_part(v),
            (b"FileEnd", None) => self.iterm_file_end(),
            _ => log::trace!(
                "unhandled OSC 1337 {:?}",
                String::from_utf8_lossy(&key[..key.len().min(32)])
            ),
        }
    }

    /// `SetUserVar=name=base64`.
    fn set_user_var(&mut self, assignment: &[u8]) {
        let Some(split) = assignment.iter().position(|&b| b == b'=') else {
            return;
        };
        let (name, value) = (&assignment[..split], &assignment[split + 1..]);
        let Ok(name) = std::str::from_utf8(name) else {
            return;
        };
        if name.is_empty() || name.len() > MAX_USER_VAR_NAME || name.chars().any(|c| c.is_control())
        {
            return;
        }
        let Some(value) = base64::decode(value) else {
            return;
        };
        if value.len() > MAX_USER_VAR_VALUE {
            return;
        }
        let value = String::from_utf8_lossy(&value).into_owned();
        if !self.user_vars.contains_key(name) && self.user_vars.len() >= MAX_USER_VARS {
            log::debug!("too many user variables, ignoring {name:?}");
            return;
        }
        if self.user_vars.get(name) == Some(&value) {
            return;
        }
        self.user_vars.insert(name.to_owned(), value.clone());
        self.push_event(TermEvent::UserVarChanged {
            name: name.to_owned(),
            value,
        });
    }

    /// `CurrentDir=path`, on the host from `RemoteHost`.
    fn iterm_current_dir(&mut self, path: &[u8]) {
        let Ok(path) = std::str::from_utf8(path) else {
            return;
        };
        if !path.starts_with('/') || path.len() > 4096 || path.chars().any(char::is_control) {
            return;
        }
        self.set_working_directory(WorkingDirectory {
            host: self.remote_host.clone(),
            path: PathBuf::from(path),
        });
    }

    /// Put a navigation mark on the cursor row ([`RowFlags::MARK`]), as
    /// OSC 1337 `SetMark` does.
    pub fn set_mark(&mut self) {
        let y = self.cursor.y;
        crate::term::grid_mut!(self)
            .row_mut(y)
            .flags
            .insert(RowFlags::MARK);
    }

    /// The value of user variable `name` (OSC 1337 `SetUserVar`).
    pub fn user_var(&self, name: &str) -> Option<&str> {
        self.user_vars.get(name).map(String::as_str)
    }

    /// All user variables, sorted by name.
    pub fn user_vars(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.user_vars.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }
}
