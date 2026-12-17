//! A query matched as the command palette matches it, for every list
//! that ranks like the palette: the palette's own lists and the settings
//! window's theme picker.
//!
//! The query is matched fuzzily ([`super::fuzzy`]) against an entry's
//! title, each of its search words and its config name, one at a time
//! (the letters of a match never run from one into the next); a match
//! outside the title scores less. A query of several words also matches
//! word by word, each word in the field that suits it best ("split
//! vertical": the title, then a search word). A title or config name
//! the query spells out exactly scores the most: exact matches come
//! first, then the ones the title starts with, then the rest.

use super::fuzzy::Matcher;

/// How much less a match in an entry's search words scores than one in
/// its title, and one in its config name.
const KEYWORD_PENALTY: i32 = 20;
const NAME_PENALTY: i32 = 8;

/// A query that is the whole title or config name (in any case, `_` and
/// `-` as spaces): more than any other match of the same text, so "nord"
/// finds Nord before Nordfox and "copy" Copy before Toggle Copy Mode.
const BONUS_EXACT: i32 = 32;

/// Most words of a query matched one by one; a query of more words only
/// matches as a whole.
const MAX_WORDS: usize = 8;

/// A query, with the buffers its matching reuses.
#[derive(Debug, Default, Clone)]
pub struct Query {
    /// The whole query.
    whole: Matcher,
    /// The query as [`spelled`] spells text, for exact matches.
    spelled: String,
    /// Each word of a query of several (up to [`MAX_WORDS`]), else none.
    words: Vec<Matcher>,
    scratch: Vec<usize>,
    /// The title characters the words of the query matched.
    word_marks: Vec<usize>,
}

impl Query {
    /// An empty query, which matches everything.
    pub fn new() -> Query {
        Query::default()
    }

    /// Match `query` from now on; spaces at its ends do not count.
    pub fn set(&mut self, query: &str) {
        let query = query.trim();
        self.whole.set_query(query);
        self.spelled.clear();
        self.spelled.extend(spelled(query));
        let words = query.split_whitespace().count();
        let several = (2..=MAX_WORDS).contains(&words);
        self.words
            .resize_with(if several { words } else { 0 }, Matcher::new);
        for (matcher, word) in self.words.iter_mut().zip(query.split_whitespace()) {
            matcher.set_query(word);
        }
    }

    /// Whether the query is empty (everything matches, with score 0).
    pub fn is_empty(&self) -> bool {
        self.whole.is_empty()
    }

    /// The best score of an entry titled `title`, found also by the
    /// search words `keywords` and the config name `name` (empty for
    /// none), or `None` when the query does not match it. The title
    /// characters to mark are appended to `marks`: those of the whole
    /// query in the title, else those of the words found there.
    pub fn score<'k>(
        &mut self,
        title: &str,
        keywords: impl Iterator<Item = &'k str> + Clone,
        name: &str,
        marks: &mut Vec<usize>,
    ) -> Option<i32> {
        let mut best = self.whole.score(title, &mut self.scratch);
        let title_matched = best.is_some();
        if title_matched {
            marks.extend_from_slice(&self.scratch);
        }
        // The keywords as if they followed the title, the name alone.
        let others = keywords
            .map(|k| (k, true, KEYWORD_PENALTY))
            .chain((!name.is_empty()).then_some((name, false, NAME_PENALTY)));
        let field_score = |m: &mut Matcher, field: &str, inner: bool, scratch: &mut Vec<usize>| {
            if inner {
                m.score_inner(field, scratch)
            } else {
                m.score(field, scratch)
            }
        };
        for (field, inner, penalty) in others.clone() {
            if let Some(s) = field_score(&mut self.whole, field, inner, &mut self.scratch) {
                best = best.max(Some(s - penalty));
            }
        }
        let exact = !self.spelled.is_empty()
            && [title, name]
                .iter()
                .any(|field| spelled(field).eq(self.spelled.chars()));
        let bonus = if exact { BONUS_EXACT } else { 0 };
        if self.words.is_empty() {
            return best.map(|s| s + bonus);
        }
        self.word_marks.clear();
        let mut total = Some(0);
        for word in &mut self.words {
            let mut word_best = word.score(title, &mut self.scratch);
            if word_best.is_some() {
                self.word_marks.extend_from_slice(&self.scratch);
            }
            for (field, inner, penalty) in others.clone() {
                if let Some(s) = field_score(word, field, inner, &mut self.scratch) {
                    word_best = word_best.max(Some(s - penalty));
                }
            }
            total = total.zip(word_best).map(|(t, w)| t + w);
            if total.is_none() {
                break;
            }
        }
        if total.is_some() && !title_matched {
            self.word_marks.sort_unstable();
            self.word_marks.dedup();
            marks.extend_from_slice(&self.word_marks);
        }
        best.max(total).map(|s| s + bonus)
    }
}

