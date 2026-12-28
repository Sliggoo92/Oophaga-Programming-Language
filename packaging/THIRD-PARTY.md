# Third-party software in the downloads

The `zig/` folder is Zig (https://ziglang.org), used unchanged as the C compiler, apart from
leaving out its HTML documentation. Zig is under the MIT licence: see `zig/LICENSE`.
It includes LLVM and Clang (Apache 2.0 with LLVM exceptions) and the C libraries for the systems
it targets, each under its own licence inside `zig/lib/`.
