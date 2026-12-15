//! Progress bars (OSC 9;4): combining the progress of several panes (a
//! tab, a window, the whole app for the Dock), which part of a bar is
//! filled, the animation of indeterminate progress, and a still picture
//! of a bar for the Dock.
//!
//! A tab shows the progress of all its panes as one bar: the most urgent
//! state wins (error, then paused, then normal, then indeterminate) and
//! the percentage is the average of the panes that have one.

use std::time::Duration;

use meltty_term::{Progress, ProgressState, Rgb};

use super::ChromeColors;

/// Time between frames while indeterminate progress is animated.
pub const FRAME: Duration = Duration::from_millis(33);

/// How long the indeterminate segment takes to cross a bar.
pub const PERIOD: Duration = Duration::from_millis(1600);

/// Length of the indeterminate segment, as a fraction of the bar.
const SEGMENT: f32 = 0.3;

/// How urgent a state is: the most urgent one of several panes is shown.
fn urgency(state: ProgressState) -> u8 {
    match state {
        ProgressState::Indeterminate => 0,
        ProgressState::Normal => 1,
        ProgressState::Paused => 2,
        ProgressState::Error => 3,
    }
}

/// The progress of several panes as one: the most urgent state, and the
/// average of the known percentages (none for indeterminate progress).
pub fn aggregate(progress: impl IntoIterator<Item = Progress>) -> Option<Progress> {
    let mut state: Option<ProgressState> = None;
    let (mut sum, mut count) = (0u32, 0u32);
    for p in progress {
        if state.is_none_or(|s| urgency(p.state) > urgency(s)) {
            state = Some(p.state);
        }
        if let Some(percent) = p.percent {
            sum += u32::from(percent.min(100));
            count += 1;
        }
    }
    let state = state?;
    let percent = (state != ProgressState::Indeterminate && count > 0)
        .then(|| u8::try_from((sum + count / 2) / count).unwrap_or(100));
    Some(Progress { state, percent })
}

/// The animation phase (0 to 1) `elapsed` after the animation started.
pub fn phase(elapsed: Duration) -> f32 {
    // Whole milliseconds, so the phase never rounds up to 1.
    let period = PERIOD.as_millis();
    (elapsed.as_millis() % period) as f32 / period as f32
}

/// Whether drawing `progress` needs animation frames.
pub fn animates(progress: Option<Progress>) -> bool {
    progress.is_some_and(|p| p.state == ProgressState::Indeterminate)
}

/// The filled part of a bar, as fractions of its length from its start:
/// the percentage, the whole bar for an error or pause without one, a
/// segment sliding across at `phase` for indeterminate progress.
pub fn fill(progress: Progress, phase: f32) -> (f32, f32) {
    let fraction = |percent: Option<u8>| percent.map_or(1.0, |p| f32::from(p.min(100)) / 100.0);
    match progress.state {
        ProgressState::Normal => (0.0, fraction(progress.percent.or(Some(0)))),
        ProgressState::Error | ProgressState::Paused => (0.0, fraction(progress.percent)),
        ProgressState::Indeterminate => {
            let start = phase.clamp(0.0, 1.0) * (1.0 + SEGMENT) - SEGMENT;
            (start.clamp(0.0, 1.0), (start + SEGMENT).clamp(0.0, 1.0))
        }
    }
}

/// Whether the bar's unfilled part is drawn as a faint track (when the
/// fill is a fraction of something).
pub fn has_track(progress: Progress) -> bool {
    progress.state == ProgressState::Indeterminate || progress.percent.is_some()
}

/// A progress bar as a still picture (the Dock tile): the filled part in
/// whole percents, its colour, and whether the track shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarShape {
    /// Where the filled part starts, 0 to 1.
    pub start: f32,
    /// Where it ends, 0 to 1.
    pub end: f32,
    /// Its colour.
    pub color: Rgb,
    /// Draw the unfilled part as a track.
    pub track: bool,
}

/// `progress` as a still picture: indeterminate progress is a segment in
/// the middle. Rounded to whole percents, so it only changes when a
/// redraw would show it.
pub fn still(progress: Progress, colors: &ChromeColors) -> BarShape {
    let (start, end) = fill(progress, 0.5);
    let percent = |f: f32| (f * 100.0).round() / 100.0;
    BarShape {
        start: percent(start),
        end: percent(end),
        color: color(progress.state, colors),
        track: has_track(progress),
    }
}

