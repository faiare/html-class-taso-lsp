# html-class-taso-lsp

A language server that completes class names in HTML and in the languages that embed it, written in
Rust. It speaks the
[Language Server Protocol](https://microsoft.github.io/language-server-protocol/) 3.18 over
standard input and output, and does not need Node.js.

It is developed as a language server of Taso Code, an IDE. It contains no Taso Code-specific
extensions to the protocol, so other LSP clients can use it too. It is meant to run next to the
language servers for HTML, TypeScript, Vue and so on, and answers nothing outside class names.

## Features

- Completion of the classes in the stylesheets of the workspace
- Completion of Tailwind CSS classes and variants, for Tailwind CSS 3.0 and later
- Hover and go to definition for the classes in stylesheets

## Tailwind CSS

The server has no built-in list of Tailwind classes. It runs the copy of Tailwind CSS that is
installed in the project, together with the project's configuration and plugins, in an embedded
JavaScript engine ([QuickJS](https://github.com/quickjs-ng/quickjs)). The list therefore matches the
installed version and the project's theme.

- With version 4, the server starts from each `.css` file that imports `tailwindcss`.
- With version 3, it starts from each `tailwind.config.{js,cjs,mjs,ts,cts,mts}`.
- When there are several, a document uses the one nearest to it.
- Without an installed `tailwindcss` package, only the classes in stylesheets are completed.

Opening a project runs its Tailwind configuration, as building the project does. The code can read
files, but it has no means to write files, use the network or start other programs.

## Installation

Download an archive from the [releases](https://github.com/faiare/html-class-taso-lsp/releases).

| Archive | Platform |
|---|---|
| `aarch64-apple-darwin` | macOS 11.0 or later (Apple silicon) |
| `x86_64-apple-darwin` | macOS 11.0 or later (Intel) |
| `aarch64-unknown-linux-gnu` | Linux with glibc 2.34 or later (arm64) |
| `x86_64-unknown-linux-gnu` | Linux with glibc 2.34 or later (x86_64) |

There are no Windows builds. The macOS executables are not notarized by Apple.

To check a download, put `SHA256SUMS` next to it. The second command uses the GitHub CLI to verify
that the archive was built by this repository's GitHub Actions workflow.

```sh
shasum -a 256 --ignore-missing -c SHA256SUMS
gh attestation verify html-class-taso-lsp-*.tar.gz --repo faiare/html-class-taso-lsp
```

Then unpack it and put `html-class-taso-lsp` in a directory on your `PATH`. There are no
command-line options.

### Building from source

Rust 1.100 or later and a C compiler are required.

```sh
git clone https://github.com/faiare/html-class-taso-lsp
cd html-class-taso-lsp
cargo build --locked --profile dist
```

The executable is `target/dist/html-class-taso-lsp`.

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
```

The server tests check every message against the official LSP 3.18 meta model.

## License

[MIT](LICENSE). The licenses of the included software are in
[`THIRD_PARTY_LICENSES`](THIRD_PARTY_LICENSES) and [`RUST_LICENSES`](RUST_LICENSES).
