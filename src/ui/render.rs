//! Turning state into the bytes of one frame.

use std::io;

use crossterm::cursor::Hide;
use crossterm::cursor::MoveTo;
use crossterm::cursor::Show;
use crossterm::queue;
use crossterm::style::Attribute;
use crossterm::style::Color;
use crossterm::style::ContentStyle;
use crossterm::style::PrintStyledContent;
use crossterm::style::StyledContent;
use crossterm::terminal::BeginSynchronizedUpdate;
use crossterm::terminal::Clear;
use crossterm::terminal::ClearType;
use crossterm::terminal::EndSynchronizedUpdate;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::ansi;
use crate::ansi::Line;
use crate::ui::Layout;

const PROMPT: &str = "> ";
/// Beside a selected record.
const BAR: &str = "▌ ";
const NO_BAR: &str = "  ";
const BAR_COLOR: Color = Color::AnsiValue(5);

/// What to show. Nothing in it has to be safe to print.
#[derive(Debug, Clone, Copy, Default)]
pub struct View<'a> {
    pub header: Option<&'a str>,
    /// The cursor sits at its end.
    pub query: &'a str,
    /// How many records are selected, on this page or not.
    pub selected: usize,
    /// The records on the current page, from the top.
    pub rows: &'a [Row<'a>],
    /// The index in `rows` of the highlighted record.
    pub highlighted: Option<usize>,
    /// The preview command's output.
    pub preview: &'a [u8],
}

/// One record in the list.
#[derive(Debug, Clone, Copy, Default)]
pub struct Row<'a> {
    pub label: &'a [u8],
    /// The byte offsets in `label` that the query matched.
    pub positions: &'a [usize],
    pub selected: bool,
}

/// Builds a frame that replaces everything on the screen.
pub(crate) fn render(layout: &Layout, view: &View) -> io::Result<Vec<u8>> {
    let mut frame = Vec::new();
    queue!(frame, BeginSynchronizedUpdate, Hide)?;
    for y in 0..layout.size.rows {
        queue!(frame, MoveTo(0, y), Clear(ClearType::CurrentLine))?;
    }

    if let (Some(area), Some(header)) = (layout.header, view.header) {
        let style = styled(None, &[Attribute::Bold]);
        queue!(frame, MoveTo(area.x, area.y))?;
        print(&mut frame, &plain(header, area.width.into(), style))?;
    }

    let list = layout.list;
    let width = usize::from(list.width);
    for (index, (y, row)) in (list.y..layout.size.rows)
        .take(list.height.into())
        .zip(view.rows)
        .enumerate()
    {
        let highlighted = view.highlighted == Some(index);
        let attributes: &[_] = if highlighted {
            &[Attribute::Reverse]
        } else {
            &[]
        };
        let style = styled(None, attributes);
        // Underlined too, so matches show where colors are turned off.
        let mut marked = styled(Some(Color::AnsiValue(3)), attributes);
        marked.attributes.set(Attribute::Bold);
        marked.attributes.set(Attribute::Underlined);

        let bar = if row.selected { BAR } else { NO_BAR };
        let mut bar_style = style;
        // Reversing swaps the colors, so there the bar gets the background's.
        if highlighted {
            bar_style.background_color = Some(BAR_COLOR);
        } else {
            bar_style.foreground_color = Some(BAR_COLOR);
        }
        let bar = plain(bar, width, bar_style);
        let label = ansi::clip_label(
            row.label,
            width.saturating_sub(bar.width),
            row.positions,
            style,
            marked,
        );
        queue!(frame, MoveTo(list.x, y))?;
        print(&mut frame, &bar)?;
        print(&mut frame, &label)?;
    }

    let rule = styled(None, &[Attribute::Dim]);
    if let Some(separator) = layout.separator {
        // One column wide beside the list, or one row high below it.
        let (glyph, count) = if separator.width == 1 {
            ("│", 1)
        } else {
            ("─", usize::from(separator.width))
        };
        let line = plain(&glyph.repeat(count), separator.width.into(), rule);
        for y in (separator.y..layout.size.rows).take(separator.height.into()) {
            queue!(frame, MoveTo(separator.x, y))?;
            print(&mut frame, &line)?;
        }
    }

    if let Some(area) = layout.preview {
        let lines = ansi::clip(view.preview, area.width.into(), area.height.into());
        for (y, line) in (area.y..layout.size.rows).zip(&lines) {
            queue!(frame, MoveTo(area.x, y))?;
            print(&mut frame, line)?;
        }
    }

    // The prompt goes last, which leaves the cursor wherever the terminal
    // thinks the query ends, however wide it draws each character.
    if let Some(area) = layout.prompt {
        let width = usize::from(area.width);
        let prompt = plain(PROMPT, width, styled(None, &[Attribute::Bold]));
        // The last cell is the cursor's.
        let mut room = width.saturating_sub(prompt.width).saturating_sub(1);

        // Selected records can be off the page, or not match the query.
        if view.selected > 0 {
            let count = plain(&format!(" {} selected", view.selected), width, rule);
            // The query gets at least half of the row.
            if count.width <= width / 2 {
                let x = area.width.saturating_sub(count.width as u16);
                queue!(frame, MoveTo(area.x.saturating_add(x), area.y))?;
                print(&mut frame, &count)?;
                room = room.saturating_sub(count.width);
            }
        }

        queue!(frame, MoveTo(area.x, area.y))?;
        print(&mut frame, &prompt)?;
        print(&mut frame, &tail(view.query, room))?;
        queue!(frame, Show)?;
    }

    queue!(frame, EndSynchronizedUpdate)?;
    Ok(frame)
}

