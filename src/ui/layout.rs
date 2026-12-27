//! Where each part of the screen goes.

/// The terminal's size in cells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
}

/// Where the preview pane is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PreviewPosition {
    #[default]
    Right,
    Bottom,
    /// Also the position when there's no `--preview`.
    Hidden,
}

impl PreviewPosition {
    /// The position the cycle key moves to.
    pub fn next(self) -> Self {
        match self {
            Self::Right => Self::Bottom,
            Self::Bottom => Self::Hidden,
            Self::Hidden => Self::Right,
        }
    }
}

/// A block of cells. Columns and rows count from 0 at the top left.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

/// The screen's parts for one terminal size.
///
/// A terminal too small for a part goes without it: first the preview, then
/// the header, then the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub size: Size,
    pub header: Option<Rect>,
    pub prompt: Option<Rect>,
    /// Its height is the number of records on a page.
    pub list: Rect,
    pub preview: Option<Rect>,
    /// The rule between the preview and the rest.
    pub separator: Option<Rect>,
}

impl Layout {
    pub fn new(size: Size, header: bool, preview: PreviewPosition) -> Self {
        let Size { columns, rows } = size;
        let mut main = Rect {
            x: 0,
            y: 0,
            width: columns,
            height: rows,
        };
        let mut pane = None;
        let mut separator = None;
        // The rows the prompt and header need.
        let top: u16 = if header { 2 } else { 1 };

        match preview {
            PreviewPosition::Right if columns >= 3 && rows > 0 => {
                let width = columns / 2;
                main.width = columns.saturating_sub(width).saturating_sub(1);
                separator = Some(Rect {
                    x: main.width,
                    width: 1,
                    ..main
                });
                pane = Some(Rect {
                    x: main.width.saturating_add(1),
                    width,
                    ..main
                });
            }
            PreviewPosition::Bottom => {
                let height = rows / 2;
                let above = rows.saturating_sub(height).saturating_sub(1);
                if height > 0 && above >= top && columns > 0 {
                    main.height = above;
                    separator = Some(Rect {
                        y: above,
                        height: 1,
                        ..main
                    });
                    pane = Some(Rect {
                        y: above.saturating_add(1),
                        height,
                        ..main
                    });
                }
            }
            _ => {}
        }

        // A header only shows if the list still gets a row.
        let header = (header && main.height > top).then_some(Rect { height: 1, ..main });
        let prompt_y = u16::from(header.is_some());
        let prompt = (main.height > 0).then_some(Rect {
            y: prompt_y,
            height: 1,
            ..main
        });
        let list_y = prompt_y.saturating_add(1);
        let list = Rect {
            y: list_y,
            height: main.height.saturating_sub(list_y),
            ..main
        };

        Self {
            size,
            header,
            prompt,
            list,
            preview: pane,
            separator,
        }
    }

    /// The index of the first record to list, given the last one used and the
    /// highlighted record's index. The list moves only as far as it has to for
    /// the highlight to show.
    pub fn scroll(&self, offset: usize, highlighted: usize) -> usize {
        let height = usize::from(self.list.height).max(1);
        let lowest = highlighted.saturating_sub(height.saturating_sub(1));
        offset.clamp(lowest, highlighted)
    }
}

#[cfg(test)]
mod tests {
    use hegel::TestCase;
    use hegel::generators::booleans;
    use hegel::generators::integers;
    use hegel::generators::sampled_from;

    use super::*;

    fn layout(columns: u16, rows: u16, header: bool, preview: PreviewPosition) -> Layout {
        Layout::new(Size { columns, rows }, header, preview)
    }

    fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn preview_on_the_right_takes_half_the_width() {
        let layout = layout(80, 24, true, PreviewPosition::Right);

        assert_eq!(layout.header, Some(rect(0, 0, 39, 1)));
        assert_eq!(layout.prompt, Some(rect(0, 1, 39, 1)));
        assert_eq!(layout.list, rect(0, 2, 39, 22));
        assert_eq!(layout.separator, Some(rect(39, 0, 1, 24)));
        assert_eq!(layout.preview, Some(rect(40, 0, 40, 24)));
    }

    #[test]
    fn preview_on_the_bottom_takes_half_the_height() {
        let layout = layout(80, 24, false, PreviewPosition::Bottom);

        assert_eq!(layout.list, rect(0, 1, 80, 10));
        assert_eq!(layout.separator, Some(rect(0, 11, 80, 1)));
        assert_eq!(layout.preview, Some(rect(0, 12, 80, 12)));
    }

    #[test]
    fn small_terminals_drop_parts() {
        assert_eq!(layout(2, 9, false, PreviewPosition::Right).preview, None);
        assert_eq!(layout(9, 2, false, PreviewPosition::Bottom).preview, None);
        assert_eq!(layout(9, 2, true, PreviewPosition::Hidden).header, None);
        assert_eq!(layout(9, 0, true, PreviewPosition::Right).prompt, None);
    }

    #[test]
    fn preview_cycles_right_bottom_hidden() {
        let start = PreviewPosition::default();
        assert_eq!(start, PreviewPosition::Right);
        assert_eq!(start.next(), PreviewPosition::Bottom);
        assert_eq!(start.next().next(), PreviewPosition::Hidden);
        assert_eq!(start.next().next().next(), start);
    }

    #[test]
    fn scrolling_moves_only_as_far_as_needed() {
        // Three records to a page.
        let layout = layout(9, 4, false, PreviewPosition::Hidden);

        assert_eq!(layout.scroll(0, 2), 0);
        assert_eq!(layout.scroll(0, 3), 1);
        assert_eq!(layout.scroll(5, 6), 5);
        assert_eq!(layout.scroll(5, 1), 1);
    }

    #[hegel::test]
    fn parts_stay_on_screen(tc: TestCase) {
        let columns = tc.draw(integers::<u16>());
        let rows = tc.draw(integers::<u16>());
        let header = tc.draw(booleans());
        let preview = tc.draw(sampled_from(vec![
            PreviewPosition::Right,
            PreviewPosition::Bottom,
            PreviewPosition::Hidden,
        ]));

        let layout = layout(columns, rows, header, preview);

        let parts = [
            layout.header,
            layout.prompt,
            Some(layout.list),
            layout.preview,
            layout.separator,
        ];
        for part in parts.into_iter().flatten().filter(|part| part.height > 0) {
            assert!(u32::from(part.x) + u32::from(part.width) <= u32::from(columns));
            assert!(u32::from(part.y) + u32::from(part.height) <= u32::from(rows));
        }
    }
}
