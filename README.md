# Oophaga

A statically typed, general-purpose language. `oophaga` compiles `.ooph` files
to native programs by generating C and building it with GCC or Clang.

## Install

The download includes its own C compiler. You do not need Rust, GCC or anything else.

**Linux and macOS**

    curl -fsSL https://github.com/OWNER/REPO/releases/latest/download/install.sh | OOPHAGA_REPO=OWNER/REPO sh

**Windows (PowerShell)**

    $env:OOPHAGA_REPO="OWNER/REPO"; irm https://github.com/OWNER/REPO/releases/latest/download/install.ps1 | iex

Or unpack a download and run `./install.sh` (double-click `install.cmd` on Windows).
Then open a new terminal.

## Use

    oophaga example.ooph              build and run
    oophaga build example.ooph        make a program
    oophaga check example.ooph        report errors only
    oophaga fmt example.ooph          tidy the source
    oophaga debug example.ooph        step through it
    oophaga add <git url>             add a library
    oophaga --help

## Publishing a release

Push a tag such as `v0.3.0`. The workflow in `.github/workflows/release.yml` tests the compiler,
builds the four downloads and publishes them. Replace `OWNER/REPO` above with this repository.

## Working on the compiler

This part needs Rust 1.75 or newer and a C compiler.

    cargo test --release
    cargo run --release -- example.ooph
    cargo install --path .

`python3 packaging/release.py linux-x86_64` builds one download by hand
(needs `pip install ziglang cargo-zigbuild`).

## Editor

A VS Code extension is in [editor/vscode](editor/vscode/README.md).

## Documentation

- [docs/LANGUAGE.md](docs/LANGUAGE.md): language and built-in API reference
- [docs/DECISIONS.md](docs/DECISIONS.md): choices to review and known limits

## Layout

    src/lexer.rs, parser.rs   source to syntax tree
    src/check/                types, rules and lowering
    src/ir.rs                 the typed program passed to the back end
    src/codegen.rs            C generation
    runtime/oophaga.h         collector, arithmetic, collections, printing
    examples/                 sample programs (start with todo.ooph) and expected output
    tests/                    end-to-end tests
