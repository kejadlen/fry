//! fzy's match test, score, and match positions, plus substring search.
//!
//! Queries and labels are bytes, compared ignoring ASCII case
//! (`docs/adr/2026-12-26-byte-matching.md`).
//!
//! The fuzzy matcher is a port of `src/match.c`, `src/bonus.h`, and the
//! scoring constants in `src/config.def.h` from fzy
//! (<https://github.com/jhawthorn/fzy>), used under fzy's license:
//!
//! > The MIT License (MIT)
//! >
//! > Copyright (c) 2014 John Hawthorn
//! >
//! > Permission is hereby granted, free of charge, to any person obtaining a
//! > copy of this software and associated documentation files (the
//! > "Software"), to deal in the Software without restriction, including
//! > without limitation the rights to use, copy, modify, merge, publish,
//! > distribute, sublicense, and/or sell copies of the Software, and to permit
//! > persons to whom the Software is furnished to do so, subject to the
//! > following conditions:
//! >
//! > The above copyright notice and this permission notice shall be included
//! > in all copies or substantial portions of the Software.
//! >
//! > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
//! > OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
//! > MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
//! > NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
//! > DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
//! > OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
//! > USE OR OTHER DEALINGS IN THE SOFTWARE.

use std::ops::Range;

const SCORE_GAP_LEADING: f64 = -0.005;
const SCORE_GAP_TRAILING: f64 = -0.005;
const SCORE_GAP_INNER: f64 = -0.01;
const SCORE_MATCH_CONSECUTIVE: f64 = 1.0;
const SCORE_MATCH_SLASH: f64 = 0.9;
const SCORE_MATCH_WORD: f64 = 0.8;
const SCORE_MATCH_CAPITAL: f64 = 0.7;
const SCORE_MATCH_DOT: f64 = 0.6;

/// The longest label, in bytes, that fzy scores.
const MATCH_MAX_LEN: usize = 1024;

/// Fuzzy matches `query` against `label` and returns fzy's score, or `None` if
/// the query's bytes don't all appear in the label in order.
///
/// Higher is better, and [`f64::total_cmp`] orders scores. A query as long as
/// the label it matches scores [`f64::INFINITY`]. An empty query, and any
/// match in a label over 1024 bytes, scores [`f64::NEG_INFINITY`].
pub fn score(query: &[u8], label: &[u8]) -> Option<f64> {
    if !is_subsequence(query, label) {
        return None;
    }

    Some(match Shape::of(query, label) {
        Shape::Unscored => f64::NEG_INFINITY,
        Shape::Whole => f64::INFINITY,
        Shape::Partial => {
            // Nothing before the first query byte's first match can score.
            let start = query.first().and_then(|&byte| find(byte, label));
            let start = start.unwrap_or_default();
            let mut cells = vec![Cell::NO_MATCH; label.len().saturating_sub(start)];
            for (row, &byte) in query.iter().enumerate() {
                fill_row(label, start, &mut cells, byte, Row::of(row, query));
            }
            cells.last().map_or(f64::NEG_INFINITY, |cell| cell.best)
        }
    })
}

/// The byte offsets in `label` that fzy highlights for a fuzzy match of
/// `query`, in increasing order, one for each query byte. `None` if the label
/// doesn't match.
///
/// As in fzy, a label over 1024 bytes matches without any positions.
///
/// These are fzy's choices, which aren't always an alignment that earns the
/// [`score`]: its backtrace can pick an earlier byte than the best one.
pub fn positions(query: &[u8], label: &[u8]) -> Option<Vec<usize>> {
    if !is_subsequence(query, label) {
        return None;
    }

    Some(match Shape::of(query, label) {
        Shape::Unscored => Vec::new(),
        Shape::Whole => (0..label.len()).collect(),
        Shape::Partial => backtrace(query, label),
    })
}

/// The first place `query` appears contiguously in `label`, as a range of byte
/// offsets. An empty query is found at the start.
pub fn exact(query: &[u8], label: &[u8]) -> Option<Range<usize>> {
    let start = memchr::memmem::find(&label.to_ascii_lowercase(), &query.to_ascii_lowercase())?;

    Some(start..start.saturating_add(query.len()))
}

