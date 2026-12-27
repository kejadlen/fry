# fry

fry (pronounced "furry") is a fuzzy finder for the terminal. It reads
candidates from stdin, lets you narrow them with a query, and prints the
one you pick. Ranking uses [fzy]'s scoring algorithm.

fry is built for one setup: zsh, Neovim, and the Rex terminal. It covers
what that setup's pickers need, such as file, directory, history, and buffer
pickers, and leaves out the rest of fzf's and fzy's interfaces.

[fzy]: https://github.com/jhawthorn/fzy

## Status

fry is implemented as the [reference](docs/reference.md) describes. To install
it, run `just install`.

## Example

The following command picks a file with a preview and prints its path:

```sh
fd --type f | fry --preview 'bat --color=always {}'
```

fry draws on `/dev/tty` full-screen, so run it where it can take the whole
terminal, such as a Rex float.

## Documentation

- [Reference](docs/reference.md): flags, output, exit status, keys, and
  matching rules.
- [Architecture](docs/architecture.md): fry's modules and how data moves
  between them.
- [Decisions](docs/adr/README.md): why fry is shaped the way it is.

## Credits

fry's matcher ports fzy's algorithm. fzy is MIT-licensed, copyright 2014
John Hawthorn.
