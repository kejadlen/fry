# 0004: Draw with crossterm, not ratatui

Date: 2026-12-26
Status: Accepted

## Context

fry's screen has a fixed layout: a header, a prompt, a list, and a preview
pane. ratatui would provide layout math and diffed rendering, but it would
also bring a widget model, and preview output would need converting from
ANSI codes into ratatui's styled text through another crate. fzy writes
escape codes directly and stays small.

## Decision

Draw with crossterm directly: raw mode, the alternate screen, cursor
movement, and styled output. Redraw the whole frame on each change, in one
write.

## Consequences

- Layout and clipping are fry's own code, in `ui` and `ansi`.
- Full redraws cost more than diffed ones. The screen is one terminal's
  worth of cells, so the cost should be small. If redraws flicker or
  stutter, diffing gets its own decision.