/// The colour of a bar in `state`.
pub fn color(state: ProgressState, colors: &ChromeColors) -> Rgb {
    match state {
        ProgressState::Normal | ProgressState::Indeterminate => colors.normal,
        ProgressState::Error => colors.error,
        ProgressState::Paused => colors.paused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(state: ProgressState, percent: Option<u8>) -> Progress {
        Progress { state, percent }
    }

    #[test]
    fn nothing_to_aggregate() {
        assert_eq!(aggregate([]), None);
    }

    #[test]
    fn one_pane_is_shown_as_it_is() {
        for progress in [
            p(ProgressState::Normal, Some(40)),
            p(ProgressState::Error, None),
            p(ProgressState::Paused, Some(70)),
            p(ProgressState::Indeterminate, None),
        ] {
            assert_eq!(aggregate([progress]), Some(progress));
        }
    }

    #[test]
    fn the_most_urgent_state_wins_with_the_average_percentage() {
        let normal = p(ProgressState::Normal, Some(40));
        let indeterminate = p(ProgressState::Indeterminate, None);
        let error = p(ProgressState::Error, Some(81));
        let paused = p(ProgressState::Paused, None);
        assert_eq!(aggregate([indeterminate, normal]), Some(normal));
        assert_eq!(
            aggregate([normal, error, indeterminate]),
            Some(p(ProgressState::Error, Some(61)))
        );
        assert_eq!(
            aggregate([paused, normal]),
            Some(p(ProgressState::Paused, Some(40)))
        );
        assert_eq!(
            aggregate([indeterminate, indeterminate]),
            Some(indeterminate)
        );
        assert_eq!(
            aggregate([paused, error]),
            Some(p(ProgressState::Error, Some(81)))
        );
    }

    #[test]
    fn determinate_bars_fill_their_percentage() {
        assert_eq!(fill(p(ProgressState::Normal, Some(40)), 0.0), (0.0, 0.4));
        assert_eq!(fill(p(ProgressState::Normal, None), 0.0), (0.0, 0.0));
        assert_eq!(fill(p(ProgressState::Error, Some(25)), 0.5), (0.0, 0.25));
        assert_eq!(fill(p(ProgressState::Error, None), 0.5), (0.0, 1.0));
        assert_eq!(fill(p(ProgressState::Paused, None), 0.0), (0.0, 1.0));
        assert_eq!(fill(p(ProgressState::Normal, Some(250)), 0.0), (0.0, 1.0));
    }

    #[test]
    fn indeterminate_bars_slide_a_segment_across() {
        let bar = p(ProgressState::Indeterminate, None);
        let (start, end) = fill(bar, 0.0);
        assert_eq!((start, end), (0.0, 0.0), "enters from the left");
        let (start, end) = fill(bar, 0.5);
        assert!((start - 0.35).abs() < 1e-6 && (end - 0.65).abs() < 1e-6);
        let (start, end) = fill(bar, 1.0);
        assert!(start > 0.9999 && end == 1.0, "leaves on the right");
        let mut last = -1.0;
        for i in 0..=10 {
            let (start, end) = fill(bar, i as f32 / 10.0);
            assert!(start >= last && start <= end && (0.0..=1.0).contains(&end));
            last = start;
        }
    }

    #[test]
    fn only_indeterminate_progress_animates() {
        assert!(animates(Some(p(ProgressState::Indeterminate, None))));
        assert!(!animates(Some(p(ProgressState::Normal, Some(3)))));
        assert!(!animates(None));
    }

    #[test]
    fn the_phase_wraps_every_period() {
        assert_eq!(phase(Duration::ZERO), 0.0);
        assert!((phase(PERIOD / 2) - 0.5).abs() < 1e-6);
        assert!(phase(PERIOD * 3 + PERIOD / 4) - 0.25 < 1e-6);
        assert!((0.0..1.0).contains(&phase(Duration::from_secs(1_000_000))));
    }

    #[test]
    fn still_pictures_round_to_whole_percents() {
        let colors = ChromeColors::new(&meltty_config::Config::default());
        let shape = still(p(ProgressState::Normal, Some(40)), &colors);
        assert_eq!(
            shape,
            BarShape {
                start: 0.0,
                end: 0.4,
                color: colors.normal,
                track: true
            }
        );
        let shape = still(p(ProgressState::Indeterminate, None), &colors);
        assert_eq!((shape.start, shape.end), (0.35, 0.65));
        let shape = still(p(ProgressState::Error, None), &colors);
        assert_eq!((shape.start, shape.end, shape.track), (0.0, 1.0, false));
        assert_eq!(shape.color, colors.error);
    }

    #[test]
    fn tracks_show_where_the_bar_ends() {
        assert!(has_track(p(ProgressState::Normal, Some(1))));
        assert!(has_track(p(ProgressState::Indeterminate, None)));
        assert!(!has_track(p(ProgressState::Error, None)));
    }
}
