# 0006: Make keyed records opt-in

Date: 2026-12-26
Status: Accepted

## Context

Several callers need to output something other than what they display. For
example, `z` shows zoxide scores but outputs only the path, history shows
times but outputs only the command, and the Neovim ripgrep picker needs a
file and line number. fzf covers this with field options (`--nth`,
`--with-nth`, and `{2..}` placeholders). A simpler fit is a record with an
output part and a display part, separated by a tab. History entries,
though, can contain tabs.

## Decision

With `--keyed`, each record is `value<TAB>label`, split on the first tab.
fry matches and displays the label and outputs the value. A record without
a tab is its own value and label. Without `--keyed`, a record is always its
own value and label, tabs included.

## Consequences

- Callers prepare their records, with `awk` or similar, instead of telling
  fry how to split fields.
- A value can't contain a tab. A label can.
- `{}` in a preview command is the value, not the label.