/// fzy's `has_match`, except that an uppercase query byte also matches its
/// lowercase form.
fn is_subsequence(query: &[u8], label: &[u8]) -> bool {
    let mut rest = label;

    query.iter().all(|&byte| {
        let found = find(byte, rest);
        if let Some(at) = found {
            rest = rest.get(at.saturating_add(1)..).unwrap_or_default();
        }
        found.is_some()
    })
}

/// The first place `byte` appears in `label`, in either case.
fn find(byte: u8, label: &[u8]) -> Option<usize> {
    memchr::memchr2(byte.to_ascii_lowercase(), byte.to_ascii_uppercase(), label)
}

/// The cases fzy settles by length alone, for a label that matches.
enum Shape {
    /// An empty query, or a label too long to score.
    Unscored,
    /// The query and label are equal, ignoring case.
    Whole,
    /// Scoring has to choose where the query bytes go.
    Partial,
}

impl Shape {
    fn of(query: &[u8], label: &[u8]) -> Self {
        if query.is_empty() || label.len() > MATCH_MAX_LEN {
            Self::Unscored
        } else if query.len() == label.len() {
            Self::Whole
        } else {
            Self::Partial
        }
    }
}

/// The scores for the query up to one byte and the label up to one column.
#[derive(Clone, Copy)]
struct Cell {
    /// The best score with this query byte matched at this column (fzy's `D`).
    ending: f64,
    /// The best score with this query byte matched at or before this column
    /// (fzy's `M`).
    best: f64,
}

impl Cell {
    const NO_MATCH: Self = Self {
        ending: f64::NEG_INFINITY,
        best: f64::NEG_INFINITY,
    };
}

/// Where a query byte falls, which decides how its row is scored.
#[derive(Clone, Copy)]
struct Row {
    first: bool,
    last: bool,
}

impl Row {
    fn of(index: usize, query: &[u8]) -> Self {
        Self {
            first: index == 0,
            last: index.saturating_add(1) == query.len(),
        }
    }
}

/// The reward for matching `byte` when it follows `previous`.
fn bonus(previous: u8, byte: u8) -> f64 {
    if !byte.is_ascii_alphanumeric() {
        return 0.0;
    }

    match previous {
        b'/' => SCORE_MATCH_SLASH,
        b'-' | b'_' | b' ' => SCORE_MATCH_WORD,
        b'.' => SCORE_MATCH_DOT,
        b'a'..=b'z' if byte.is_ascii_uppercase() => SCORE_MATCH_CAPITAL,
        _ => 0.0,
    }
}

/// fzy's `match_row`: turns the previous query byte's row into this one's, in
/// place. The first cell is for the label's byte at `start`.
fn fill_row(label: &[u8], start: usize, cells: &mut [Cell], wanted: u8, row: Row) {
    let wanted = wanted.to_ascii_lowercase();
    let gap = if row.last {
        SCORE_GAP_TRAILING
    } else {
        SCORE_GAP_INNER
    };
    // The previous row's cell one column to the left.
    let mut diagonal = Cell::NO_MATCH;
    let mut best = f64::NEG_INFINITY;
    // The start of a label counts as the start of a path component.
    let mut previous = start
        .checked_sub(1)
        .and_then(|before| label.get(before))
        .copied()
        .unwrap_or(b'/');

    for ((index, &byte), cell) in label.iter().enumerate().skip(start).zip(cells) {
        let ending = if byte.to_ascii_lowercase() != wanted {
            f64::NEG_INFINITY
        } else if row.first {
            // Multiplied rather than summed, to round as fzy does.
            index as f64 * SCORE_GAP_LEADING + bonus(previous, byte)
        } else {
            // A consecutive match earns its own score instead of the bonus.
            f64::max(
                diagonal.best + bonus(previous, byte),
                diagonal.ending + SCORE_MATCH_CONSECUTIVE,
            )
        };
        best = f64::max(ending, best + gap);
        diagonal = std::mem::replace(cell, Cell { ending, best });
        previous = byte;
    }
}

