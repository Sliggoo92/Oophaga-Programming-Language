// Errors, autocomplete and formatting, all answered by the `oophaga` program.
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

const KINDS = {
  method: "Method", function: "Function", field: "Field", property: "Property",
  variable: "Variable", value: "EnumMember", class: "Class", module: "Module", keyword: "Keyword",
};

/** Turns `label<TAB>kind<TAB>detail` lines into suggestions. */
function parseSuggestions(output) {
  return output
    .split(/\r?\n/)
    .filter((line) => line.includes("\t"))
    .map((line) => {
      const [label, kind, detail] = line.split("\t");
      return { label, kind, detail };
    });
}

/** Runs the compiler with the editor's current text on its input. */
function ask(document, args) {
  const compiler = vscode.workspace.getConfiguration("oophaga").get("compilerPath");
  const cwd = document.uri.scheme === "file" ? path.dirname(document.uri.fsPath) : undefined;
  return new Promise((resolve) => {
    const child = execFile(compiler, args, { cwd, timeout: 10000, maxBuffer: 8 << 20 }, (error, stdout) =>
      resolve(error ? null : stdout)
    );
    if (child.stdin) {
      child.stdin.on("error", () => {});
      child.stdin.end(document.getText());
    }
  });
}

function editing(context) {
  const completions = {
    async provideCompletionItems(document, position) {
      const args = ["complete", document.uri.fsPath, String(position.line + 1), String(position.character + 1)];
      const output = await ask(document, args);
      return parseSuggestions(output || "").map((s) => {
        const item = new vscode.CompletionItem(s.label, vscode.CompletionItemKind[KINDS[s.kind] || "Text"]);
        item.detail = s.detail;
        return item;
      });
    },
  };
  const formatting = {
    async provideDocumentFormattingEdits(document) {
      const output = await ask(document, ["fmt", "-"]);
      if (output === null) return []; // broken code is left as it is
      const all = new vscode.Range(document.positionAt(0), document.positionAt(document.getText().length));
      return [vscode.TextEdit.replace(all, output)];
    },
  };
  context.subscriptions.push(
    vscode.languages.registerCompletionItemProvider("oophaga", completions, "."),
    vscode.languages.registerDocumentFormattingEditProvider("oophaga", formatting)
  );
}

function activate(context) {
  editing(context);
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
        if (!warned) vscode.window.showWarningMessage("Oophaga: set 'oophaga.compilerPath' to your oophaga program.");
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

module.exports = { activate, parse, parseSuggestions };
