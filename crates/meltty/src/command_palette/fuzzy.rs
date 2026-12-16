//! Fuzzy matching for the command palette: the query's characters must
//! appear in the text in order (a subsequence), ignoring case; how well
//! they fit is scored, so the best match comes first.
//!
//! Every matched character scores, more at the start of a word (after a
//! space, `_`, `-`, `:` or a lower-case letter followed by an upper-case
//! one) and most at the start of the text. Characters that follow each
//! other in the text keep the bonus of the run's first character (as in
//! fzf), so "next" stays in one piece in "Next Tab"; gaps between
//! matched characters cost a little, up to a cap, so long titles are not
//! punished for them. The query in one piece scores more, at the start
//! of the text most. "spr" thus prefers "Split Pane Right" to the
//! letters inside "Resize Pane Right", and "top" "Scroll to Top" to
//! "Toggle Pane Zoom". A space in the query also matches
//! `_` and `-`, so "split right" finds `split_right`.
//!
//! A search word that goes with a title ([`Matcher::score_inner`]) is
//! scored as if it followed the title: its start is a word start, not
//! the start of the text, so "zoom" finds the title "Toggle Pane Zoom"
//! before a command that only has "zoom" among its search words.
//!
//! The best alignment is found by dynamic programming over query × text
//! (the gap costs kept linear by running maxima), in buffers the
//! [`Matcher`] keeps between calls. Queries and texts are cut at
//! [`MAX_QUERY`] and [`MAX_TEXT`] characters, so a match never costs more
//! than a fixed amount.

/// Query characters looked at; the rest of a longer query is ignored.
pub const MAX_QUERY: usize = 64;

/// Text characters looked at.
pub const MAX_TEXT: usize = 256;

/// Every matched character.
const MATCH: i32 = 16;
/// The first character of the text.
const BONUS_FIRST: i32 = 14;
/// The first character of a word.
const BONUS_BOUNDARY: i32 = 12;
/// An upper-case letter after a lower-case one (`camelCase`).
const BONUS_CAMEL: i32 = 10;
/// A character right after the previous match, at least (it keeps the
/// bonus of the run's first character when that is more).
const BONUS_CONSECUTIVE: i32 = 5;
/// The bonus of the query's first character counts this many times.
const FIRST_MULTIPLIER: i32 = 2;
/// A gap between two matched characters, each character of it past the
/// first, and the most a gap costs.
const GAP_START: i32 = -3;
const GAP_EXTENSION: i32 = -1;
const MAX_GAP: i32 = -10;
/// Each character before the first match, up to [`MAX_LEADING`].
const LEADING: i32 = -1;
const MAX_LEADING: i32 = 8;
/// The text starts with the query.
pub const BONUS_PREFIX: i32 = 24;
/// The query is in the text in one piece.
const BONUS_CONTIGUOUS: i32 = 16;

/// No match possible in this cell.
const NONE: i32 = i32::MIN / 4;

/// Scores queries against texts, reusing its buffers.
#[derive(Debug, Default, Clone)]
pub struct Matcher {
    /// The query, lower case and normalised.
    query: Vec<char>,
    /// The text, normalised, and the bonus of each position.
    text: Vec<char>,
    bonus: Vec<i32>,
    /// Scores (query × text), the bonus of the run each match ends, and
    /// where the previous query character was matched.
    scores: Vec<i32>,
    runs: Vec<i32>,
    from: Vec<u16>,
}

impl Matcher {
    /// A matcher with empty buffers.
    pub fn new() -> Matcher {
        Matcher::default()
    }

    /// Set the query (cut at [`MAX_QUERY`] characters). An empty query
    /// matches every text with score 0.
    pub fn set_query(&mut self, query: &str) {
        self.query.clear();
        self.query
            .extend(query.chars().take(MAX_QUERY).map(normalise));
    }

    /// Whether the query is empty.
    pub fn is_empty(&self) -> bool {
        self.query.is_empty()
    }

    /// Score `text` against the query; `None` if the query is not a
    /// subsequence of it. The character indexes of the best alignment
    /// replace `positions`.
    pub fn score(&mut self, text: &str, positions: &mut Vec<usize>) -> Option<i32> {
        self.score_text(text, false, positions)
    }

    /// Score `text` as a part of a longer text, after a space (a search
    /// word of a title): its first character has a word start's bonus,
    /// not the text's, characters before the match cost the most they
    /// can, and starting with the query earns nothing extra.
    pub fn score_inner(&mut self, text: &str, positions: &mut Vec<usize>) -> Option<i32> {
        self.score_text(text, true, positions)
    }

