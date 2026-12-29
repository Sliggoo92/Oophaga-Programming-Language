# Oophaga for VS Code

Syntax highlighting, errors on open and save, autocomplete, and **Format Document**.
You can also set breakpoints in `.ooph` files.

## Install

1. Build the compiler: `cargo build --release` in the project folder.
2. Copy this `vscode` folder to your extensions folder as `oophaga`
   (`~/.vscode/extensions/oophaga`, or `%USERPROFILE%\.vscode\extensions\oophaga` on Windows).
3. Restart VS Code, then set **Oophaga: Compiler Path** to `target/release/oophaga` (full path).

If VS Code does not pick up the copied folder, package it with `npx @vscode/vsce package`
and install the `.vsix` with "Extensions: Install from VSIX".

## Debugging

Install a debugger extension (CodeLLDB is a good one), build with
`oophaga build app.ooph --debug -o app`, then use this `.vscode/launch.json`:

```json
{
  "version": "0.2.0",
  "configurations": [
    { "type": "lldb", "request": "launch", "name": "Debug Oophaga", "program": "${workspaceFolder}/app" }
  ]
}
```
