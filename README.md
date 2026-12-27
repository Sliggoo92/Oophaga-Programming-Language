# Oophaga

A statically typed, general-purpose language. `oophagac` compiles `.ooph` files
to native programs by generating C and building it with GCC or Clang.

## Requirements

- Rust 1.75 or newer (https://rustup.rs)
- GCC or Clang. On Windows, use MinGW-w64 GCC and set `CC=gcc` (MSVC is not supported).

## Build and test

    cargo build --release
    cargo test --release

## Use

    cargo run --release -- run examples/tour.ooph
    cargo run --release -- build examples/hello.ooph -o hello
    cargo run --release -- emit-asm examples/hello.ooph
    cargo run --release -- emit-c examples/hello.ooph
    cargo run --release -- check examples/hello.ooph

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