    fn score_text(&mut self, text: &str, inner: bool, positions: &mut Vec<usize>) -> Option<i32> {
        positions.clear();
        if self.query.is_empty() {
            return Some(0);
        }
        self.text.clear();
        self.bonus.clear();
        let mut prev: Option<char> = inner.then_some(' ');
        for c in text.chars().take(MAX_TEXT) {
            self.bonus.push(bonus(prev, c));
            self.text.push(normalise(c));
            prev = Some(c);
        }
        let (n, m) = (self.query.len(), self.text.len());
        if !is_subsequence(&self.query, &self.text) {
            return None;
        }
        self.scores.clear();
        self.scores.resize(n * m, NONE);
        self.runs.clear();
        self.runs.resize(n * m, 0);
        self.from.clear();
        self.from.resize(n * m, 0);
        for j in 0..m {
            if self.text[j] == self.query[0] {
                let before = if inner { MAX_LEADING } else { j as i32 };
                let leading = before.min(MAX_LEADING) * LEADING;
                self.scores[j] = MATCH + self.bonus[j] * FIRST_MULTIPLIER + leading;
                self.runs[j] = self.bonus[j];
            }
        }
        for i in 1..n {
            let (row, above) = (i * m, (i - 1) * m);
            // The best previous match with a gap before position j, and
            // where it was: costing as much as its length says, and
            // capped (the better of the two is the gap's real cost).
            let (mut long, mut long_from) = (NONE, 0);
            let (mut capped, mut capped_from) = (NONE, 0);
            for j in i..m {
                if j >= 2 {
                    let k = j - 2;
                    let opened = self.scores[above + k] + GAP_START;
                    if opened >= long + GAP_EXTENSION {
                        (long, long_from) = (opened, k);
                    } else {
                        long += GAP_EXTENSION;
                    }
                    if self.scores[above + k] + MAX_GAP > capped {
                        (capped, capped_from) = (self.scores[above + k] + MAX_GAP, k);
                    }
                }
                if self.text[j] != self.query[i] {
                    continue;
                }
                let bonus = self.bonus[j];
                let run = self.runs[above + j - 1];
                let next = self.scores[above + j - 1] + bonus.max(run).max(BONUS_CONSECUTIVE);
                let (gap, gap_from) = if long >= capped {
                    (long, long_from)
                } else {
                    (capped, capped_from)
                };
                let (best, from, run) = if next >= gap + bonus {
                    // A word start inside a run starts a better one.
                    (next, j - 1, run.max(bonus))
                } else {
                    (gap + bonus, gap_from, bonus)
                };
                if best > NONE / 2 {
                    self.scores[row + j] = best + MATCH;
                    self.runs[row + j] = run;
                    self.from[row + j] = from as u16;
                }
            }
        }
        let last = (n - 1) * m;
        let (end, best) = (0..m)
            .map(|j| (j, self.scores[last + j]))
            .max_by_key(|&(j, s)| (s, std::cmp::Reverse(j)))?;
        if best <= NONE / 2 {
            return None;
        }
        positions.resize(n, 0);
        let mut j = end;
        for i in (0..n).rev() {
            positions[i] = j;
            j = usize::from(self.from[i * m + j]);
        }
        let prefix = !inner && self.text.len() >= n && self.text[..n] == self.query[..];
        let contiguous = positions[n - 1] - positions[0] == n - 1;
        let bonus =
            if prefix { BONUS_PREFIX } else { 0 } + if contiguous { BONUS_CONTIGUOUS } else { 0 };
        Some(best + bonus)
    }
}