/// fzy's `match_positions` backtrace. It needs every row, so it takes memory
/// in proportion to the two lengths multiplied, which [`MATCH_MAX_LEN`] bounds.
fn backtrace(query: &[u8], label: &[u8]) -> Vec<usize> {
    let mut cells = vec![Cell::NO_MATCH; label.len()];
    let rows: Vec<Vec<Cell>> = query
        .iter()
        .enumerate()
        .map(|(row, &byte)| {
            fill_row(label, 0, &mut cells, byte, Row::of(row, query));
            cells.clone()
        })
        .collect();

    let mut positions = Vec::with_capacity(query.len());
    // Each position must come before the one found for the next query byte.
    let mut end = label.len();
    let mut consecutive = false;
    for (index, row) in rows.iter().enumerate().rev() {
        // Of several equally good places, fzy takes the latest.
        let found = row.iter().enumerate().take(end).rfind(|(_, cell)| {
            cell.ending != f64::NEG_INFINITY && (consecutive || cell.ending == cell.best)
        });

        let Some((at, cell)) = found else {
            unreachable!("a matching label has a place for each query byte");
        };
        // If this score came from a consecutive match, the query byte
        // before has to be at the column before.
        consecutive = index
            .checked_sub(1)
            .zip(at.checked_sub(1))
            .and_then(|(above, left)| rows.get(above)?.get(left))
            .is_some_and(|diagonal| cell.best == diagonal.ending + SCORE_MATCH_CONSECUTIVE);
        positions.push(at);
        end = at;
    }
    positions.reverse();

    positions
}

#[cfg(test)]
mod tests {
    use hegel::TestCase;
    use hegel::generators::booleans;
    use hegel::generators::sampled_from;
    use hegel::generators::vecs;

    use super::*;

    const LEADING: f64 = SCORE_GAP_LEADING;
    const TRAILING: f64 = SCORE_GAP_TRAILING;
    const INNER: f64 = SCORE_GAP_INNER;
    const CONSECUTIVE: f64 = SCORE_MATCH_CONSECUTIVE;

    fn scored(query: &str, label: &str) -> f64 {
        score(query.as_bytes(), label.as_bytes()).unwrap()
    }

    fn found(query: &str, label: &str) -> Vec<usize> {
        positions(query.as_bytes(), label.as_bytes()).unwrap()
    }

    #[track_caller]
    fn assert_score(query: &str, label: &str, expected: f64) {
        let actual = scored(query, label);
        assert!(
            (actual - expected).abs() < 1e-6,
            "{query:?} in {label:?} scored {actual}, not {expected}"
        );
    }

    // The cases from fzy's test/test_match.c.

    #[test]
    fn matches_a_subsequence() {
        for (query, label) in [
            ("a", "a"),
            ("a", "ab"),
            ("a", "ba"),
            ("abc", "a|b|c"),
            ("", ""),
            ("", "a"),
        ] {
            assert!(score(query.as_bytes(), label.as_bytes()).is_some());
            assert!(positions(query.as_bytes(), label.as_bytes()).is_some());
        }
    }

    #[test]
    fn rejects_anything_else() {
        for (query, label) in [("a", ""), ("a", "b"), ("ass", "tags"), ("aa", "a")] {
            assert_eq!(score(query.as_bytes(), label.as_bytes()), None);
            assert_eq!(positions(query.as_bytes(), label.as_bytes()), None);
        }
    }

    #[test]
    fn prefers_starts_of_words() {
        assert!(scored("amor", "app/models/order") > scored("amor", "app/models/zrder"));
    }

    #[test]
    fn prefers_consecutive_letters() {
        assert!(scored("amo", "app/m/foo") < scored("amo", "app/models/foo"));
    }

    #[test]
    fn prefers_contiguous_over_a_letter_following_a_period() {
        assert!(scored("gemfil", "Gemfile.lock") < scored("gemfil", "Gemfile"));
    }