/// `text` lower case, `_` and `-` as spaces, runs of spaces as one,
/// without spaces at the ends: as a query spells it out exactly.
fn spelled(text: &str) -> impl Iterator<Item = char> + '_ {
    let mut words = text
        .split(|c: char| c.is_whitespace() || c == '_' || c == '-')
        .filter(|w| !w.is_empty());
    let first = words.next();
    first
        .into_iter()
        .flat_map(str::chars)
        .chain(words.flat_map(|w| std::iter::once(' ').chain(w.chars())))
        .flat_map(char::to_lowercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(query: &str, title: &str, keywords: &[&str], name: &str) -> Option<i32> {
        let mut q = Query::new();
        q.set(query);
        q.score(title, keywords.iter().copied(), name, &mut Vec::new())
    }

    #[test]
    fn the_title_scores_more_than_a_search_word_or_the_name() {
        let title = score("zoom", "Zoom", &[], "").unwrap();
        let keyword = score("zoom", "Other", &["zoom"], "").unwrap();
        let name = score("zoom", "Other", &[], "zoom").unwrap();
        assert!(title > name && name > keyword, "{title} {name} {keyword}");
        assert_eq!(score("zoom", "Other", &["in"], "out"), None);
        assert_eq!(score("", "Other", &[], ""), Some(0));
    }

    #[test]
    fn exact_titles_and_names_come_before_prefixes() {
        let exact = score("nord", "Nord", &[], "").unwrap();
        let prefix = score("nord", "Nordfox", &[], "").unwrap();
        assert!(exact > prefix, "{exact} {prefix}");
        let exact = score("one dark", "One Dark", &[], "").unwrap();
        let prefix = score("one dark", "One Dark Darker", &[], "").unwrap();
        assert!(exact > prefix, "{exact} {prefix}");
        let exact = score("split-right", "Split Pane Right", &[], "split_right").unwrap();
        let other = score("split-right", "Split Pane Right", &[], "split_right_x").unwrap();
        assert!(exact > other, "the name, spelled any way: {exact} {other}");
        assert_eq!(spelled(" One_Dark  -x ").collect::<String>(), "one dark x");
    }

    #[test]
    fn words_match_in_the_fields_that_suit_them() {
        assert!(score("split vertical", "Split Pane Right", &["vertical"], "").is_some());
        assert!(score("split nothing", "Split Pane Right", &["vertical"], "").is_none());
        // The letters of one match never run from a field into the next.
        assert!(score("zoomin", "Zoom", &["in"], "").is_none());
    }

    #[test]
    fn the_title_s_matched_characters_are_marked() {
        let mut q = Query::new();
        q.set("pane right");
        let mut marks = Vec::new();
        q.score("Split Pane Right", std::iter::empty(), "", &mut marks);
        assert_eq!(marks, [6, 7, 8, 9, 10, 11, 12, 13, 14, 15], "the whole");
        q.set("right split");
        marks.clear();
        q.score("Split Pane Right", std::iter::empty(), "", &mut marks);
        assert_eq!(marks, [0, 1, 2, 3, 4, 11, 12, 13, 14, 15], "its words");
    }
}
