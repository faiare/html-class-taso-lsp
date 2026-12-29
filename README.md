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
- Completion of Tailwind CSS classes and variants, for Tailwind CSS 3.0 and later. It works after
  variants (`md:hover:`), an important mark (`!`), a prefix, and `/` for modifiers such as
  `bg-red-500/50`
- The same in `@apply`, in stylesheets and `<style>` elements. Tailwind CSS 3 can also apply the
  classes of the same stylesheet, so these are offered there as well. Less rewrites a few names, such
  as `inset-0.5`, before Tailwind CSS sees them
- Hover for the classes in stylesheets, and for Tailwind CSS classes with the CSS that Tailwind CSS
  generates for them. This includes classes that are not in the completion list, such as `p-[3px]`
- Go to definition for the classes in stylesheets

Matches at the beginning of a name come first, then matches in the middle. A list holds at most 200
items; clients ask again as you type.

## Stylesheets

The server reads the `.css`, `.scss` and `.less` files of the workspace, except in directories for
dependencies and build output (`node_modules`, `vendor`, `target`, `build`, `coverage`, `dist`,
`out`, and names that begin with `.`). CSS Modules (`*.module.*`) are left out. In a workspace with
several folders, a document uses the files of its own folder.

Files outside that set are read when a stylesheet reaches them through `@import`, `@use` or
`@forward`: relative paths, and packages in `node_modules` (`bootstrap/scss/bootstrap`, `~package`,
`pkg:package`, and the `exports`, `sass`, `less`, `style` and `main` fields of `package.json`).
These are not followed:

- Aliases defined by build tools, such as `@/styles/a.css`, and URLs
- Imports in a `<style>` element, and stylesheets imported by JavaScript

At most 2,000 such files, 64 MB in total, are read.

## Tailwind CSS

The server has no built-in list of Tailwind classes. It runs the copy of Tailwind CSS that is
installed in the project, together with the project's configuration and plugins, in an embedded
JavaScript engine ([QuickJS](https://github.com/quickjs-ng/quickjs)). The list therefore matches the
installed version and the project's theme.

- With version 4, the server starts from each `.css` file that imports `tailwindcss`, directly or
  through other stylesheets and packages. A file that another stylesheet imports is read only as a
  part of that stylesheet.
- With version 3, it starts from each `tailwind.config.{js,cjs,mjs,ts,cts,mts}`.
- When there are several, a document uses the one nearest to it.
- Without an installed `tailwindcss` package, only the classes in stylesheets are completed.

The list is made in the background, from the saved files. It is made again when the entry, a file it
uses, or the installed packages change, which requires a client that supports
`workspace/didChangeWatchedFiles` with dynamic registration. With other clients, saving the entry in
the editor is enough for changes in the entry itself. If it fails, the previous list stays in use.

Opening a project runs its Tailwind configuration, as building the project does. The code has no means
to write files, use the network or start other programs. It can read any file that you can read,
including files outside the workspace, except those under `/proc`, `/sys` and `/dev`. What it reads can
appear only in the completion list, in the hover and in the log on standard error.

The configuration runs in a separate process: the server starts its own executable again for each
entry, one at a time, without your environment variables. The process is stopped after 20 seconds, or
when it uses more than 1 GB of memory (on macOS and Linux). If it crashes or is stopped, the server
keeps running, and the entry is tried again when a file it depends on changes.

Hovering over a class starts another such process, which asks Tailwind CSS for the CSS of the class.
It stays for the next hover, so only the first one waits for the configuration, and ends one second
after the last. There is at most one at a time, and it is stopped when it needs more than 20 seconds to
start or 5 seconds for a class. A class that is in a stylesheet but not in the list of Tailwind CSS is
shown without asking. The CSS is shown as Tailwind CSS generates it, except for the `@property` rules
that version 4 adds at the top level. With version 4, sizes and colors are references to theme variables.

Before either process runs any code of the project, the operating system takes away what the code should
not be able to do, in case it escapes from the JavaScript engine:

- On macOS, the process cannot write files, use the network or start programs.
- On Linux, the process cannot use the network, start programs, reach other processes, or change the
  permissions, owner or times of files. This uses seccomp. Writing files is blocked by
  [Landlock](https://docs.kernel.org/userspace-api/landlock.html), which needs Linux 5.13 or later
  (6.2 or later to block truncating files as well).

Where a part of this is not available, the server says once in the log what is missing, and extracts
the list without it. This happens with older kernels, in containers that do not allow Landlock or
seccomp, and on macOS when the server itself already runs in a sandbox. On Windows, nothing of this
applies.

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

`tools/fuzz/fuzz.py` drives the server with random edits and requests, and checks that every request
is answered correctly and that the answers do not depend on the order of the edits. It needs a
release build and Python 3.9 or later.

```sh
cargo build --release
python3 -I tools/fuzz/fuzz.py
```

## License

[MIT](LICENSE). The licenses of the included software are in
[`THIRD_PARTY_LICENSES`](THIRD_PARTY_LICENSES) and [`RUST_LICENSES`](RUST_LICENSES).