    #[test]
    fn prefers_shorter_matches() {
        assert!(scored("abce", "abcdef") > scored("abce", "abc de"));
        assert!(scored("abc", "    a b c ") > scored("abc", " a  b  c "));
        assert!(scored("abc", " a b c    ") > scored("abc", " a  b  c "));
    }

    #[test]
    fn prefers_shorter_candidates() {
        assert!(scored("test", "tests") > scored("test", "testing"));
    }

    #[test]
    fn prefers_the_start_of_the_candidate() {
        assert!(scored("test", "testing") > scored("test", "/testing"));
    }

    #[test]
    fn scores_a_whole_match_highest() {
        assert_eq!(scored("abc", "abc"), f64::INFINITY);
        assert_eq!(scored("aBc", "abC"), f64::INFINITY);
    }

    #[test]
    fn scores_an_empty_query_lowest() {
        for label in ["", "a", "bb"] {
            assert_eq!(scored("", label), f64::NEG_INFINITY);
            assert_eq!(found("", label), Vec::<usize>::new());
        }
    }

    #[test]
    fn scores_gaps() {
        assert_score("a", "*a", LEADING);
        assert_score("a", "*ba", LEADING * 2.0);
        assert_score("a", "**a*", LEADING * 2.0 + TRAILING);
        assert_score("a", "**a**", LEADING * 2.0 + TRAILING * 2.0);
        assert_score("aa", "**aa**", LEADING * 2.0 + CONSECUTIVE + TRAILING * 2.0);
        assert_score("aa", "**a*a**", LEADING * 2.0 + INNER + TRAILING * 2.0);
    }

    #[test]
    fn scores_consecutive_matches() {
        assert_score("aa", "*aa", LEADING + CONSECUTIVE);
        assert_score("aaa", "*aaa", LEADING + CONSECUTIVE * 2.0);
        assert_score("aaa", "*a*aa", LEADING + INNER + CONSECUTIVE);
    }

    #[test]
    fn scores_a_match_after_a_slash() {
        assert_score("a", "/a", LEADING + SCORE_MATCH_SLASH);
        assert_score("a", "*/a", LEADING * 2.0 + SCORE_MATCH_SLASH);
        assert_score(
            "aa",
            "a/aa",
            LEADING * 2.0 + SCORE_MATCH_SLASH + CONSECUTIVE,
        );
    }

    #[test]
    fn scores_a_capital() {
        assert_score("a", "bA", LEADING + SCORE_MATCH_CAPITAL);
        assert_score("a", "baA", LEADING * 2.0 + SCORE_MATCH_CAPITAL);
        assert_score(
            "aa",
            "baAa",
            LEADING * 2.0 + SCORE_MATCH_CAPITAL + CONSECUTIVE,
        );
    }

    #[test]
    fn scores_a_match_after_a_dot() {
        assert_score("a", ".a", LEADING + SCORE_MATCH_DOT);
        assert_score("a", "*a.a", LEADING * 3.0 + SCORE_MATCH_DOT);
    }

    #[test]
    fn positions_prefer_consecutive_letters() {
        assert_eq!(found("amo", "app/models/foo"), [0, 4, 5]);
    }

    #[test]
    fn positions_prefer_starts_of_words() {
        assert_eq!(found("amor", "app/models/order"), [0, 4, 11, 12]);
    }

    #[test]
    fn positions_without_bonuses() {
        assert_eq!(found("as", "tags"), [1, 3]);
        assert_eq!(found("as", "examples.txt"), [2, 7]);
    }

    #[test]
    fn positions_choose_among_starts_of_words() {
        assert_eq!(found("abc", "a/a/b/c/c"), [2, 4, 6]);
    }

    #[test]
    fn positions_of_a_whole_match() {
        assert_eq!(found("foo", "foo"), [0, 1, 2]);
    }

    // fry's own cases.

    /// Only the alignment [1, 2, 3] earns this score. fzy reports [0, 2, 3].
    #[test]
    fn positions_keep_fzys_backtrace_where_it_misses_the_best() {
        assert_score("bba", "bbba", LEADING + CONSECUTIVE * 2.0);
        assert_eq!(found("bba", "bbba"), [0, 2, 3]);
    }