/// Fits text that has no matches to mark on one row.
fn plain(text: &str, width: usize, style: ContentStyle) -> Line {
    ansi::clip_label(text.as_bytes(), width, &[], style, style)
}

/// The end of the query that fits in `width` cells.
fn tail(query: &str, width: usize) -> Line {
    let style = ContentStyle::default();
    let whole: String = plain(query, usize::MAX, style)
        .spans
        .into_iter()
        .map(|span| span.text)
        .collect();

    let mut room = width;
    let mut start = whole.len();
    for (at, cluster) in whole.grapheme_indices(true).rev() {
        let Some(rest) = room.checked_sub(ansi::cluster_cells(cluster)) else {
            break;
        };
        room = rest;
        start = at;
    }

    plain(whole.get(start..).unwrap_or_default(), width, style)
}

fn styled(foreground: Option<Color>, attributes: &[Attribute]) -> ContentStyle {
    let mut style = ContentStyle {
        foreground_color: foreground,
        ..ContentStyle::default()
    };
    for &attribute in attributes {
        style.attributes.set(attribute);
    }
    style
}

fn print(frame: &mut Vec<u8>, line: &Line) -> io::Result<()> {
    for span in &line.spans {
        let content = StyledContent::new(span.style, span.text.as_str());
        queue!(frame, PrintStyledContent(content))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use hegel::TestCase;
    use hegel::generators::binary;
    use hegel::generators::booleans;
    use hegel::generators::integers;
    use hegel::generators::sampled_from;
    use hegel::generators::text;
    use hegel::generators::vecs;

    use super::*;
    use crate::ui::PreviewPosition;
    use crate::ui::Size;

    fn emulator(rows: u16, columns: u16) -> vt100::Parser {
        let cells = |count| NonZeroU16::new(count).unwrap();
        vt100::Parser::new(cells(rows), cells(columns), 0)
    }

    /// A terminal that has drawn `view`.
    fn draw((columns, rows): (u16, u16), preview: PreviewPosition, view: &View) -> vt100::Parser {
        let layout = Layout::new(Size { columns, rows }, view.header.is_some(), preview);
        let mut terminal = emulator(rows, columns);
        terminal.process(&render(&layout, view).unwrap());
        terminal
    }

    fn lines(terminal: &vt100::Parser) -> Vec<String> {
        let (_, columns) = terminal.screen().size();
        terminal
            .screen()
            .rows(0, columns.get())
            .map(|line| line.trim_end().to_owned())
            .collect()
    }

    fn row(label: &str) -> Row<'_> {
        Row {
            label: label.as_bytes(),
            positions: &[],
            selected: false,
        }
    }

    #[test]
    fn header_prompt_list_and_preview_on_the_right() {
        let rows = [row("alpha"), row("beta")];
        let view = View {
            header: Some("pick one"),
            query: "a",
            rows: &rows,
            highlighted: Some(1),
            preview: b"one\ntwo\n\nfour",
            ..View::default()
        };

        let terminal = draw((24, 5), PreviewPosition::Right, &view);

        assert_eq!(
            lines(&terminal),
            [
                "pick one   │one",
                "> a        │two",
                "  alpha    │",
                "  beta     │four",
                "           │",
            ]
        );
        assert_eq!(terminal.screen().cursor_position(), (1, 3));
        assert!(!terminal.screen().hide_cursor());
    }

    #[test]
    fn preview_on_the_bottom() {
        let rows = [row("alpha")];
        let view = View {
            rows: &rows,
            preview: b"one\ntwo\nthree\nfour",
            ..View::default()
        };

        let terminal = draw((8, 6), PreviewPosition::Bottom, &view);

        assert_eq!(
            lines(&terminal),
            [">", "  alpha", "────────", "one", "two", "three"]
        );
    }

    #[test]
    fn hidden_preview_leaves_the_list_the_whole_width() {
        let rows = [row("a long label"), row("b"), row("c")];
        let view = View {
            rows: &rows,
            preview: b"unseen",
            ..View::default()
        };

        let terminal = draw((9, 3), PreviewPosition::Hidden, &view);

        assert_eq!(lines(&terminal), [">", "  a long", "  b"]);
    }

    #[test]
    fn a_frame_replaces_the_one_before() {
        let layout = Layout::new(
            Size {
                columns: 20,
                rows: 3,
            },
            false,
            PreviewPosition::Hidden,
        );
        let rows = [row("alpha"), row("beta")];
        let first = View {
            query: "long query",
            rows: &rows,
            ..View::default()
        };
        let mut terminal = emulator(3, 20);

        terminal.process(&render(&layout, &first).unwrap());
        terminal.process(&render(&layout, &View::default()).unwrap());

        assert_eq!(lines(&terminal), [">", "", ""]);
    }

    #[test]
    fn matches_and_the_highlight_are_marked() {
        let rows = [
            Row {
                label: b"abc",
                positions: &[1],
                ..Row::default()
            },
            Row {
                label: b"abc",
                positions: &[2],
                ..Row::default()
            },
        ];
        let view = View {
            rows: &rows,
            highlighted: Some(0),
            ..View::default()
        };

        let terminal = draw((10, 3), PreviewPosition::Hidden, &view);

        let cell = |row, column| terminal.screen().cell(row, column).unwrap();
        let yellow = vt100::Color::Idx(3);
        // The highlight starts at the edge, without a gap.
        assert!((0..3).all(|column| cell(1, column).inverse()));
        assert_eq!(cell(1, 2).fgcolor(), vt100::Color::Default);
        assert!(cell(1, 3).inverse() && cell(1, 3).underline());
        assert_eq!(cell(1, 3).fgcolor(), yellow);
        assert!(!cell(2, 2).inverse());
        assert_eq!(cell(2, 4).fgcolor(), yellow);
    }

    #[test]
    fn labels_header_and_query_cannot_control_the_terminal() {
        let rows = [row("a\x1b[2J\nb\tc\r"), row("d")];
        let view = View {
            header: Some("h\x1b[?1049l\nh"),
            query: "q\x1b]0;title\x07\n",
            rows: &rows,
            ..View::default()
        };

        let terminal = draw((30, 4), PreviewPosition::Hidden, &view);

        // The escape bytes are dropped and the rest is just text. Tabs stop
        // every eight cells from the start of the label.
        assert_eq!(
            lines(&terminal),
            ["h[?1049l h", "> q]0;title", "  a[2J b  c", "  d"]
        );
    }

    #[test]
    fn selected_records_are_marked_and_counted() {
        let selected = |label| Row {
            selected: true,
            ..row(label)
        };
        let rows = [selected("a"), selected("b"), row("c")];
        let view = View {
            query: "long query",
            selected: 12,
            rows: &rows,
            highlighted: Some(1),
            ..View::default()
        };

        let terminal = draw((24, 4), PreviewPosition::Hidden, &view);

        assert_eq!(
            lines(&terminal),
            ["> ong query  12 selected", "▌ a", "▌ b", "  c"]
        );
        assert_eq!(terminal.screen().cursor_position(), (0, 11));
        let cell = |row, column| terminal.screen().cell(row, column).unwrap();
        assert!(cell(0, 13).dim());
        // The bar is one color, highlighted or not. Reversing swaps the two.
        assert!(!cell(1, 0).inverse());
        assert_eq!(cell(1, 0).fgcolor(), vt100::Color::Idx(5));
        assert_eq!(cell(2, 0).bgcolor(), vt100::Color::Idx(5));
        // The highlight has no gap in it, from the bar to the label.
        assert!((0..3).all(|column| cell(2, column).inverse()));

        // One column less, and the count would take over half of the row.
        let terminal = draw((23, 4), PreviewPosition::Hidden, &view);
        assert_eq!(lines(&terminal), ["> long query", "▌ a", "▌ b", "  c"]);
    }

    #[test]
    fn a_long_query_shows_its_end() {
        let view = View {
            query: "abcdefghij",
            ..View::default()
        };

        let terminal = draw((8, 2), PreviewPosition::Hidden, &view);

        assert_eq!(lines(&terminal), ["> fghij", ""]);
        assert_eq!(terminal.screen().cursor_position(), (0, 7));
    }

    #[test]
    fn a_wide_character_that_does_not_fit_leaves_the_query() {
        let view = View {
            query: "漢字漢",
            ..View::default()
        };

        let terminal = draw((8, 1), PreviewPosition::Hidden, &view);

        assert_eq!(lines(&terminal), ["> 字漢"]);
        assert_eq!(terminal.screen().cursor_position(), (0, 6));
    }

    #[hegel::test]
    fn any_size_and_content_renders(tc: TestCase) {
        let columns = tc.draw(integers::<u16>().max_value(12));
        let rows = tc.draw(integers::<u16>().max_value(12));
        let header = tc.draw(booleans()).then(|| tc.draw(text()));
        let query = tc.draw(text());
        let labels = tc.draw(vecs(binary()).max_size(4));
        let preview = tc.draw(binary());
        let position = tc.draw(sampled_from(vec![
            PreviewPosition::Right,
            PreviewPosition::Bottom,
            PreviewPosition::Hidden,
        ]));
        let positions = [0, 3];
        let items: Vec<Row> = labels
            .iter()
            .map(|label| Row {
                label,
                positions: &positions,
                selected: true,
            })
            .collect();
        let view = View {
            header: header.as_deref(),
            query: &query,
            selected: labels.len(),
            rows: &items,
            highlighted: Some(0),
            preview: &preview,
        };
        let layout = Layout::new(Size { columns, rows }, header.is_some(), position);

        let frame = render(&layout, &view).unwrap();

        // vt100 can't emulate a terminal without cells.
        if columns > 1 && rows > 1 {
            let mut terminal = emulator(rows, columns);
            terminal.process(&frame);
        }
    }
}
