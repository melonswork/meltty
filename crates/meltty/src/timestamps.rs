//! Timestamps (`toggle_timestamps`, iTerm2's View > Show Timestamps):
//! the local time each row was last written ([`meltty_term::Row::time`]),
//! formatted for the strip the painter draws at the right of a pane.
//!
//! Times are formatted with the C library (`localtime_r`, `strftime`), so
//! they follow the system's time zone. Today's rows show `HH:MM:SS`,
//! older ones the date too; `terminal.timestamps_format` replaces both.

use std::ffi::CString;

/// The time of today's rows.
const TODAY: &core::ffi::CStr = c"%H:%M:%S";
/// The time of rows written on another day.
const OTHER_DAY: &core::ffi::CStr = c"%b %d %H:%M:%S";
/// Longest formatted time kept, in bytes (longer results are dropped).
const MAX_LABEL: usize = 64;

/// How times are written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TimeFormat {
    /// `terminal.timestamps_format`, for every row; `None` is the default
    /// (`HH:MM:SS`, with the date when not today).
    custom: Option<CString>,
}

impl TimeFormat {
    /// The format `terminal.timestamps_format` asks for (`None`: the
    /// default). A format the C library cannot take (with a NUL) is the
    /// default.
    pub fn new(custom: Option<&str>) -> TimeFormat {
        TimeFormat {
            custom: custom.and_then(|f| CString::new(f).ok()),
        }
    }
}

/// A local calendar day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Day {
    year: i32,
    yday: i32,
}

/// Formats row times for a frame: knows today's date, and remembers the
/// last time formatted (rows written in the same second share it).
#[derive(Debug, Default)]
pub struct Labeler {
    today: Option<Day>,
    last: Option<(u32, usize)>,
    buf: String,
}

impl Labeler {
    /// Start a frame drawn at `now` (seconds since the Unix epoch).
    pub fn start(&mut self, now: u32) {
        self.today = local_time(now).map(|tm| day(&tm));
        self.last = None;
        self.buf.clear();
    }

    /// The label of a row written at `time` (seconds since the Unix
    /// epoch; 0 for a row never written, which has none) in `format`.
    pub fn label(&mut self, time: u32, format: &TimeFormat) -> Option<&str> {
        if time == 0 {
            return None;
        }
        if self.last.is_none_or(|(t, _)| t != time) {
            self.buf.clear();
            let tm = local_time(time)?;
            let format = match &format.custom {
                Some(custom) => custom.as_c_str(),
                None if Some(day(&tm)) == self.today => TODAY,
                None => OTHER_DAY,
            };
            let len = strftime(format, &tm, &mut self.buf);
            self.last = Some((time, len));
        }
        let (_, len) = self.last?;
        (len > 0).then_some(self.buf.as_str())
    }
}

fn day(tm: &libc::tm) -> Day {
    Day {
        year: tm.tm_year,
        yday: tm.tm_yday,
    }
}

/// `time` (seconds since the Unix epoch) in the local time zone.
fn local_time(time: u32) -> Option<libc::tm> {
    let t = libc::time_t::from(time);
    // SAFETY: `tm` is plain integers and a pointer, for which all zero
    // bytes are a valid value.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for the call; `localtime_r` is the
    // thread-safe variant and only writes `tm`.
    let ok = unsafe { libc::localtime_r(&t, &mut tm) };
    (!ok.is_null()).then_some(tm)
}

/// Append `tm` written with `format` to `out`; returns how many bytes
/// were appended (0 if the result was empty or too long).
fn strftime(format: &core::ffi::CStr, tm: &libc::tm, out: &mut String) -> usize {
    let mut buf = [0u8; MAX_LABEL];
    // SAFETY: `buf` is valid for `buf.len()` bytes, `format` is
    // NUL-terminated and `tm` is initialized; `strftime` writes at most
    // `buf.len()` bytes and returns 0 when the result does not fit.
    let n = unsafe { libc::strftime(buf.as_mut_ptr().cast(), buf.len(), format.as_ptr(), tm) };
    let text = String::from_utf8_lossy(&buf[..n.min(buf.len())]);
    let text = text.trim();
    out.push_str(text);
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seconds since the epoch of local noon `days_ago` days before
    /// today (so a date change is never a few seconds away).
    fn noon(days_ago: i32) -> u32 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as u32;
        let mut tm = local_time(now).unwrap();
        tm.tm_mday -= days_ago;
        tm.tm_hour = 12;
        tm.tm_min = 0;
        tm.tm_sec = 0;
        tm.tm_isdst = -1;
        // SAFETY: `tm` is a valid, initialized struct for the call.
        let t = unsafe { libc::mktime(&mut tm) };
        u32::try_from(t).unwrap()
    }

    #[test]
    fn todays_rows_show_the_time() {
        let mut labels = Labeler::default();
        labels.start(noon(0));
        let label = labels.label(noon(0) + 61, &TimeFormat::default()).unwrap();
        assert_eq!(label, "12:01:01");
    }

    #[test]
    fn older_rows_show_the_date() {
        let mut labels = Labeler::default();
        labels.start(noon(0));
        let label = labels
            .label(noon(3), &TimeFormat::default())
            .unwrap()
            .to_owned();
        assert!(label.ends_with(" 12:00:00"), "{label}");
        assert_eq!(label.len(), "Dec 12 12:00:00".len(), "{label}");
        assert!(label.starts_with(char::is_alphabetic), "{label}");
    }

    #[test]
    fn rows_never_written_have_no_label() {
        let mut labels = Labeler::default();
        labels.start(noon(0));
        assert_eq!(labels.label(0, &TimeFormat::default()), None);
    }

    #[test]
    fn a_custom_format_is_used_for_every_row() {
        let format = TimeFormat::new(Some("%H:%M"));
        let mut labels = Labeler::default();
        labels.start(noon(0));
        assert_eq!(labels.label(noon(0), &format), Some("12:00"));
        assert_eq!(labels.label(noon(5) + 60, &format), Some("12:01"));
    }

    #[test]
    fn results_that_do_not_fit_or_are_empty_are_dropped() {
        let mut labels = Labeler::default();
        labels.start(noon(0));
        let long = TimeFormat::new(Some(&"%Y".repeat(40)));
        assert_eq!(labels.label(noon(0), &long), None);
        let empty = TimeFormat::new(Some("  "));
        assert_eq!(labels.label(noon(0), &empty), None);
        assert_eq!(TimeFormat::new(Some("a\0b")), TimeFormat::default());
    }

    #[test]
    fn the_same_second_is_formatted_once() {
        let mut labels = Labeler::default();
        labels.start(noon(0));
        let format = TimeFormat::default();
        let first = labels.label(noon(0), &format).unwrap().to_owned();
        assert_eq!(labels.label(noon(0), &format).unwrap(), first);
        assert_ne!(labels.label(noon(0) + 1, &format).unwrap(), first);
    }
}
