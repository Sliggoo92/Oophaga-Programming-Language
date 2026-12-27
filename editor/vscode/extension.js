// Underlines compiler errors. It runs `oophagac check` on open and on save.
const vscode = require("vscode");
const { execFile } = require("child_process");
const path = require("path");

const LINE = /^(.+?):(\d+):(\d+): error: (.*)$/;

/** Turns compiler output into a list per file. */
function parse(output) {
  const found = new Map();
  for (const text of output.split(/\r?\n/)) {
    const m = LINE.exec(text);
    if (!m) continue;
    const list = found.get(m[1]) || [];
    list.push({ line: Math.max(0, m[2] - 1), column: Math.max(0, m[3] - 1), message: m[4] });
    found.set(m[1], list);
  }
  return found;
}

function activate(context) {
  const problems = vscode.languages.createDiagnosticCollection("oophaga");
  const reported = new Map(); // checked file -> files it put errors on
  let warned = false;

  function check(document) {
    if (document.languageId !== "oophaga" || document.uri.scheme !== "file") return;
    const file = document.uri.fsPath;
    const compiler = vscode.workspace.getConfiguration("oophaga").get("compilerPath");
    // A file without `main` is a module; that one message is not an error for it.
    execFile(compiler, ["check", file], { cwd: path.dirname(file) }, (error, _out, stderr) => {
      if (error && error.code === "ENOENT") {
        if (!warned) vscode.window.showWarningMessage("Oophaga: set 'oophaga.compilerPath' to your oophagac program.");
        warned = true;
        return;
      }
      for (const name of reported.get(file) || []) problems.delete(vscode.Uri.file(name));
      const found = parse(stderr);
      for (const [name, list] of found) {
        const items = list
          .filter((p) => p.message !== "no 'main' function found")
          .map((p) => {
            const range = new vscode.Range(p.line, p.column, p.line, p.column + 1);
            return new vscode.Diagnostic(range, p.message, vscode.DiagnosticSeverity.Error);
          });
        problems.set(vscode.Uri.file(name), items);
      }
      reported.set(file, [...found.keys()]);
    });
  }

  context.subscriptions.push(
    problems,
    vscode.workspace.onDidOpenTextDocument(check),
    vscode.workspace.onDidSaveTextDocument(check)
  );
  vscode.workspace.textDocuments.forEach(check);
}

module.exports = { activate, parse };
