# Fit fry to its callers, not to fzf or fzy

Date: 2026-12-26
Status: Accepted, except that [a later record](2026-12-28-multi-select.md) supersedes leaving out multi-select

## Context

Every picker in this setup runs on fzf today: the zsh Ctrl-T, Alt-C, and
`ç` widgets, z4h's Tab completion and Ctrl-R, `z`, `,z`, `,tmux-grab`, and
Neovim through fzf.vim. fzf.vim, z4h, and fzf's own zsh widgets pass fzf
flags that this setup doesn't control, so keeping any of them would force
fry to accept those flags. fzy, the other starting point, is small but
lacks previews, extra accept keys, and keyed records, which several callers
need.

## Decision

fry has its own interface, shaped by these callers, and every caller is
rewritten to use it. fry borrows fzy's scoring algorithm and borrows from
fzf only where a caller needs the behavior. It doesn't accept fzf's flags
or fzy's.

The following are out of scope, and callers handle them where needed:
inline mode, tmux popups, `--select-1`, fzf's `--bind` action language,
`--scheme`, a built-in file walker, and multi-select.

## Consequences

- The zsh widgets, Tab completion, and the Neovim pickers all have to be
  written. Tab completion is the largest of these, because it means
  capturing zsh's completion candidates in the way fzf-tab does.
- fry's interface can stay small, and each option traces back to a caller.
- fry can't serve as a drop-in replacement for fzf anywhere.
