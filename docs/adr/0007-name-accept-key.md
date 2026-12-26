# 0007: Name the accepting key in the output

Date: 2026-12-26
Status: Accepted

## Context

`,tmux-grab` does different things depending on how a token was accepted:
Enter inserts it, Ctrl-Y copies it, and Ctrl-O opens it. Neovim pickers
will want the same for opening in a split or a tab. fzf's `--expect` prints
an empty line when Enter accepts and the key's name otherwise. History
records can contain newlines, which is why callers read them NUL-delimited.

## Decision

With `--accept`, fry writes the accepting key's name, including `enter`,
followed by the value. Without `--accept`, fry writes only the value. Every
output record ends with the input delimiter, so `--read0` output is
NUL-delimited too.

## Consequences

- Callers compare against a key name and never against an empty line.
- A multi-line value comes back intact under `--read0`.
- Callers that use `--read0` split the output on NUL, not newline.
