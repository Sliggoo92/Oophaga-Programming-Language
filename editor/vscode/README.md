# Oophaga for VS Code

Syntax highlighting, bracket handling, and errors underlined when you open or save a file.
There is no autocomplete or go-to-definition yet.

1. Build the compiler: `cargo build --release` in the project folder.
2. Copy this `vscode` folder to your extensions folder as `oophaga`
   (`~/.vscode/extensions/oophaga`, or `%USERPROFILE%\.vscode\extensions\oophaga` on Windows).
3. Restart VS Code, then set **Oophaga: Compiler Path** to `target/release/oophagac` (full path).

If VS Code does not pick up the copied folder, package it with `npx @vscode/vsce package`
and install the `.vsix` with "Extensions: Install from VSIX".
