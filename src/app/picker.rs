//! fry's state, and how each event changes it. No IO happens here.

use unicode_segmentation::UnicodeSegmentation as _;

use crate::app::Options;
use crate::app::candidates::Candidates;
use crate::candidate::Chunk;
use crate::candidate::delimiter;
use crate::preview;
use crate::search;
use crate::search::Hit;
use crate::search::Request;
use crate::search::Response;
use crate::search::Search;
use crate::ui::AcceptKey;
use crate::ui::Action;
use crate::ui::Layout;
use crate::ui::PreviewPosition;
use crate::ui::Row;
use crate::ui::Size;
use crate::ui::View;

/// How fry ended without an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// One or more records were accepted.
    Accepted {
        /// What to write, delimiters included.
        output: Vec<u8>,
        /// Each record's value, in output order.
        values: Vec<Vec<u8>>,
    },
    /// The user accepted when nothing matched or was selected.
    NoMatch,
    /// The user aborted, or a signal asked fry to exit.
    Aborted,
}

/// What the event loop has to do next.
#[derive(Debug)]
pub(crate) enum Step {
    Search(Request),
    Finish(Outcome),
}

#[derive(Debug)]
pub(crate) struct Picker {
    options: Options,
    search: Search,
    candidates: Candidates,

    query: String,
    /// Goes up each time the query changes.
    generation: u64,
    /// The generation `hits` belongs to. While it trails `generation`, the list
    /// shows the previous query's hits.
    hits_generation: u64,
    hits: Vec<Hit>,
    /// Keys pressed while `hits` trailed the query. Those that move, select, or
    /// accept were meant for the new query's hits, so they wait for those. Edits
    /// only wait behind a key that selects.
    deferred: Vec<Action>,

    /// The index in `hits` of the highlighted record, if there are any hits.
    highlighted: usize,
    /// Whether the user moved the highlight since the query last changed. If
    /// so it stays on its record as better matches stream in, and otherwise it
    /// stays on the best match.
    moved: bool,
    /// The index in `hits` of the first record on screen.
    offset: usize,
    /// The ids of the selected records, in the order they were selected. They
    /// stay selected whether or not they match the query.
    selected: Vec<usize>,

    position: PreviewPosition,
    layout: Layout,
    /// The record the preview was last asked to show.
    previewed: Option<usize>,
    preview: Vec<u8>,
}

impl Picker {
    pub(crate) fn new(options: Options, size: Size) -> Self {
        let position = match options.preview {
            Some(_) => PreviewPosition::default(),
            None => PreviewPosition::Hidden,
        };

        Self {
            search: options.search(),
            candidates: Candidates::default(),
            query: options.query.clone(),
            generation: 0,
            hits_generation: 0,
            hits: Vec::new(),
            deferred: Vec::new(),
            highlighted: 0,
            moved: false,
            offset: 0,
            selected: Vec::new(),
            position,
            layout: Layout::new(size, options.header.is_some(), position),
            previewed: None,
            preview: Vec::new(),
            options,
        }
    }

    /// Takes in a batch of input, and returns the search to run for it.
    pub(crate) fn add(&mut self, chunk: Chunk) -> Request {
        Request {
            generation: self.generation,
            query: self.query.clone().into_bytes(),
            first_id: self.candidates.push(chunk.clone()),
            chunks: vec![chunk],
        }
    }

    /// Takes in the hits of a search, and applies the keys that waited for them.
    pub(crate) fn found(&mut self, response: Response) -> Option<Step> {
        if response.generation != self.generation {
            return None;
        }

        if self.is_behind() {
            self.hits_generation = response.generation;
            self.hits = response.hits;
            self.highlighted = 0;
            self.moved = false;
            self.offset = 0;

            // Only the last step matters. A later search replaces an earlier
            // one, and an accept key is always the last one deferred.
            let mut step = None;
            for action in std::mem::take(&mut self.deferred) {
                step = self.act(action).or(step);
            }
            return step;
        }

        let kept = self.highlighted_id().filter(|_| self.moved);
        search::merge(&mut self.hits, response.hits);
        if let Some(id) = kept {
            let index = self.hits.iter().position(|hit| hit.id == id);
            self.highlighted = index.unwrap_or_default();
        }
        None
    }

