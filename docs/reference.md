# fry reference

## Synopsis

```
fry [OPTIONS]
```

fry reads records from stdin and draws its interface full-screen on
`/dev/tty`. It writes the accepted record to stdout.

## Options

| Option | Description |
|---|---|
| `-q`, `--query <TEXT>` | Start with `TEXT` as the query. |
| `-0`, `--read0` | Records end in NUL instead of newline. |
| `-k`, `--keyed` | Each record is `value<TAB>label`, split on the first tab. fry matches and displays the label and outputs the value. A record without a tab is its own value and label. |
| `-e`, `--exact` | Match the query as a substring instead of fuzzily. |
| `--order <rank\|input>` | `rank` (default) sorts matches by score. `input` keeps them in input order. |
| `--header <TEXT>` | Show `TEXT` on a line above the prompt. |
| `--preview <CMD>` | Run `sh -c CMD` for the highlighted record and show its output beside the list. Each `{}` in `CMD` becomes the record's value, shell-quoted. |
| `--accept <KEYS>` | Extra keys that accept the highlighted record, comma-separated, such as `ctrl-y,ctrl-o`. |

### Accept keys

`--accept` takes the following names, in lowercase, with no spaces around the
commas:

- `enter`, `alt-enter`, `tab`, `shift-tab`
- `left`, `right`, `home`, `end`, `insert`, `delete`
- `ctrl-` and one of `a b d e f h l o q r s t v x y z`
- `alt-` and a letter or digit
- `f1` to `f12`

`enter` accepts whether or not it is listed. A [built-in key](#keys) other than
`enter` is an error, as are `ctrl-i` and `ctrl-m`, which terminals send as Tab
and Enter.

## Output

Each output record ends with the input delimiter: a newline, or NUL with
`--read0`.

| Mode | Output |
|---|---|
| Without `--accept` | The accepted value. |
| With `--accept` | The name of the accepting key (`enter`, `ctrl-y`), then the accepted value. |

## Exit status

| Status | Meaning |
|---|---|
| 0 | A record was accepted. |
| 1 | Enter was pressed with no matches. Nothing is written. |
| 2 | An error occurred, such as an invalid option or no `/dev/tty`. |
| 130 | The user aborted. |

## Keys

| Action | Keys |
|---|---|
| Move down | Down, Ctrl-N, Ctrl-J |
| Move up | Up, Ctrl-P, Ctrl-K |
| Page down, page up | PgDn, PgUp |
| Delete a character | Backspace |
| Delete a word | Ctrl-W |
| Clear the query | Ctrl-U |
| Cycle the preview: right, bottom, hidden | Ctrl-/ |
| Accept | Enter, and each `--accept` key |
| Abort | Esc, Ctrl-C, Ctrl-G |

Keys aren't configurable.

## Layout

From the top: the header (if any), the prompt, then the list. The preview
starts on the right at half the width.

## Matching

Matching compares bytes and ignores ASCII case.

| Mode | A record matches when | Highlight |
|---|---|---|
| Fuzzy (default) | Every query byte appears in the label, in order. | The positions fzy's scoring picks. |
| Exact (`-e`) | The query appears contiguously in the label. | The first occurrence. |

With `--order rank`, matches are sorted by fzy's score, highest first. An
empty query matches every record and keeps input order.

As in fzy, fuzzy mode neither scores nor highlights a label over 1024 bytes.
It still matches, and ranks below the scored matches.

Values are output byte for byte. Labels that aren't valid UTF-8 are
displayed with replacement characters.
