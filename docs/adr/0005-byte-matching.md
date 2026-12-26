# 0005: Match on bytes, ignoring ASCII case

Date: 2026-12-26
Status: Accepted

## Context

fry's input is mostly file paths, which on Unix are arbitrary bytes and not
always valid UTF-8. fzy matches and scores bytes and folds only ASCII case.
fzf decodes to Unicode and uses smart case, where an uppercase letter in the
query makes the match case-sensitive.

## Decision

Match and score raw bytes, ignoring ASCII case, as fzy does. Output values
byte for byte. Decode labels as UTF-8 only for display, replacing invalid
sequences.

One fzy behavior is deliberately not kept. fzy's match test lets a
lowercase query letter match either case, but an uppercase one matches only
uppercase, while its scoring lowercases both sides. fry ignores case in
both.

## Consequences

- A non-UTF-8 filename comes back out unchanged.
- Non-ASCII letters match only their exact bytes, so `é` doesn't match `É`.
- fry has no smart case. A capital letter in the query doesn't narrow the
  results.
