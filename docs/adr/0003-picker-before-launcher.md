# 0003: Build the plain picker before a Rex launcher

Date: 2026-12-26
Status: Accepted

## Context

Callers open the Rex float themselves today. `,fzf-rex` and the Ctrl-T
widget each build a `session.new_layer` request, relay stdin through a
FIFO, poll for a status file, refocus the opening pane, and close the
float. fry could open its own float instead, the way fzf's `--tmux` opens a
popup. That would put the plumbing in one place, but it would tie the
binary to Rex's API and to that API's quirks: on some builds, `rex wait`
misses a layer's exit, and a layer command containing newlines silently
runs nothing.

It isn't clear yet which arrangement is better, and one can be built on
top of the other.

## Decision

Build fry first as a plain picker that draws on whatever terminal it's
given, with callers opening the float. Then add a `rex` module that opens
the float itself and runs the plain picker inside it. Compare the two in
use, and record the choice in a new decision.

## Consequences

- The plain picker can't depend on Rex.
- Shell wrappers for opening floats stay in the dotfiles until the
  comparison is done.
- The `rex` module will need a mode in which fry relays its input and
  output to a copy of itself running in the float.
