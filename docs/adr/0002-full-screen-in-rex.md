# 0002: Run full-screen only, inside Rex

Date: 2026-12-26
Status: Accepted

## Context

fzf runs either inline, below the prompt at a percentage of the terminal's
height, or full-screen. Inline mode means drawing in a scroll region,
tracking the cursor's starting row, and cleaning up the lines afterward.
In this setup, pickers already run in Rex floats or tmux floating panes,
where they get the whole terminal.

## Decision

fry always runs full-screen in the alternate screen, on the assumption that
a Rex float hosts it.

## Consequences

- The UI has a single layout path.
- Running fry directly in a shell pane takes over the whole pane until it
  exits. Callers that want a float have to open one.
- Inline mode can come back later as a separate decision, if a caller
  needs it.