    pub(crate) fn act(&mut self, action: Action) -> Option<Step> {
        match action {
            Action::Abort => Some(Step::Finish(Outcome::Aborted)),
            Action::CyclePreview => {
                if self.options.preview.is_some() {
                    self.position = self.position.next();
                    self.resize(self.layout.size);
                }
                None
            }
            // The event loop asks the terminal for its size.
            Action::Resize => None,
            Action::ToggleDown | Action::ToggleUp if !self.options.multi => None,
            // The user is done, and only waiting for the hits.
            _ if matches!(self.deferred.last(), Some(Action::Accept(_))) => None,
            // Editing now would drop the hits that a waiting key selects from.
            _ if self
                .deferred
                .iter()
                .any(|key| matches!(key, Action::ToggleDown | Action::ToggleUp)) =>
            {
                self.deferred.push(action);
                None
            }
            Action::Insert(c) => self.edit(|query| query.push(c)),
            Action::DeleteChar => self.edit(|query| {
                let last = query.grapheme_indices(true).next_back();
                query.truncate(last.map_or(0, |(start, _)| start));
            }),
            Action::DeleteWord => self.edit(|query| {
                let rest = query
                    .trim_end()
                    .trim_end_matches(|c: char| !c.is_whitespace());
                query.truncate(rest.len());
            }),
            Action::ClearQuery => self.edit(String::clear),
            // The rest are about the hits.
            _ if self.is_behind() => {
                self.deferred.push(action);
                None
            }
            Action::Up => {
                self.highlight(self.highlighted.saturating_sub(1));
                None
            }
            Action::Down => {
                self.highlight(self.highlighted.saturating_add(1));
                None
            }
            Action::PageUp => {
                self.highlight(self.highlighted.saturating_sub(self.page()));
                None
            }
            Action::PageDown => {
                self.highlight(self.highlighted.saturating_add(self.page()));
                None
            }
            Action::ToggleDown => {
                self.toggle();
                self.act(Action::Down)
            }
            Action::ToggleUp => {
                self.toggle();
                self.act(Action::Up)
            }
            Action::Accept(key) => Some(Step::Finish(self.accept(key))),
        }
    }

    pub(crate) fn resize(&mut self, size: Size) {
        self.layout = Layout::new(size, self.options.header.is_some(), self.position);
    }

    /// The id and value of the record whose preview should be running, if any.
    /// Output for any other record is dropped from now on.
    pub(crate) fn preview_target(&mut self) -> Option<(usize, &[u8])> {
        self.previewed = self
            .highlighted_id()
            .filter(|_| self.layout.preview.is_some());
        let Some(id) = self.previewed else {
            self.preview.clear();
            return None;
        };

        let candidate = self.candidates.get(id)?;
        Some((id, candidate.value()))
    }

    /// Takes in preview output. The last preview stays on screen until the next
    /// one starts, so moving through the list doesn't make the pane flicker.
    pub(crate) fn previewed(&mut self, output: preview::Output) {
        if self.previewed != Some(output.id) {
            return;
        }
        match output.event {
            preview::Event::Started => self.preview.clear(),
            preview::Event::Bytes(bytes) => self.preview.extend(bytes),
        }
    }

    /// Passes the screen's contents to `draw`.
    pub(crate) fn draw<T>(&mut self, draw: impl FnOnce(&Layout, &View) -> T) -> T {
        // Don't leave rows blank at the bottom while records are hidden above.
        let last_page = self.hits.len().saturating_sub(self.page());
        self.offset = self
            .layout
            .scroll(self.offset.min(last_page), self.highlighted);

        let visible: Vec<(&[u8], Vec<usize>, bool)> = self
            .hits
            .iter()
            .skip(self.offset)
            .take(self.layout.list.height.into())
            .filter_map(|hit| Some((hit.id, self.candidates.get(hit.id)?.label())))
            .map(|(id, label)| {
                let positions = self.search.positions(self.query.as_bytes(), label);
                (label, positions, self.selected.contains(&id))
            })
            .collect();
        let rows: Vec<Row> = visible
            .iter()
            .map(|(label, positions, selected)| Row {
                label,
                positions,
                selected: *selected,
            })
            .collect();
        let view = View {
            header: self.options.header.as_deref(),
            query: &self.query,
            selected: self.selected.len(),
            rows: &rows,
            highlighted: self.highlighted.checked_sub(self.offset),
            preview: &self.preview,
        };

        draw(&self.layout, &view)
    }

