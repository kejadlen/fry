//! Parsing color codes in preview output and clipping lines to the pane.
//!
//! Everything returned here is safe to print: a [`Span`]'s text holds no
//! control characters, and its style comes only from SGR sequences. Printing
//! each span with crossterm's `PrintStyledContent` resets its style, so
//! nothing carries over to what's printed next.
//!
//! Terminals disagree on the width of some grapheme clusters, such as emoji
//! sequences. Widths here err on the large side, so a clipped line never
//! overflows its pane, but it may end short of it. Position whatever follows
//! a line with a cursor move rather than by counting on its width.

use crossterm::style::Attribute;
use crossterm::style::Color;
use crossterm::style::ContentStyle;
use unicode_segmentation::UnicodeSegmentation as _;
use unicode_width::UnicodeWidthChar as _;
use unicode_width::UnicodeWidthStr as _;
use vte::Params;

const TAB_STOP: usize = 8;

const UNDERLINES: [Attribute; 5] = [
    Attribute::Underlined,
    Attribute::DoubleUnderlined,
    Attribute::Undercurled,
    Attribute::Underdotted,
    Attribute::Underdashed,
];

/// One row of text, no wider than the width it was clipped to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    pub spans: Vec<Span>,
    /// The terminal cells the spans take up.
    pub width: usize,
}

/// A run of text in one style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: ContentStyle,
}

/// Parses preview output into at most `height` lines of at most `width` cells.
///
/// SGR colors and attributes are kept. Every other escape sequence and control
/// character is dropped, except that newlines end lines and tabs expand. Bytes
/// that aren't UTF-8 become replacement characters.
pub fn clip(output: &[u8], width: usize, height: usize) -> Vec<Line> {
    let mut screen = Screen {
        lines: Vec::new(),
        row: Row::new(width),
        style: ContentStyle::default(),
        height,
    };
    let mut parser = vte::Parser::new();

    // vte drops some invalid bytes and holds back a truncated character, so it
    // only gets valid UTF-8.
    for chunk in output.utf8_chunks() {
        let replacement = if chunk.invalid().is_empty() {
            ""
        } else {
            "\u{fffd}"
        };
        for text in [chunk.valid(), replacement] {
            // The unread remainder is below the pane.
            let _ = parser.advance_until_terminated(&mut screen, text.as_bytes());
        }
        if screen.is_full() {
            break;
        }
    }

    if !screen.is_full() && !screen.row.text.is_empty() {
        screen.end_line();
    }
    screen.lines
}

/// Fits a plain label on one row of at most `width` cells.
///
/// Labels aren't parsed for escape sequences. Tabs expand, newlines become
/// spaces, other control characters are dropped, and bytes that aren't UTF-8
/// become replacement characters.
///
/// `positions` are byte offsets into `label`, such as a match's. Characters
/// covering one of them get the `marked` style, and the rest get `plain`.
pub fn clip_label(
    label: &[u8],
    width: usize,
    positions: &[usize],
    plain: ContentStyle,
    marked: ContentStyle,
) -> Line {
    let mut row = Row::new(width);
    let mut offset: usize = 0;
    let mut push = |c: char, len: usize| {
        let end = offset.saturating_add(len);
        let is_marked = positions.iter().any(|at| (offset..end).contains(at));
        let style = if is_marked { marked } else { plain };
        let c = if c == '\n' { ' ' } else { c };
        row.push(c, style);
        offset = end;
    };

    for chunk in label.utf8_chunks() {
        for c in chunk.valid().chars() {
            push(c, c.len_utf8());
        }
        if !chunk.invalid().is_empty() {
            push('\u{fffd}', chunk.invalid().len());
        }
    }

    row.finish()
}

/// The text of one line before it's laid out in cells.
struct Row {
    text: String,
    /// The byte offset in `text` where each style starts.
    styles: Vec<(usize, ContentStyle)>,
    width: usize,
    /// A lower bound on the cells `text` takes up.
    columns: usize,
}

impl Row {
    fn new(width: usize) -> Self {
        Self {
            text: String::new(),
            styles: Vec::new(),
            width,
            columns: 0,
        }
    }