/// Lower case, with `_` and `-` as spaces.
fn normalise(c: char) -> char {
    match c {
        '_' | '-' => ' ',
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

/// The bonus of `c` after `prev`.
fn bonus(prev: Option<char>, c: char) -> i32 {
    let Some(prev) = prev else {
        return BONUS_FIRST;
    };
    let separator = |p: char| p.is_whitespace() || matches!(p, '_' | '-' | ':' | '/' | '.' | '(');
    if separator(prev) && !separator(c) {
        BONUS_BOUNDARY
    } else if prev.is_lowercase() && c.is_uppercase() {
        BONUS_CAMEL
    } else {
        0
    }
}

fn is_subsequence(query: &[char], text: &[char]) -> bool {
    let mut rest = text.iter();
    query.iter().all(|q| rest.any(|c| c == q))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(query: &str, text: &str) -> Option<(i32, Vec<usize>)> {
        let mut m = Matcher::new();
        m.set_query(query);
        let mut positions = Vec::new();
        m.score(text, &mut positions).map(|s| (s, positions))
    }

    fn best<'a>(query: &str, texts: &[&'a str]) -> Vec<&'a str> {
        let mut m = Matcher::new();
        m.set_query(query);
        let mut positions = Vec::new();
        let mut scored: Vec<_> = texts
            .iter()
            .filter_map(|t| m.score(t, &mut positions).map(|s| (s, *t)))
            .collect();
        scored.sort_by_key(|&(s, t)| (std::cmp::Reverse(s), t.len()));
        scored.into_iter().map(|(_, t)| t).collect()
    }

    #[test]
    fn a_subsequence_matches_in_any_case() {
        assert!(score("spr", "Split Pane Right").is_some());
        assert!(score("SPR", "split pane right").is_some());
        assert!(score("rps", "Split Pane Right").is_none(), "order counts");
        assert!(score("x", "Split Pane Right").is_none());
        assert_eq!(score("", "anything"), Some((0, vec![])));
    }

    #[test]
    fn word_starts_are_preferred() {
        let (_, positions) = score("spr", "Split Pane Right").unwrap();
        assert_eq!(positions, [0, 1, 11], "a run at the start, then a word");
        let (_, positions) = score("next", "Next Tab").unwrap();
        assert_eq!(positions, [0, 1, 2, 3], "one piece");
        let (_, positions) = score("pr", "Split Pane Right").unwrap();
        assert_eq!(positions, [6, 11], "initials");
        let (_, positions) = score("pr", "Jump to Previous Prompt").unwrap();
        assert_eq!(positions, [8, 9], "a run at a word start");
        let (_, positions) = score("tab", "Go to Tab: vim").unwrap();
        assert_eq!(positions, [6, 7, 8]);
    }

    #[test]
    fn ranking() {
        let titles = [
            "Resize Pane Right",
            "Split Pane Down",
            "Split Pane Right",
            "Jump to Previous Prompt",
            "Next Tab",
            "New Tab",
            "Increase Font Size",
            "Next Pane",
            "Close Tab",
            "Select All",
            "Toggle Copy Mode",
            "Copy",
        ];
        assert_eq!(best("spr", &titles)[0], "Split Pane Right");
        assert_eq!(best("nt", &titles)[0], "New Tab");
        assert_eq!(best("ct", &titles)[0], "Close Tab");
        assert_eq!(best("copy", &titles)[..2], ["Copy", "Toggle Copy Mode"]);
        assert_eq!(best("copy mode", &titles)[0], "Toggle Copy Mode");
        assert_eq!(
            best("split", &titles)[..2],
            ["Split Pane Down", "Split Pane Right"]
        );
        assert_eq!(best("rpr", &titles)[0], "Resize Pane Right");
        let titles = ["Toggle Pane Zoom", "Scroll to Top"];
        assert_eq!(best("top", &titles)[0], "Scroll to Top");
    }

    #[test]
    fn a_space_matches_underscores_and_dashes() {
        let (_, positions) = score("split r", "split_right").unwrap();
        assert_eq!(positions, [0, 1, 2, 3, 4, 5, 6]);
        assert!(score("split_right", "Split Pane Right").is_some());
        assert!(score("split_right", "split-right").is_some());
        assert!(score("a b", "ab").is_none());
    }

    #[test]
    fn a_prefix_scores_more() {
        let (prefix, _) = score("new", "New Tab").unwrap();
        let (inside, _) = score("new", "Open New Tab").unwrap();
        assert!(prefix > inside + BONUS_PREFIX / 2, "{prefix} {inside}");
    }

    #[test]
    fn a_search_word_scores_as_if_it_followed_a_title() {
        let mut m = Matcher::new();
        m.set_query("zoom");
        let mut positions = Vec::new();
        let alone = m.score("zoom", &mut positions).unwrap();
        let inner = m.score_inner("zoom", &mut positions).unwrap();
        assert_eq!(positions, [0, 1, 2, 3]);
        let in_title = m.score("Toggle Pane Zoom", &mut positions).unwrap();
        assert!(alone > in_title, "{alone} {in_title}");
        assert_eq!(inner, in_title, "a word start past the leading cap");
        let long = m.score("Reset Font Size actual size zoom", &mut positions);
        assert_eq!(Some(inner), long, "as in a longer text");
        assert!(m.score_inner("in", &mut positions).is_none());
    }

    #[test]
    fn long_inputs_are_cut() {
        let long = "a".repeat(10_000);
        let (_, positions) = score(&long, &long).unwrap();
        assert_eq!(positions.len(), MAX_QUERY);
        assert!(score("ab", &format!("{}b", "a".repeat(MAX_TEXT))).is_none());
        assert!(score("é", "É").is_some());
    }
}
