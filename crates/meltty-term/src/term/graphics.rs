//! Inline images. Extension point: the image store, placements and the
//! three protocols (kitty graphics over APC, iTerm2's OSC 1337 files,
//! sixel over DCS) land here in a later phase (see ADR 0003).
//!
//! For now the iTerm2 file transfer sequences are recognised and routed
//! here, and their data is dropped:
//!
//! - `OSC 1337 ; File = args : base64 ST`: a whole file in one sequence.
//! - `OSC 1337 ; MultipartFile = args ST`, then any number of
//!   `OSC 1337 ; FilePart = base64 ST`, then `OSC 1337 ; FileEnd ST`.
//!
//! `args` are `;`-separated `key=value` pairs (`name`, `size`, `width`,
//! `height`, `preserveAspectRatio`, `inline`, …;
//! <https://iterm2.com/documentation-images.html>).

use super::Terminal;

impl Terminal {
    /// `File=args:base64`.
    pub(crate) fn iterm_file(&mut self, args_and_data: &[u8]) {
        log::debug!(
            "iTerm2 inline image ({} bytes) ignored: images are not supported yet",
            args_and_data.len()
        );
    }

    /// `MultipartFile=args`: a multipart transfer starts.
    pub(crate) fn iterm_multipart_start(&mut self, args: &[u8]) {
        let _ = args;
        log::debug!("iTerm2 multipart image ignored: images are not supported yet");
    }

    /// `FilePart=base64`: one part of a multipart transfer.
    pub(crate) fn iterm_file_part(&mut self, data: &[u8]) {
        let _ = data;
    }

    /// `FileEnd`: the multipart transfer is complete.
    pub(crate) fn iterm_file_end(&mut self) {}
}
