# fry

fry (pronounced "furry") is a fuzzy finder for the terminal. It reads
candidates from stdin, lets you narrow them with a query, and prints the
one you pick, or several with `--multi`. Ranking uses [fzy]'s scoring algorithm.

fry is built for one setup: zsh, Neovim, and the Rex terminal. It covers
what that setup's pickers need, such as file, directory, history, and buffer
pickers, and leaves out the rest of fzf's and fzy's interfaces.

[fzy]: https://github.com/jhawthorn/fzy

## Status

fry is implemented as the [reference](docs/reference.md) describes.

## Install

Each [release] has builds for macOS on Apple silicon, and for Linux on x86-64
and ARM64. Install one in either of the following ways:

- With [DotSlash], download the release's `fry` file. It fetches the build for
  your machine the first time it runs:

  ```sh
  curl -fL -o ~/.local/bin/fry https://github.com/kejadlen/fry/releases/latest/download/fry
  chmod +x ~/.local/bin/fry
  ```

- Without DotSlash, extract `fry` from the archive for your machine. For
  example, on macOS:

  ```sh
  curl -fL https://github.com/kejadlen/fry/releases/latest/download/fry-aarch64-apple-darwin.tar.gz |
    tar -xzf - -C ~/.local/bin fry
  ```

  The Linux archives are `fry-x86_64-unknown-linux-musl.tar.gz` and
  `fry-aarch64-unknown-linux-musl.tar.gz`.

To update, download it again. To install from a checkout instead, run
`just install`.

[release]: https://github.com/kejadlen/fry/releases
[DotSlash]: https://dotslash-cli.com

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

## License and credits

fry is under the [MIT license](LICENSE).

fry's matcher ports fzy's algorithm. fzy is also MIT-licensed, copyright
2014 John Hawthorn, and its [notice](licenses/fzy.txt) comes with each release.