    fn push(&mut self, c: char, mut style: ContentStyle) {
        // Once past the edge, nothing later can show. Not keeping it bounds
        // the memory a very long line takes.
        if self.columns > self.width || !is_shown(c) {
            return;
        }

        // crossterm doesn't reset an underline color on its own, so one with no
        // underline to color would carry into later text.
        if !UNDERLINES.iter().any(|&kind| style.attributes.has(kind)) {
            style.underline_color = None;
        }

        if self.styles.last().is_none_or(|&(_, last)| last != style) {
            self.styles.push((self.text.len(), style));
        }
        self.text.push(c);
        let cells = if c == '\t' { 1 } else { c.width().unwrap_or(0) };
        self.columns = self.columns.saturating_add(cells);
    }

    fn finish(&self) -> Line {
        let mut line = Line::default();
        let mut styles = self.styles.iter().peekable();
        let mut style = ContentStyle::default();

        for (start, cluster) in self.text.grapheme_indices(true) {
            while let Some(&(_, next)) = styles.next_if(|&&(at, _)| at <= start) {
                style = next;
            }

            let room = self.width.saturating_sub(line.width);
            if cluster == "\t" {
                let past_stop = line.width.checked_rem(TAB_STOP).unwrap_or(0);
                let spaces = TAB_STOP.saturating_sub(past_stop).min(room);
                line.push(&" ".repeat(spaces), spaces, style);
                continue;
            }

            let cells = cluster_cells(cluster);
            if cells > room {
                break;
            }
            // A cluster with no width of its own would attach to whatever is
            // to the left of the line.
            if cells > 0 {
                line.push(cluster, cells, style);
            }
        }

        line
    }
}

/// The cells a grapheme cluster takes, erring large where terminals disagree.
pub(crate) fn cluster_cells(cluster: &str) -> usize {
    let sum: usize = cluster.chars().filter_map(|c| c.width()).sum();
    sum.max(cluster.width())
}

impl Line {
    fn push(&mut self, text: &str, cells: usize, style: ContentStyle) {
        if text.is_empty() {
            return;
        }

        self.width = self.width.saturating_add(cells);
        match self.spans.last_mut() {
            Some(span) if span.style == style => span.text.push_str(text),
            _ => self.spans.push(Span {
                text: text.to_owned(),
                style,
            }),
        }
    }
}