    /// Whether the hits for the current query are still to come.
    fn is_behind(&self) -> bool {
        self.hits_generation != self.generation
    }

    fn highlighted_id(&self) -> Option<usize> {
        self.hits.get(self.highlighted).map(|hit| hit.id)
    }

    /// The number of records on a page.
    fn page(&self) -> usize {
        usize::from(self.layout.list.height).max(1)
    }

    /// Changes the query, and searches everything if that made it different.
    fn edit(&mut self, change: impl FnOnce(&mut String)) -> Option<Step> {
        let before = self.query.clone();
        change(&mut self.query);
        if self.query == before {
            return None;
        }

        self.generation = self.generation.saturating_add(1);
        // The highlight goes back to the top, wherever these would have led.
        self.deferred.clear();
        Some(Step::Search(Request {
            generation: self.generation,
            query: self.query.clone().into_bytes(),
            first_id: 0,
            chunks: self.candidates.chunks().to_vec(),
        }))
    }

    /// Moves the highlight to `index`, or to the last hit if that's past it.
    fn highlight(&mut self, index: usize) {
        let index = index.min(self.hits.len().saturating_sub(1));
        // A key with nowhere to go, such as Up at the top, moves nothing.
        if index != self.highlighted {
            self.highlighted = index;
            self.moved = true;
        }
    }

    /// Selects the highlighted record, or deselects it.
    fn toggle(&mut self) {
        let Some(id) = self.highlighted_id() else {
            return;
        };
        match self.selected.iter().position(|&selected| selected == id) {
            Some(index) => drop(self.selected.remove(index)),
            None => self.selected.push(id),
        }
    }

    fn accept(&self, key: AcceptKey) -> Outcome {
        let highlighted = self.highlighted_id();
        let ids = if self.selected.is_empty() {
            highlighted.as_slice()
        } else {
            &self.selected
        };
        let values: Vec<Vec<u8>> = ids
            .iter()
            .filter_map(|&id| self.candidates.get(id))
            .map(|candidate| candidate.value().to_vec())
            .collect();
        if values.is_empty() {
            return Outcome::NoMatch;
        }

        let delimiter = delimiter(self.options.read0);
        let mut output = Vec::new();
        if !self.options.accept.is_empty() {
            output.extend(key.to_string().into_bytes());
            output.push(delimiter);
        }
        for value in &values {
            output.extend(value);
            output.push(delimiter);
        }

        Outcome::Accepted { output, values }
    }
}

#[cfg(test)]
mod tests {
    use hegel::TestCase;
    use hegel::generators::integers;
    use hegel::generators::sampled_from;

    use super::*;
    use crate::candidate::Candidate;
    use crate::search::Order;

    const ENTER: Action = Action::Accept(AcceptKey::Enter);
    /// Five records to a page.
    const SIZE: Size = Size {
        columns: 40,
        rows: 6,
    };

    fn picker(options: Options) -> Picker {
        Picker::new(options, SIZE)
    }

    /// What the search worker answers.
    fn answer(picker: &Picker, request: &Request) -> Response {
        Response {
            generation: request.generation,
            hits: picker
                .search
                .hits(&request.query, request.first_id, &request.chunks),
        }
    }

    fn chunk(records: &[&str]) -> Chunk {
        records
            .iter()
            .map(|record| Candidate::parse(record.as_bytes().to_vec(), false))
            .collect()
    }

    fn add(picker: &mut Picker, records: &[&str]) {
        let request = picker.add(chunk(records));
        let response = answer(picker, &request);
        assert!(picker.found(response).is_none());
    }

    /// Applies an action, and returns the search it asks for.
    fn searches(picker: &mut Picker, action: Action) -> Option<Request> {
        match picker.act(action) {
            Some(Step::Search(request)) => Some(request),
            Some(Step::Finish(outcome)) => unreachable!("finished: {outcome:?}"),
            None => None,
        }
    }