    #[test]
    fn bonuses_follow_fzys_table() {
        for (previous, expected) in [
            (b'/', SCORE_MATCH_SLASH),
            (b'-', SCORE_MATCH_WORD),
            (b'_', SCORE_MATCH_WORD),
            (b' ', SCORE_MATCH_WORD),
            (b'.', SCORE_MATCH_DOT),
            (b'a', 0.0),
            (b'A', 0.0),
            (b'1', 0.0),
            (b'*', 0.0),
        ] {
            assert_eq!(bonus(previous, b'x'), expected);
            assert_eq!(bonus(previous, b'7'), expected);
            assert_eq!(bonus(previous, b'*'), 0.0);
        }
        assert_eq!(bonus(b'a', b'X'), SCORE_MATCH_CAPITAL);
        assert_eq!(bonus(b'1', b'X'), 0.0);
    }

    #[test]
    fn ignores_ascii_case_on_both_sides() {
        assert_eq!(found("FB", "foo_bar"), [0, 4]);
        assert_eq!(found("fb", "FOO_BAR"), [0, 4]);
        assert_eq!(scored("FB", "foo_bar"), scored("fb", "foo_bar"));
        assert_eq!(exact(b"O_b", b"foo_Bar"), Some(2..5));
    }

    #[test]
    fn other_bytes_match_only_themselves() {
        assert_eq!(score("é".as_bytes(), "É".as_bytes()), None);
        assert_eq!(exact("é".as_bytes(), "É".as_bytes()), None);
        assert_eq!(positions(b"\xff", b"a\xff\0"), Some(vec![1]));
        assert_eq!(exact(b"\xff\0", b"a\xff\0"), Some(1..3));
    }

    #[test]
    fn exact_finds_the_first_occurrence() {
        assert_eq!(exact(b"ab", b"xabab"), Some(1..3));
        assert_eq!(exact(b"", b"xa"), Some(0..0));
        assert_eq!(exact(b"", b""), Some(0..0));
        assert_eq!(exact(b"ab", b"a_b"), None);
        assert_eq!(exact(b"ab", b"a"), None);
    }

    #[test]
    fn scores_labels_up_to_fzys_limit() {
        let longest = format!("{}b", "a".repeat(MATCH_MAX_LEN - 1));
        assert!(scored("b", &longest).is_finite());
        assert_eq!(found("b", &longest), [MATCH_MAX_LEN - 1]);
        assert_eq!(scored(&longest, &longest), f64::INFINITY);
        assert_eq!(found(&longest, &longest).len(), MATCH_MAX_LEN);

        let too_long = format!("a{longest}");
        assert_eq!(scored("b", &too_long), f64::NEG_INFINITY);
        assert_eq!(found("b", &too_long), Vec::<usize>::new());
        assert_eq!(scored(&too_long, &too_long), f64::NEG_INFINITY);
    }

    #[test]
    fn handles_very_long_labels() {
        let label = vec![b'a'; 4 << 20];
        let query = vec![b'a'; 1 << 20];

        assert_eq!(score(&query, &label), Some(f64::NEG_INFINITY));
        assert_eq!(positions(&query, &label), Some(Vec::new()));
        assert_eq!(exact(&query, &label), Some(0..query.len()));
    }

    /// A few bytes of each kind that matching or scoring treats differently,
    /// so that random strings often match.
    #[hegel::composite]
    fn bytes(tc: &TestCase, max: usize) -> Vec<u8> {
        let alphabet = b"abAB1/-_ .\xc3\0".to_vec();

        tc.draw(vecs(sampled_from(alphabet)).max_size(max))
    }

    /// A label and a query that matches it.
    #[hegel::composite]
    fn matching(tc: &TestCase) -> (Vec<u8>, Vec<u8>) {
        let label = tc.draw(bytes(40));
        let mut query = Vec::new();
        for &byte in &label {
            if tc.draw(booleans()) {
                query.push(if tc.draw(booleans()) {
                    byte.to_ascii_uppercase()
                } else {
                    byte.to_ascii_lowercase()
                });
            }
        }

        (query, label)
    }

