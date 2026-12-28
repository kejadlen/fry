# fry reference

## Synopsis

```
fry [OPTIONS]
```

fry reads records from stdin and draws its interface full-screen on
`/dev/tty`. It writes the accepted record to stdout, or
with `--multi`, each accepted record.

Records have to come from a pipe or a file. When stdin is a terminal, fry
exits with status 2.

## Options

| Option | Description |
|---|---|
| `-q`, `--query <TEXT>` | Start with `TEXT` as the query. |
| `-0`, `--read0` | Records end in NUL instead of newline. |
| `-k`, `--keyed` | Each record is `value<TAB>label`, split on the first tab. fry matches and displays the label and outputs the value. A record without a tab is its own value and label. |
| `-e`, `--exact` | Match the query as a substring instead of fuzzily. |
| `-m`, `--multi` | Select any number of records, and accept them all. See [Selecting several records](#selecting-several-records). |
| `--order <rank\|input>` | `rank` (default) sorts matches by score. `input` keeps them in input order. |
| `--frecency <cwd\|all>` | Remember each accepted value, and rank records higher the more often and recently they were picked. `cwd` counts picks made in the current directory, and `all` counts picks made anywhere. See [Frecency](#frecency). |
| `--header <TEXT>` | Show `TEXT` on a line above the prompt. |
| `--preview <CMD>` | Run `sh -c CMD` for the highlighted record and show its output beside the list. Each `{}` in `CMD` becomes the record's value, shell-quoted, so don't put quotes around `{}`. |
| `--accept <KEYS>` | Extra keys that accept, as Enter does, comma-separated, such as `ctrl-y,ctrl-o`. |
| `-V`, `--version` | Print fry's [version](#version) and exit. |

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
and Enter. With `--multi`, `tab` and `shift-tab` are errors too.

### Version

`--version` prints `fry` and the version, which is the UTC time of the build
and what it was built from:

| Build | Version |
|---|---|
| Release | `YYYY-MM-DD-HHMM+SHA`, with the commit's short SHA. |
| Local | `YYYY-MM-DD-HHMM+CHANGE-dev`, with the jj change ID, or `unknown` without jj or a jj repository. |

## Output

Each output record ends with the input delimiter: a newline, or NUL with
`--read0`.

| Mode | Output |
|---|---|
| Without `--accept` | The accepted value. |
| With `--accept` | The name of the accepting key (`enter`, `ctrl-y`), then the accepted value. |

With `--multi`, there can be several accepted values, each its own output
record. The key's name is written once, before them.

## Exit status

| Status | Meaning |
|---|---|
| 0 | At least one record was accepted, or `--version` printed the version. |
| 1 | Enter or an `--accept` key was pressed with no matches and nothing selected. Nothing is written. |
| 2 | An error occurred, such as an invalid option, a terminal on stdin, or no `/dev/tty`. A crash (panic) counts as an error. |
| 130 | The user aborted, or fry received SIGHUP, SIGINT, or SIGTERM. |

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
| With `--multi`, select or deselect, then move down | Tab |
| With `--multi`, select or deselect, then move up | Shift-Tab |
| Accept | Enter, and each `--accept` key |
| Abort | Esc, Ctrl-C, Ctrl-G |

Keys aren't configurable. Ctrl-H also deletes a character, since some
terminals send it for Backspace, unless `--accept` lists it.

## Layout

From the top: the header (if any), the prompt, then the list. The preview
starts on the right at half the width.

## Highlight

Changing the query highlights the first match in the list. With
`--order rank`, that is the best match. With `--order input`, it is the
earliest match in the input, even if a later one scores higher. As records
arrive, the highlight stays on the first match in the list until a key moves
it. After that, it stays on its record.

## Selecting several records

With `--multi`, Tab and Shift-Tab select the highlighted record, or deselect
it if it's already selected. Each selected record has a magenta bar beside it.
The right end of the prompt's row shows how many are selected, such as
`2 selected`, if that takes at most half of the row.

Records stay selected when the query changes, even if they no longer match.
Accepting outputs every selected record in the order they were selected, and
leaves out the highlighted record unless it's selected too. If nothing is
selected, it outputs the highlighted record, as without `--multi`.

## Preview output

The pane shows the command's stdout and stderr together. Colors and text
attributes are kept, and other control sequences are dropped. Lines are cut
off at the pane's edge. Output past 1 MiB is cut off, and the command is
killed.

## Matching

Matching compares bytes and ignores ASCII case.

| Mode | A record matches when | Highlight |
|---|---|---|
| Fuzzy (default) | Every query byte appears in the label, in order. | The positions fzy's scoring picks. |
| Exact (`-e`) | The query appears contiguously in the label. | The first occurrence. |

With `--order rank`, matches are sorted by fzy's score, highest first. An
empty query matches every record and keeps input order, unless
[`--frecency`](#frecency) moves some up.

As in fzy, fuzzy mode neither scores nor highlights a label over 1024 bytes.
It still matches, and ranks below the scored matches.

Values are output byte for byte. Labels that aren't valid UTF-8 are
displayed with replacement characters.

### Frecency

With `--frecency`, fry saves each value it outputs, with the time and the
current directory. Later runs add a boost to the score of records with the
same value:

- One new pick adds 0.5, and more picks bring the boost closer to 1. For
  comparison, a match on consecutive letters scores 1 for each letter after
  the first.
- A pick counts half as much every 7 days, and is deleted after 90.
- With an empty query, records with a boost come first, highest first, and
  the rest follow in input order.
- A label over 1024 bytes is boosted only while the query is empty.
- With `--order input`, picks are saved but the order doesn't change.

Every picker that uses `--frecency` shares the same picks, and both `cwd` and
`all` save them in the same way. Runs without it neither save nor use them.

The picks are in a SQLite database at `$XDG_STATE_HOME/fry/frecency.db`, or
under `~/.local/state` if `XDG_STATE_HOME` isn't set to an absolute path. If
`HOME` isn't set, or fry can't read the database at the start, that's an
error. If fry can't save a pick, it prints a warning to stderr, and the output
and exit status stay the same. To forget every pick, delete the file.