/// Whether a character may reach the terminal. Tabs pass, to be expanded.
fn is_shown(c: char) -> bool {
    // Besides controls: the soft hyphen, whose width terminals disagree on,
    // line separators, and the characters that reorder bidirectional text.
    let hidden = matches!(
        c,
        '\u{ad}' | '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    );
    c == '\t' || !(c.is_control() || hidden)
}

/// What vte's parser writes to.
struct Screen {
    lines: Vec<Line>,
    row: Row,
    style: ContentStyle,
    height: usize,
}

impl Screen {
    fn is_full(&self) -> bool {
        self.lines.len() >= self.height
    }

    fn end_line(&mut self) {
        // vte checks `terminated` only between runs of text, so newlines can
        // keep coming once the pane is full.
        if self.is_full() {
            return;
        }

        self.lines.push(self.row.finish());
        self.row = Row::new(self.row.width);
    }
}

impl vte::Perform for Screen {
    fn print(&mut self, c: char) {
        self.row.push(c, self.style);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => self.end_line(),
            b'\t' => self.row.push('\t', self.style),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        // Private sequences such as `CSI > 4 m` also end in `m`.
        if action == 'm' && intermediates.is_empty() && !ignore {
            apply_sgr(&mut self.style, params);
        }
    }

    fn terminated(&self) -> bool {
        self.is_full()
    }
}

fn apply_sgr(style: &mut ContentStyle, params: &Params) {
    let mut params = params.iter();
    while let Some(param) = params.next() {
        let code = param.first().copied().unwrap_or_default();
        let subparams = param.get(1..).unwrap_or_default();
        match code {
            0 => *style = ContentStyle::default(),
            1 => style.attributes.set(Attribute::Bold),
            2 => style.attributes.set(Attribute::Dim),
            3 => style.attributes.set(Attribute::Italic),
            4 => {
                let kind = subparams.first().copied().unwrap_or(1);
                let underline = usize::from(kind)
                    .checked_sub(1)
                    .and_then(|index| UNDERLINES.get(index));
                set_underline(style, underline.copied());
            }
            5 => style.attributes.set(Attribute::SlowBlink),
            6 => style.attributes.set(Attribute::RapidBlink),
            7 => style.attributes.set(Attribute::Reverse),
            8 => style.attributes.set(Attribute::Hidden),
            9 => style.attributes.set(Attribute::CrossedOut),
            21 => set_underline(style, Some(Attribute::DoubleUnderlined)),
            22 => {
                style.attributes.unset(Attribute::Bold);
                style.attributes.unset(Attribute::Dim);
            }
            23 => style.attributes.unset(Attribute::Italic),
            24 => set_underline(style, None),
            25 => {
                style.attributes.unset(Attribute::SlowBlink);
                style.attributes.unset(Attribute::RapidBlink);
            }
            27 => style.attributes.unset(Attribute::Reverse),
            28 => style.attributes.unset(Attribute::Hidden),
            29 => style.attributes.unset(Attribute::CrossedOut),
            30..=37 => style.foreground_color = palette(code, 30, 0),
            39 => style.foreground_color = None,
            40..=47 => style.background_color = palette(code, 40, 0),
            49 => style.background_color = None,
            51 => style.attributes.set(Attribute::Framed),
            52 => style.attributes.set(Attribute::Encircled),
            53 => style.attributes.set(Attribute::OverLined),
            54 => {
                style.attributes.unset(Attribute::Framed);
                style.attributes.unset(Attribute::Encircled);
            }
            55 => style.attributes.unset(Attribute::OverLined),
            59 => style.underline_color = None,
            90..=97 => style.foreground_color = palette(code, 90, 8),
            100..=107 => style.background_color = palette(code, 100, 8),
            38 | 48 | 58 => {
                // `38:5:n` arrives as one parameter, `38;5;n` as several.
                let color = if subparams.is_empty() {
                    let mut rest = params.by_ref().filter_map(|p| p.first().copied());
                    extended_color(&mut rest)
                } else {
                    // `38:2::r:g:b` has a color space before the channels.
                    let color_space =
                        usize::from(subparams.len() > 4 && subparams.first() == Some(&2));
                    let mode = subparams.iter().take(1);
                    let values = subparams.iter().skip(1_usize.saturating_add(color_space));
                    extended_color(&mut mode.chain(values).copied())
                };
                let target = match code {
                    38 => &mut style.foreground_color,
                    48 => &mut style.background_color,
                    _ => &mut style.underline_color,
                };
                *target = color.or(*target);
            }
            _ => {}
        }
    }
}

fn set_underline(style: &mut ContentStyle, underline: Option<Attribute>) {
    for other in UNDERLINES {
        style.attributes.unset(other);
    }
    if let Some(underline) = underline {
        style.attributes.set(underline);
    }
}

/// The palette color for `code`, in the run of eight codes starting at `first`
/// that names the colors starting at `base`.
fn palette(code: u16, first: u16, base: u8) -> Option<Color> {
    let index = u8::try_from(code.saturating_sub(first)).ok()?;
    Some(Color::AnsiValue(base.saturating_add(index)))
}

/// Reads what follows 38, 48, or 58: `5;n` or `2;r;g;b`. Takes the whole color
/// even when a value is out of range, so it isn't read as more codes.
fn extended_color(values: &mut impl Iterator<Item = u16>) -> Option<Color> {
    match values.next()? {
        5 => Some(Color::AnsiValue(u8::try_from(values.next()?).ok()?)),
        2 => {
            let (r, g, b) = (values.next()?, values.next()?, values.next()?);
            Some(Color::Rgb {
                r: u8::try_from(r).ok()?,
                g: u8::try_from(g).ok()?,
                b: u8::try_from(b).ok()?,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crossterm::Command as _;
    use crossterm::style::PrintStyledContent;
    use crossterm::style::StyledContent;
    use hegel::TestCase;
    use hegel::generators::binary;
    use hegel::generators::integers;
    use hegel::generators::sampled_from;
    use hegel::generators::vecs;

    use super::*;

    /// Each line's text, without styles.
    fn texts(output: &[u8], width: usize) -> Vec<String> {
        clip(output, width, 100).iter().map(text).collect()
    }

    fn text(line: &Line) -> String {
        line.spans.iter().map(|span| span.text.as_str()).collect()
    }

    /// The style of the text that follows `sequence`.
    fn style_after(sequence: &str) -> ContentStyle {
        let lines = clip(format!("{sequence}x").as_bytes(), 10, 1);
        lines[0].spans[0].style
    }

    fn styled(attributes: &[Attribute]) -> ContentStyle {
        let mut style = ContentStyle::default();
        for &attribute in attributes {
            style.attributes.set(attribute);
        }
        style
    }

    fn fg(color: Color) -> ContentStyle {
        ContentStyle {
            foreground_color: Some(color),
            ..ContentStyle::default()
        }
    }

    fn render(line: &Line) -> String {
        crossterm::style::force_color_output(true);
        let mut out = String::new();
        for span in &line.spans {
            PrintStyledContent(StyledContent::new(span.style, &span.text))
                .write_ansi(&mut out)
                .unwrap();
        }
        out
    }

    #[test]
    fn lines_split_at_newlines() {
        assert_eq!(texts(b"a\nb\r\n\nc", 10), ["a", "b", "", "c"]);
        assert_eq!(texts(b"a\n", 10), ["a"]);
        assert_eq!(texts(b"a\n\x1b[0m", 10), ["a"]);
        assert!(texts(b"", 10).is_empty());
    }

    #[test]
    fn height_limits_the_lines() {
        let shown: Vec<String> = clip(b"a\nb\nc\nd", 10, 2).iter().map(text).collect();

        assert_eq!(shown, ["a", "b"]);
        assert!(clip(b"a\n", 10, 0).is_empty());
        assert_eq!(clip(b"a\n\xffb\nc", 10, 1).len(), 1);
    }

    #[test]
    fn lines_are_clipped_to_the_width() {
        assert_eq!(texts(b"abcdef\ngh", 4), ["abcd", "gh"]);
        assert_eq!(texts(b"abc", 0), [""]);
    }

    #[test]
    fn wide_characters_are_kept_whole_or_dropped() {
        assert_eq!(texts("a漢字".as_bytes(), 4), ["a漢"]);
        // Nothing narrower takes the dropped character's place.
        assert_eq!(texts("abc漢d".as_bytes(), 4), ["abc"]);
        assert_eq!(clip("漢".as_bytes(), 1, 1)[0], Line::default());
    }

    #[test]
    fn combining_marks_stay_with_their_base() {
        // Marks take no room, so they don't push later characters off the line.
        let accented = "e\u{301}".repeat(3);
        assert_eq!(texts(accented.as_bytes(), 3), [accented.as_str()]);
        assert_eq!(texts("e\u{301}f".as_bytes(), 1), ["e\u{301}"]);
        // A style change between them doesn't split the cluster.
        assert_eq!(texts("e\x1b[1m\u{301}".as_bytes(), 1), ["e\u{301}"]);
        // With no base, a mark would land on the cell to the left.
        assert_eq!(texts("\u{301}a\t\u{301}".as_bytes(), 20), ["a       "]);
    }

    #[test]
    fn emoji_sequences_take_the_larger_width() {
        // Terminals that don't join the sequence draw each emoji.
        let family = "👨\u{200d}👩\u{200d}👧";
        assert_eq!(clip(family.as_bytes(), 6, 1)[0].width, 6);
        assert_eq!(texts(family.as_bytes(), 5), [""]);
        // Terminals that honor the variation selector draw it two wide.
        assert_eq!(clip("❤\u{fe0f}".as_bytes(), 6, 1)[0].width, 2);
    }

    #[test]
    fn tabs_expand_to_the_next_stop() {
        assert_eq!(texts(b"\ta", 20), ["        a"]);
        assert_eq!(texts(b"abc\td", 20), ["abc     d"]);
        assert_eq!(texts(b"abcdefgh\ti", 20), ["abcdefgh        i"]);
        assert_eq!(texts(b"ab\tc", 5), ["ab   "]);
        // A tab inside an escape sequence still counts.
        assert_eq!(texts(b"a\x1b[\t1mb", 20), ["a       b"]);
    }

    #[test]
    fn other_sequences_and_controls_are_dropped() {
        let sequences: [&[u8]; 14] = [
            b"\x1b[2J",
            b"\x1b[10;10H",
            b"\x1b[?1049h",
            b"\x1b]0;title\x07",
            b"\x1b]52;c;aGk=\x1b\\",
            b"\x1bPq#0\x1b\\",
            b"\x1b_Gf=100\x1b\\",
            b"\x1bc",
            b"\x1b(0",
            b"\x1b[1 q",
            b"\r\x08\x07\x00\x0b\x0c\x0e\x7f",
            "\u{9b}\u{85}\u{90}".as_bytes(),
            "\u{202e}\u{2066}\u{200f}\u{2028}\u{ad}".as_bytes(),
            b"\x1b",
        ];

        for sequence in sequences {
            let output = [b"a", sequence].concat();
            assert_eq!(texts(&output, 20), ["a"], "{sequence:?}");
        }
    }

    #[test]
    fn invalid_utf8_shows_replacement_characters() {
        assert_eq!(texts(b"a\xffb", 10), ["a\u{fffd}b"]);
        assert_eq!(texts(b"a\x80\x9bb", 10), ["a\u{fffd}\u{fffd}b"]);
        // Truncated at the end of the output, and before an escape.
        assert_eq!(texts(b"a\xe6\xbc", 10), ["a\u{fffd}"]);
        assert_eq!(texts(b"a\xe6\x1b[1mb", 10), ["a\u{fffd}b"]);
    }

    #[test]
    fn sgr_colors() {
        assert_eq!(style_after("\x1b[31m"), fg(Color::AnsiValue(1)));
        assert_eq!(style_after("\x1b[97m"), fg(Color::AnsiValue(15)));
        assert_eq!(style_after("\x1b[38;5;208m"), fg(Color::AnsiValue(208)));
        assert_eq!(style_after("\x1b[38:5:208m"), fg(Color::AnsiValue(208)));

        let rgb = fg(Color::Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(style_after("\x1b[38;2;1;2;3m"), rgb);
        assert_eq!(style_after("\x1b[38:2:1:2:3m"), rgb);
        assert_eq!(style_after("\x1b[38:2::1:2:3m"), rgb);

        let background = ContentStyle {
            background_color: Some(Color::AnsiValue(4)),
            ..ContentStyle::default()
        };
        assert_eq!(style_after("\x1b[44m"), background);
        assert_eq!(style_after("\x1b[48;5;4m"), background);
        assert_eq!(style_after("\x1b[104;44m"), background);
        let bright_background = ContentStyle {
            background_color: Some(Color::AnsiValue(12)),
            ..ContentStyle::default()
        };
        assert_eq!(style_after("\x1b[104m"), bright_background);
        assert_eq!(style_after("\x1b[31;44;39;49m"), ContentStyle::default());
    }

    #[test]
    fn sgr_attributes() {
        let cases = [
            (1, 22, Attribute::Bold),
            (2, 22, Attribute::Dim),
            (3, 23, Attribute::Italic),
            (4, 24, Attribute::Underlined),
            (21, 24, Attribute::DoubleUnderlined),
            (5, 25, Attribute::SlowBlink),
            (6, 25, Attribute::RapidBlink),
            (7, 27, Attribute::Reverse),
            (8, 28, Attribute::Hidden),
            (9, 29, Attribute::CrossedOut),
            (51, 54, Attribute::Framed),
            (52, 54, Attribute::Encircled),
            (53, 55, Attribute::OverLined),
        ];

        for (on, off, attribute) in cases {
            assert_eq!(style_after(&format!("\x1b[{on}m")), styled(&[attribute]));
            assert_eq!(
                style_after(&format!("\x1b[{on};{off}m")),
                ContentStyle::default()
            );
        }
    }

    #[test]
    fn underline_styles_replace_each_other() {
        assert_eq!(style_after("\x1b[4:3m"), styled(&[Attribute::Undercurled]));
        assert_eq!(
            style_after("\x1b[4m\x1b[4:5m"),
            styled(&[Attribute::Underdashed])
        );
        assert_eq!(style_after("\x1b[4;4:0m"), ContentStyle::default());
        assert_eq!(style_after("\x1b[4:9m"), ContentStyle::default());

        let colored = ContentStyle {
            underline_color: Some(Color::AnsiValue(1)),
            ..styled(&[Attribute::Underlined])
        };
        assert_eq!(style_after("\x1b[4;58;5;1m"), colored);
        assert_eq!(
            style_after("\x1b[4;58;5;1;59m"),
            styled(&[Attribute::Underlined])
        );
    }

    #[test]
    fn underline_color_is_dropped_without_an_underline() {
        // crossterm wouldn't reset it after the span.
        assert_eq!(style_after("\x1b[58;5;1m"), ContentStyle::default());
    }

    #[test]
    fn malformed_colors_do_not_become_other_codes() {
        for sequence in [
            "\x1b[38m",
            "\x1b[38;5m",
            "\x1b[38;5;999m",
            "\x1b[38;2;1;2m",
            "\x1b[38;2;999;1;1m",
            "\x1b[38;9m",
            "\x1b[38:5m",
            "\x1b[>4;1m",
            "\x1b[1 m",
            // A font, which isn't kept.
            "\x1b[11m",
        ] {
            assert_eq!(style_after(sequence), ContentStyle::default());
        }
        // Too many parameters for vte to hold.
        let long = format!("\x1b[{}1m", "1;".repeat(40));
        assert_eq!(style_after(&long), ContentStyle::default());
        assert_eq!(style_after("\x1b[38;5;999;1m"), styled(&[Attribute::Bold]));
    }

    #[test]
    fn an_empty_sgr_resets() {
        assert_eq!(style_after("\x1b[1;31m\x1b[m"), ContentStyle::default());
    }

    #[test]
    fn styles_carry_across_lines_including_clipped_ones() {
        let lines = clip(b"\x1b[31mabc\x1b[1mdef\nx\x1b[0my", 2, 5);

        let red = fg(Color::AnsiValue(1));
        assert_eq!(lines[0].spans.len(), 1);
        assert_eq!(lines[0].spans[0].style, red);
        let bold_red = ContentStyle {
            attributes: styled(&[Attribute::Bold]).attributes,
            ..red
        };
        assert_eq!(lines[1].spans[0].style, bold_red);
        assert_eq!(lines[1].spans[1].style, ContentStyle::default());
    }

    #[test]
    fn printed_lines_leave_the_terminal_in_the_default_style() {
        let output = b"\x1b[1;3;4;7;38;2;9;9;9;48;5;20mloud";
        let printed = render(&clip(output, 3, 1)[0]) + "after";

        let mut terminal = vt100::Parser::default();
        terminal.process(printed.as_bytes());

        let cell = terminal.screen().cell(0, 3).unwrap();
        assert_eq!(cell.contents(), "a");
        assert_eq!(cell.fgcolor(), vt100::Color::Default);
        assert_eq!(cell.bgcolor(), vt100::Color::Default);
        assert!(!cell.bold() && !cell.italic() && !cell.underline() && !cell.inverse());
    }

    #[test]
    fn labels_are_plain_text_on_one_row() {
        let plain = ContentStyle::default();
        let label = |bytes: &[u8]| text(&clip_label(bytes, 20, &[], plain, plain));

        assert_eq!(label(b"a\r\nb\tc"), "a b     c");
        assert_eq!(label(b"\x1b[31mred\x07"), "[31mred");
        assert_eq!(label(b"a\xffb\xe6"), "a\u{fffd}b\u{fffd}");
        assert_eq!(text(&clip_label(b"abcdef", 3, &[], plain, plain)), "abc");
    }

    #[test]
    fn labels_mark_the_characters_at_byte_positions() {
        let plain = ContentStyle::default();
        let marked = styled(&[Attribute::Bold]);
        // Offsets: a 0, é 1..3, the invalid byte 3, newline 4, b 5.
        let label = b"a\xc3\xa9\xff\nb";

        // 2 is é's second byte.
        let line = clip_label(label, 20, &[2, 5], plain, marked);

        let spans: Vec<(&str, ContentStyle)> = line
            .spans
            .iter()
            .map(|span| (span.text.as_str(), span.style))
            .collect();
        assert_eq!(
            spans,
            [
                ("a", plain),
                ("é", marked),
                ("\u{fffd} ", plain),
                ("b", marked),
            ]
        );
    }

    /// Output dense in sequences, wide characters, and pieces of both.
    #[hegel::composite]
    fn output(tc: &TestCase) -> Vec<u8> {
        let fragments: Vec<&[u8]> = vec![
            b"a",
            b" ",
            b"\n",
            b"\t",
            b"\r",
            b"\x1b",
            b"[",
            b"]",
            b"P",
            b"\\",
            b";",
            b":",
            b"?",
            b"0",
            b"2",
            b"4",
            b"5",
            b"38",
            b"58",
            b"999",
            b"m",
            b"H",
            b"\x07",
            b"\x18",
            b"\x7f",
            b"\x9b",
            b"\xe6",
            b"\xbc",
            "漢".as_bytes(),
            "\u{301}".as_bytes(),
            "\u{200d}".as_bytes(),
            "\u{fe0f}".as_bytes(),
            "👩".as_bytes(),
            "\u{202e}".as_bytes(),
            "\u{9b}".as_bytes(),
        ];
        if tc.draw(sampled_from(vec![true, false])) {
            tc.draw(vecs(sampled_from(fragments))).concat()
        } else {
            tc.draw(binary())
        }
    }

    fn assert_safe(line: &Line, width: usize) {
        assert!(line.width <= width);
        assert!(text(line).chars().all(|c| is_shown(c) && c != '\t'));
        // Neither way a terminal might measure the text overflows.
        assert!(text(line).width() <= line.width);
        let by_char: usize = text(line).chars().filter_map(|c| c.width()).sum();
        assert!(by_char <= line.width);
    }

    #[hegel::test(test_cases = 1000)]
    fn any_output_is_safe_to_print(tc: TestCase) {
        let bytes = tc.draw(output());
        let width = tc.draw(integers::<usize>().max_value(20));
        let height = tc.draw(integers::<usize>().max_value(5));

        let lines = clip(&bytes, width, height);

        assert!(lines.len() <= height);
        for line in &lines {
            assert_safe(line, width);
        }
    }

    #[hegel::test]
    fn any_label_is_safe_to_print(tc: TestCase) {
        let bytes = tc.draw(output());
        let width = tc.draw(integers::<usize>().max_value(20));
        let positions = tc.draw(vecs(integers::<usize>().max_value(40)));
        let marked = styled(&[Attribute::Bold]);

        let line = clip_label(&bytes, width, &positions, ContentStyle::default(), marked);

        assert_safe(&line, width);
    }

    #[hegel::test]
    fn a_narrower_clip_is_a_prefix_of_a_wider_one(tc: TestCase) {
        let bytes = tc.draw(output());
        let width = tc.draw(integers::<usize>().max_value(20));

        let narrow = texts(&bytes, width);
        let wide = texts(&bytes, usize::MAX);

        assert_eq!(narrow.len(), wide.len());
        for (narrow, wide) in narrow.iter().zip(&wide) {
            assert!(wide.starts_with(narrow.as_str()));
        }
    }

    #[hegel::test]
    fn printed_lines_parse_back_unchanged(tc: TestCase) {
        let bytes = tc.draw(output());
        let width = tc.draw(integers::<usize>().max_value(20));

        for line in clip(&bytes, width, 5) {
            let parsed = clip(render(&line).as_bytes(), width, 5);

            assert_eq!(parsed.first().cloned().unwrap_or_default(), line);
        }
    }
}