    #[hegel::test(test_cases = 1000)]
    fn positions_increase_and_spell_the_query(tc: TestCase) {
        let (query, label) = tc.draw(matching());

        let positions = positions(&query, &label).unwrap();

        if query.is_empty() {
            assert_eq!(positions, Vec::<usize>::new());
        } else {
            assert!(positions.is_sorted_by(|a, b| a < b));
            let spelled: Vec<u8> = positions.iter().map(|&at| label[at]).collect();
            assert!(spelled.eq_ignore_ascii_case(&query));
        }
    }

    #[hegel::test(test_cases = 1000)]
    fn a_nonempty_match_has_a_score(tc: TestCase) {
        let (query, label) = tc.draw(matching());

        let score = score(&query, &label).unwrap();

        assert_eq!(score == f64::NEG_INFINITY, query.is_empty());
    }

    #[hegel::test(test_cases = 1000)]
    fn matching_agrees_with_a_naive_subsequence_test(tc: TestCase) {
        let query = tc.draw(bytes(4));
        let label = tc.draw(bytes(12));
        let mut rest = label.iter();
        let expected = query
            .iter()
            .all(|byte| rest.any(|other| other.eq_ignore_ascii_case(byte)));

        assert_eq!(score(&query, &label).is_some(), expected);
        assert_eq!(positions(&query, &label).is_some(), expected);
    }

    #[hegel::test(test_cases = 1000)]
    fn score_is_the_best_of_every_alignment(tc: TestCase) {
        let query = tc.draw(bytes(4));
        let label = tc.draw(bytes(10));
        tc.assume(!query.is_empty() && query.len() < label.len());

        let expected = best_alignment(&query, &label, None, 0);

        match score(&query, &label) {
            Some(actual) => assert!((actual - expected).abs() < 1e-9),
            None => assert_eq!(expected, f64::NEG_INFINITY),
        }
    }

    /// Exactly the same, since the least difference in rounding could reorder
    /// hits.
    #[hegel::test(test_cases = 1000)]
    fn score_is_the_same_as_from_the_whole_table(tc: TestCase) {
        let (query, label) = tc.draw(matching());
        tc.assume(!query.is_empty() && query.len() < label.len());

        let mut cells = vec![Cell::NO_MATCH; label.len()];
        for (row, &byte) in query.iter().enumerate() {
            fill_row(&label, 0, &mut cells, byte, Row::of(row, &query));
        }

        let whole = cells.last().unwrap().best;
        assert_eq!(score(&query, &label).unwrap().to_bits(), whole.to_bits());
    }

    /// fzy's scoring rules applied to each way of placing `query` in `label`
    /// after `previous`, one placement at a time.
    fn best_alignment(query: &[u8], label: &[u8], previous: Option<usize>, from: usize) -> f64 {
        let Some((byte, rest)) = query.split_first() else {
            let last = previous.unwrap();
            return (label.len() - 1 - last) as f64 * TRAILING;
        };

        (from..label.len())
            .filter(|&at| label[at].eq_ignore_ascii_case(byte))
            .map(|at| {
                let before = if at == 0 { b'/' } else { label[at - 1] };
                let step = match previous {
                    None => at as f64 * LEADING + bonus(before, label[at]),
                    Some(last) if last + 1 == at => CONSECUTIVE,
                    Some(last) => (at - last - 1) as f64 * INNER + bonus(before, label[at]),
                };
                step + best_alignment(rest, label, Some(at), at + 1)
            })
            .fold(f64::NEG_INFINITY, f64::max)
    }

    #[hegel::test(test_cases = 1000)]
    fn exact_agrees_with_a_naive_search(tc: TestCase) {
        let query = tc.draw(bytes(3));
        let label = tc.draw(bytes(12));
        let expected = (0..=label.len())
            .map(|start| start..start + query.len())
            .find(|range| {
                label
                    .get(range.clone())
                    .is_some_and(|found| found.eq_ignore_ascii_case(&query))
            });

        assert_eq!(exact(&query, &label), expected);
    }
}