    /// Applies an action along with any search it asks for.
    fn act(picker: &mut Picker, action: Action) {
        if let Some(request) = searches(picker, action) {
            let response = answer(picker, &request);
            assert!(picker.found(response).is_none());
        }
    }

    fn finish(picker: &mut Picker, action: Action) -> Outcome {
        finished(picker.act(action))
    }

    fn finished(step: Option<Step>) -> Outcome {
        match step {
            Some(Step::Finish(outcome)) => outcome,
            other => unreachable!("not finished: {other:?}"),
        }
    }

    fn accepted(output: &str) -> Outcome {
        Outcome::Accepted {
            output: output.into(),
            values: output.lines().map(Into::into).collect(),
        }
    }

    /// The list on screen, with `>` before the highlighted record and `*` before
    /// each selected one.
    fn list(picker: &mut Picker) -> Vec<String> {
        picker.draw(|_, view| {
            view.rows
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let marker = if view.highlighted == Some(index) {
                        ">"
                    } else {
                        ""
                    };
                    let mark = if row.selected { "*" } else { "" };
                    format!("{marker}{mark}{}", std::str::from_utf8(row.label).unwrap())
                })
                .collect()
        })
    }

    #[test]
    fn the_highlight_stays_on_the_best_match_until_it_is_moved() {
        let mut picker = picker(Options {
            query: "ab".into(),
            ..Options::default()
        });

        add(&mut picker, &["xaxb"]);
        add(&mut picker, &["xab"]);
        assert_eq!(list(&mut picker), [">xab", "xaxb"]);

        act(&mut picker, Action::Down);
        add(&mut picker, &["ab"]);
        assert_eq!(list(&mut picker), ["ab", "xab", ">xaxb"]);
    }

    #[test]
    fn a_key_with_nowhere_to_go_leaves_the_highlight_following() {
        let mut picker = picker(Options {
            query: "ab".into(),
            ..Options::default()
        });
        add(&mut picker, &["xaxb"]);

        for action in [Action::Up, Action::Down, Action::PageUp, Action::PageDown] {
            act(&mut picker, action);
        }
        add(&mut picker, &["xab"]);

        assert_eq!(list(&mut picker), [">xab", "xaxb"]);
    }

    #[test]
    fn changing_the_query_highlights_its_best_match() {
        let mut picker = picker(Options::default());
        add(&mut picker, &["xa", "xb", "b", "xb"]);
        act(&mut picker, Action::Down);

        act(&mut picker, Action::Insert('b'));

        assert_eq!(list(&mut picker), [">b", "xb", "xb"]);
    }

    #[test]
    fn input_order_highlights_the_first_match_rather_than_the_best() {
        let mut picker = picker(Options {
            order: Order::Input,
            ..Options::default()
        });
        add(&mut picker, &["x", "a-b"]);
        act(&mut picker, Action::Down);

        act(&mut picker, Action::Insert('a'));
        act(&mut picker, Action::Insert('b'));
        add(&mut picker, &["ab"]);

        assert_eq!(list(&mut picker), [">a-b", "ab"]);
    }

    #[test]
    fn a_key_that_leaves_the_query_alone_keeps_the_highlight() {
        let mut picker = picker(Options::default());
        add(&mut picker, &["a", "b"]);
        act(&mut picker, Action::Down);

        for action in [Action::DeleteChar, Action::DeleteWord, Action::ClearQuery] {
            assert!(searches(&mut picker, action).is_none());
        }

        assert_eq!(list(&mut picker), ["a", ">b"]);
    }

    #[test]
    fn keys_typed_ahead_of_a_search_apply_to_its_hits() {
        let mut picker = picker(Options::default());
        add(&mut picker, &["a", "b1", "b2"]);

        let request = searches(&mut picker, Action::Insert('b')).unwrap();
        for action in [Action::Down, ENTER, Action::Insert('x'), Action::Up] {
            assert!(searches(&mut picker, action).is_none());
        }
        assert_eq!(list(&mut picker), [">a", "b1", "b2"]);

        let response = answer(&picker, &request);
        assert_eq!(finished(picker.found(response)), accepted("b2\n"));
    }

    #[test]
    fn typing_on_forgets_movement_typed_ahead() {
        let mut picker = picker(Options::default());
        add(&mut picker, &["ab1", "ab2"]);

        let stale = searches(&mut picker, Action::Insert('a')).unwrap();
        assert!(searches(&mut picker, Action::Down).is_none());
        let request = searches(&mut picker, Action::Insert('b')).unwrap();

        for request in [stale, request] {
            let response = answer(&picker, &request);
            assert!(picker.found(response).is_none());
        }
        assert_eq!(list(&mut picker), [">ab1", "ab2"]);
    }

    #[test]
    fn aborting_does_not_wait_for_a_search() {
        let mut picker = picker(Options::default());
        searches(&mut picker, Action::Insert('b'));
        searches(&mut picker, ENTER);

        assert_eq!(finish(&mut picker, Action::Abort), Outcome::Aborted);
    }

    #[test]
    fn movement_stops_at_both_ends_and_scrolls() {
        let mut picker = picker(Options::default());
        act(&mut picker, Action::Down);
        add(&mut picker, &["0", "1", "2", "3", "4", "5", "6"]);
        assert_eq!(list(&mut picker), [">0", "1", "2", "3", "4"]);

        act(&mut picker, Action::Up);
        act(&mut picker, Action::PageDown);
        assert_eq!(list(&mut picker), ["1", "2", "3", "4", ">5"]);

        act(&mut picker, Action::PageDown);
        assert_eq!(list(&mut picker), ["2", "3", "4", "5", ">6"]);
        act(&mut picker, Action::Down);
        assert_eq!(list(&mut picker), ["2", "3", "4", "5", ">6"]);

        act(&mut picker, Action::PageUp);
        assert_eq!(list(&mut picker), [">1", "2", "3", "4", "5"]);
    }

    #[test]
    fn a_taller_terminal_fills_up_from_above() {
        let mut picker = picker(Options::default());
        add(&mut picker, &["0", "1", "2", "3", "4", "5", "6"]);
        act(&mut picker, Action::PageDown);
        act(&mut picker, Action::PageDown);
        list(&mut picker);

        picker.resize(Size { rows: 7, ..SIZE });

        assert_eq!(list(&mut picker), ["1", "2", "3", "4", "5", ">6"]);
    }

    #[test]
    fn editing_the_query() {
        let mut picker = picker(Options {
            query: "one two  ".into(),
            ..Options::default()
        });
        // The second character is two code points.
        for (action, expected) in [
            (Action::DeleteWord, "one "),
            (Action::Insert('e'), "one e"),
            (Action::Insert('\u{301}'), "one e\u{301}"),
            (Action::DeleteChar, "one "),
            (Action::ClearQuery, ""),
        ] {
            let request = searches(&mut picker, action).unwrap();
            assert_eq!(request.query, expected.as_bytes(), "{action:?}");
        }
    }

    #[test]
    fn output_follows_the_options() {
        let keyed: Chunk = [Candidate::parse(b"value\xff\tlabel".to_vec(), true)].into();
        let ctrl_y = AcceptKey::Ctrl('y');
        let cases: [(bool, &[AcceptKey], AcceptKey, &[u8]); 4] = [
            (false, &[], AcceptKey::Enter, b"value\xff\n"),
            (true, &[], AcceptKey::Enter, b"value\xff\0"),
            (false, &[ctrl_y], AcceptKey::Enter, b"enter\nvalue\xff\n"),
            (true, &[ctrl_y], ctrl_y, b"ctrl-y\0value\xff\0"),
        ];

        for (read0, accept, key, expected) in cases {
            let mut picker = picker(Options {
                read0,
                accept: accept.to_vec(),
                ..Options::default()
            });
            let request = picker.add(keyed.clone());
            let response = answer(&picker, &request);
            picker.found(response);

            assert_eq!(
                finish(&mut picker, Action::Accept(key)),
                Outcome::Accepted {
                    output: expected.to_vec(),
                    values: vec![b"value\xff".to_vec()],
                }
            );
        }
    }

    #[test]
    fn accepting_without_matches() {
        let mut picker = picker(Options::default());
        add(&mut picker, &["a"]);
        act(&mut picker, Action::Insert('z'));

        assert_eq!(finish(&mut picker, ENTER), Outcome::NoMatch);
    }

    fn multi() -> Picker {
        picker(Options {
            multi: true,
            ..Options::default()
        })
    }

    #[test]
    fn selected_records_are_accepted_in_the_order_they_were_selected() {
        let mut picker = multi();
        add(&mut picker, &["a", "b", "c", "d"]);
        act(&mut picker, Action::Down);
        act(&mut picker, Action::Down);

        for action in [Action::ToggleUp, Action::ToggleUp, Action::ToggleDown] {
            act(&mut picker, action);
        }
        assert_eq!(list(&mut picker), ["*a", ">*b", "*c", "d"]);
        // Selecting again deselects.
        act(&mut picker, Action::ToggleDown);
        act(&mut picker, Action::Down);

        assert_eq!(list(&mut picker), ["*a", "b", "*c", ">d"]);
        assert_eq!(picker.draw(|_, view| view.selected), 2);
        // The highlighted record isn't accepted unless it's selected.
        assert_eq!(finish(&mut picker, ENTER), accepted("c\na\n"));
    }

    #[test]
    fn records_stay_selected_when_the_query_and_input_change() {
        let mut picker = multi();
        add(&mut picker, &["a", "b"]);
        act(&mut picker, Action::ToggleDown);

        act(&mut picker, Action::Insert('b'));
        add(&mut picker, &["ab"]);
        assert_eq!(list(&mut picker), [">b", "ab"]);
        act(&mut picker, Action::Insert('z'));
        // There is nothing to select.
        act(&mut picker, Action::ToggleDown);

        assert_eq!(picker.draw(|_, view| view.selected), 1);
        assert_eq!(finish(&mut picker, ENTER), accepted("a\n"));
    }

    #[test]
    fn multi_without_a_selection_accepts_the_highlight() {
        let mut picker = multi();
        assert_eq!(finish(&mut picker, ENTER), Outcome::NoMatch);

        add(&mut picker, &["a", "b"]);
        act(&mut picker, Action::Down);

        assert_eq!(finish(&mut picker, ENTER), accepted("b\n"));
    }

    #[test]
    fn the_accepting_key_is_named_once() {
        let mut picker = picker(Options {
            multi: true,
            read0: true,
            accept: vec![AcceptKey::Ctrl('y')],
            ..Options::default()
        });
        add(&mut picker, &["a", "b"]);
        act(&mut picker, Action::ToggleDown);
        act(&mut picker, Action::ToggleDown);

        assert_eq!(
            finish(&mut picker, ENTER),
            Outcome::Accepted {
                output: b"enter\0a\0b\0".to_vec(),
                values: vec![b"a".to_vec(), b"b".to_vec()],
            }
        );
    }

    #[test]
    fn nothing_is_selected_without_multi() {
        let mut picker = picker(Options::default());
        add(&mut picker, &["a", "b"]);

        act(&mut picker, Action::ToggleDown);
        act(&mut picker, Action::ToggleUp);

        assert_eq!(list(&mut picker), [">a", "b"]);
    }

    #[test]
    fn typing_on_keeps_what_was_selected_ahead_of_a_search() {
        let mut picker = multi();
        add(&mut picker, &["a", "b", "c"]);

        // All of these are typed before the first search is done.
        let request = searches(&mut picker, Action::Insert('b')).unwrap();
        for action in [
            Action::ToggleDown,
            Action::ClearQuery,
            Action::Insert('c'),
            Action::ToggleDown,
            ENTER,
        ] {
            assert!(searches(&mut picker, action).is_none(), "{action:?}");
        }

        let response = answer(&picker, &request);
        let Some(Step::Search(request)) = picker.found(response) else {
            unreachable!("the edits need a search");
        };
        assert_eq!(request.query, b"c");
        let response = answer(&picker, &request);
        assert_eq!(finished(picker.found(response)), accepted("b\nc\n"));
    }

    fn preview_text(picker: &mut Picker) -> Vec<u8> {
        picker.draw(|_, view| view.preview.to_vec())
    }

    fn output(id: usize, event: preview::Event) -> preview::Output {
        preview::Output { id, event }
    }

    #[test]
    fn the_preview_follows_the_highlight() {
        let bytes = |text: &str| preview::Event::Bytes(text.into());
        let mut picker = picker(Options {
            preview: Some("cat {}".into()),
            ..Options::default()
        });
        assert_eq!(picker.preview_target(), None);
        add(&mut picker, &["a", "b"]);

        assert_eq!(picker.preview_target(), Some((0, b"a".as_slice())));
        picker.previewed(output(0, preview::Event::Started));
        picker.previewed(output(0, bytes("one ")));
        picker.previewed(output(0, bytes("two")));
        assert_eq!(preview_text(&mut picker), b"one two");

        // Output from the last record is dropped, and what it already printed
        // stays until the next preview starts.
        act(&mut picker, Action::Down);
        assert_eq!(picker.preview_target(), Some((1, b"b".as_slice())));
        picker.previewed(output(0, bytes("stale")));
        assert_eq!(preview_text(&mut picker), b"one two");
        picker.previewed(output(1, preview::Event::Started));
        assert_eq!(preview_text(&mut picker), b"");
        picker.previewed(output(1, bytes("three")));

        act(&mut picker, Action::Insert('z'));
        assert_eq!(picker.preview_target(), None);
        assert_eq!(preview_text(&mut picker), b"");
    }

    #[test]
    fn a_hidden_preview_does_not_run() {
        let mut picker = picker(Options {
            preview: Some("cat {}".into()),
            ..Options::default()
        });
        add(&mut picker, &["a"]);

        let mut shown = Vec::new();
        for _ in 0..4 {
            shown.push(picker.preview_target().is_some());
            act(&mut picker, Action::CyclePreview);
        }

        assert_eq!(shown, [true, true, false, true]);
    }

    #[test]
    fn there_is_no_pane_to_cycle_without_a_preview_command() {
        let mut picker = picker(Options::default());

        act(&mut picker, Action::CyclePreview);

        assert!(picker.draw(|layout, _| layout.preview.is_none()));
    }

    /// Runs random keys, batches, and responses, in any order the worker could
    /// answer them in.
    #[hegel::test(test_cases = 500)]
    fn any_interleaving_ends_with_the_right_hits(tc: TestCase) {
        let mut picker = multi();
        let mut requests = std::collections::VecDeque::new();
        let mut kept = None;

        for _ in 0..tc.draw(integers::<usize>().max_value(40)) {
            let before = picker.generation;
            match tc.draw(integers::<u8>().max_value(3)) {
                0 => {
                    let records = tc.draw(sampled_from(vec![
                        vec!["a"],
                        vec!["xa", "b"],
                        vec!["ab", "xaxb", "ba"],
                    ]));
                    requests.push_back(picker.add(chunk(&records)));
                }
                1 => {
                    if let Some(request) = requests.pop_front() {
                        let behind = picker.is_behind();
                        let response = answer(&picker, &request);
                        // Edits that waited behind a selection search now.
                        match picker.found(response) {
                            Some(Step::Search(request)) => requests.push_back(request),
                            step => assert!(step.is_none()),
                        }
                        if !behind && kept.is_some() {
                            assert_eq!(picker.highlighted_id(), kept);
                        }
                    }
                }
                2 => {
                    let action = tc.draw(sampled_from(vec![
                        Action::Insert('a'),
                        Action::Insert('b'),
                        Action::DeleteChar,
                    ]));
                    requests.extend(searches(&mut picker, action));
                }
                _ => {
                    let action = tc.draw(sampled_from(vec![
                        Action::Up,
                        Action::Down,
                        Action::PageUp,
                        Action::PageDown,
                        Action::ToggleDown,
                        Action::ToggleUp,
                    ]));
                    assert!(searches(&mut picker, action).is_none());
                }
            }
            if picker.generation != before {
                // The worker may skip searches for older queries.
                requests.retain(|request| request.generation == picker.generation);
            }
            kept = picker.highlighted_id().filter(|_| picker.moved);
            assert!(picker.hits.is_empty() || picker.highlighted_id().is_some());
        }
        while let Some(request) = requests.pop_front() {
            let response = answer(&picker, &request);
            if let Some(Step::Search(request)) = picker.found(response) {
                requests.push_back(request);
            }
        }

        let expected = picker
            .search
            .hits(picker.query.as_bytes(), 0, picker.candidates.chunks());
        assert_eq!(picker.hits, expected);
        assert!(picker.deferred.is_empty());
    }
}
