mod ast;
mod check;
mod cimport;
mod codegen;
mod diag;
mod ir;
mod lexer;
mod parser;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

use codegen::Profile;
use ast::Import;
use diag::{Error, Pos};
use lexer::Tok;

const USAGE: &str = "oophaga - the Oophaga compiler

usage:
  oophaga <file.ooph> [args...]        build and run
  oophaga <command> <file.ooph> [options]

commands:
  run        build and run
  build      build a native program (bare-metal: an object file)
  check      report errors only
  emit-c     write the generated C
  emit-asm   write optimized assembly

options:
  -o <path>                                  where to write the result
  --profile managed|embedded|bare-metal      default: managed
  --heap <bytes>                             pool size for embedded and bare-metal
  -- <args...>                               with run: arguments for the program
  --version, --help

Needs GCC or Clang. CC picks the compiler; OOFLAGS adds flags to it.";

#[derive(Default)]
struct Loader {
    program: ast::Program,
    files: Vec<PathBuf>,
    /// Syntax errors that were recovered from.
    errors: Vec<(PathBuf, Error)>,
    c_headers: Vec<CHeader>,
}

/// A C header imported under a name, and what the program mentions from it.
struct CHeader {
    id: u32,
    alias: String,
    include: String,
    /// Where to look for its library or source file.
    path: String,
    used: BTreeSet<String>,
    pos: Pos,
    file: PathBuf,
}

impl Loader {
    /// Parses a file after everything it imports, so their globals start first.
    fn load(&mut self, path: &Path) -> Result<u32, (PathBuf, Error)> {
        let fail = |pos, msg| (path.to_path_buf(), Error { pos, msg });
        let full = path
            .canonicalize()
            .map_err(|e| fail(Pos::default(), format!("cannot open: {e}")))?;
        if let Some(i) = self.files.iter().position(|f| *f == full) {
            return Ok(i as u32);
        }
        let id = self.files.len() as u32;
        if id >= 1000 {
            return Err(fail(Pos::default(), "too many files".into()));
        }
        self.files.push(full);
        self.program.imports.push(Vec::new());
        self.program.namespaces.push(String::new());
        self.program.renames.push(Default::default());
        let src = std::fs::read_to_string(path).map_err(|e| fail(Pos::default(), e.to_string()))?;
        let mut own = ast::Program::default();
        let tokens = lexer::lex(&src, id).map_err(|e| (path.to_path_buf(), e))?;
        // Every `a.b` pair, so only the C names a file mentions get declared.
        let mentions: Vec<(String, String)> = tokens
            .windows(3)
            .filter_map(|w| match (&w[0].tok, &w[1].tok, &w[2].tok) {
                (Tok::Ident(a), Tok::Sym("."), Tok::Ident(b)) => Some((a.clone(), b.clone())),
                (Tok::Ident(a), Tok::Sym("."), Tok::Keyword(b)) => Some((a.clone(), b.to_string())),
                _ => None,
            })
            .collect();
        let mut parser = parser::Parser::new(tokens);
        let imports = parser.file(&mut own).map_err(|e| (path.to_path_buf(), e))?;
        if !parser.errors.is_empty() {
            self.errors.extend(parser.errors.into_iter().map(|e| (path.to_path_buf(), e)));
        }
        // Names declared under `namespace N;` are known elsewhere as `N.name`.
        if let Some(ns) = own.namespaces.first() {
            let full = |n: &mut String, keep_main: bool| {
                if !(keep_main && n == "main") {
                    *n = format!("{ns}.{n}");
                }
            };
            own.types.iter_mut().for_each(|d| full(&mut d.name, false));
            own.globals.iter_mut().for_each(|g| full(&mut g.name, false));
            own.funcs.iter_mut().for_each(|f| full(&mut f.name, id == 0));
            own.externs.iter_mut().for_each(|f| full(&mut f.name, false));
            self.program.namespaces[id as usize] = ns.clone();
        }
        let folder = path.parent().unwrap_or(Path::new("."));
        for source in &own.sources {
            let file = folder.join(source);
            if !file.is_file() {
                return Err(fail(Pos { file: id, line: 1, col: 1 }, format!("cannot find '{source}'")));
            }
            self.program.sources.push(file.to_string_lossy().into_owned());
        }
        self.program.links.append(&mut own.links);
        for Import { path: name, alias, pos } in imports {
            let next = path.parent().unwrap_or(Path::new(".")).join(&name);
            if name.ends_with(".h") {
                let Some(alias) = alias else {
                    return Err(fail(pos, format!("name the C import: import \"{name}\" as something;")));
                };
                let used = mentions.iter().filter(|m| m.0 == alias).map(|m| m.1.clone());
                let (include, location) = if next.is_file() {
                    let full = next.canonicalize().map_err(|e| fail(pos, e.to_string()))?;
                    // Forward slashes work on every compiler.
                    let text = full.to_string_lossy().replace('\\', "/").replace("//?/", "");
                    (format!("#include \"{text}\"\n"), text)
                } else {
                    (format!("#include <{name}>\n"), name.clone())
                };
                let found = self.c_headers.iter_mut().find(|h| h.alias == alias);
                let header_id = match found {
                    Some(h) if h.include == include => {
                        h.used.extend(used);
                        h.id
                    }
                    Some(_) => return Err(fail(pos, format!("'{alias}' already names another header"))),
                    None => {
                        let header_id = self.files.len() as u32;
                        self.files.push(PathBuf::from(&name));
                        self.program.imports.push(Vec::new());
                        self.program.namespaces.push(alias.clone());
                        self.program.renames.push(Default::default());
                        let used = used.collect();
                        let file = path.to_path_buf();
                        self.c_headers.push(CHeader { id: header_id, alias, include, path: location, used, pos, file });
                        header_id
                    }
                };
                self.program.imports[id as usize].push(header_id);
                continue;
            }
            if !next.is_file() {
                return Err(fail(pos, format!("cannot find '{name}'")));
            }
            let other = self.load(&next)?;
            self.program.imports[id as usize].push(other);
            if let Some(alias) = alias {
                let ns = self.program.namespaces[other as usize].clone();
                self.program.renames[id as usize].insert(alias, ns);
            }
        }
        self.program.externs.append(&mut own.externs);
        self.program.types.append(&mut own.types);
        self.program.globals.append(&mut own.globals);
        self.program.funcs.append(&mut own.funcs);
        Ok(id)
    }
}

impl Loader {
    /// Reads the C headers, once every file has said what it uses.
    fn import_c(&mut self) -> Result<(), (PathBuf, Error)> {
        for h in &self.c_headers {
            let pos = Pos { file: h.id, line: 1, col: 1 };
            let found = cimport::import(&h.include, &h.alias, &h.used, pos)
                .map_err(|e| (h.file.clone(), Error { pos: h.pos, msg: e.msg }))?;
            self.program.types.extend(found.types);
            self.program.externs.extend(found.externs);
            // Constants go first so that the program's own globals can use them.
            let rest = std::mem::replace(&mut self.program.globals, found.globals);
            self.program.globals.extend(rest);
            self.program.type_aliases.extend(found.aliases);
            for (name, why) in found.problems {
                self.program.c_problems.insert(format!("{}.{name}", h.alias), why);
            }
        }
        Ok(())
    }
}

struct Built {
    c: String,
    /// Extra inputs for the C compiler when linking.
    link: Vec<String>,
}

fn compile(path: &Path, profile: Profile, build: bool) -> Result<Built, String> {
    let report = |file: &Path, e: &Error| format!("{}:{}:{}: error: {}", file.display(), e.pos.line, e.pos.col, e.msg);
    let mut loader = Loader::default();
    let loaded = loader.load(path).and_then(|_| loader.import_c());
    let mut problems: Vec<String> = loader.errors.iter().map(|(f, e)| report(f, e)).collect();
    if let Err((f, e)) = loaded {
        problems.push(report(&f, &e));
    }
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    let names: Vec<String> = loader
        .files
        .iter()
        .map(|f| f.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()))
        .collect();
    let program = check::check(&loader.program, names, profile != Profile::BareMetal, profile == Profile::Managed)
        .map_err(|list| {
            let lines: Vec<String> = list.iter().map(|e| report(&loader.files[e.pos.file as usize], e)).collect();
            lines.join("\n")
        })?;
    let c = codegen::emit(&program, profile);
    let mut link = Vec::new();
    if !loader.program.sources.is_empty() {
        link.extend(["-x".to_string(), "none".to_string()]);
        link.extend(loader.program.sources.iter().cloned());
    }
    link.extend(loader.program.links.iter().map(|l| format!("-l{l}")));
    // A C file beside an imported header is compiled in; otherwise find its library.
    let mut libraries = Vec::new();
    for h in &loader.c_headers {
        let source = Path::new(&h.path).with_extension("c");
        if source.is_file() {
            link.extend(["-x".to_string(), "none".to_string(), source.to_string_lossy().into_owned()]);
        } else if build {
            libraries.extend(cimport::library(&h.path));
        }
    }
    link.extend(libraries);
    if c.contains("\n#define OO_USE_THREADS") {
        link.push("-pthread".into());
    }
    if c.contains("\n#define OO_USE_NET") && cfg!(windows) {
        link.push("-lws2_32".into());
    }
    Ok(Built { c, link })
}

/// The C compiler and its leading arguments: `CC` if set, else the Zig that
/// ships next to `oophaga`, else one installed on the system.
pub fn c_compiler() -> Vec<String> {
    if let Ok(cc) = std::env::var("CC") {
        return vec![cc];
    }
    let zig = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("zig").join(format!("zig{}", std::env::consts::EXE_SUFFIX))));
    if let Some(zig) = zig.filter(|z| z.is_file()) {
        let path = zig.to_string_lossy().replace("\\\\?\\", "");
        // Zig turns on traps for undefined behaviour unless told not to.
        // `-s` leaves out debug data, which keeps programs small.
        let mut command = vec![path, "cc".into(), "-fno-sanitize=undefined".into(), "-s".into()];
        // Without the system's C headers Zig would pick a different C library,
        // and the program would not start. Name the one the system has.
        let headers = std::path::Path::new("/usr/include/stdio.h").is_file();
        let glibc = ["/lib64/ld-linux-x86-64.so.2", "/lib/ld-linux-aarch64.so.1"]
            .iter()
            .any(|p| std::path::Path::new(p).exists());
        let target = if cfg!(all(windows, target_arch = "x86_64")) {
            Some("x86_64-windows-gnu".to_string())
        } else if cfg!(target_os = "linux") && glibc && !headers {
            Some(format!("{}-linux-gnu.2.17", std::env::consts::ARCH))
        } else {
            None
        };
        if let Some(t) = target {
            command.extend(["-target".to_string(), t]);
        }
        return command;
    }
    let found = ["cc", "gcc", "clang"].into_iter().find(|c| Command::new(c).arg("--version").output().is_ok());
    vec![found.unwrap_or("cc").to_string()]
}

/// Runs the C compiler on `c`, passing `extra` (for example `-S`).
fn cc(c: &str, out: &Path, extra: &[String], link: Option<&[String]>) -> Result<(), String> {
    use std::io::Write;
    use std::process::Stdio;

    let base = c_compiler();
    let compiler = base.join(" ");
    let mut cmd = Command::new(&base[0]);
    cmd.args(&base[1..]).args(["-std=gnu11", "-O2", "-w"]).args(extra);
    if let Ok(flags) = std::env::var("OOFLAGS") {
        cmd.args(flags.split_whitespace());
    }
    cmd.arg("-o").arg(out).args(["-x", "c", "-"]);
    if let Some(link) = link {
        cmd.args(link).arg("-lm");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start C compiler '{compiler}': {e}"))?;
    let written = child.stdin.take().expect("piped").write_all(c.as_bytes());
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("the C compiler failed (check your 'extern' declarations and libraries; otherwise this is a bug in oophaga)".into());
    }
    written.map_err(|e| e.to_string())
}

fn real_main() -> Result<i32, String> {
    let mut args = std::env::args().skip(1);
    let first = args.next().ok_or(USAGE)?;
    match first.as_str() {
        "--version" | "-V" => {
            println!("oophaga {}", env!("CARGO_PKG_VERSION"));
            return Ok(0);
        }
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            return Ok(0);
        }
        _ => {}
    }
    let (mut out, mut profile, mut heap) = (None, Profile::Managed, None);
    let mut passed = Vec::new();
    // `oophaga file.ooph a b` runs the file and hands it `a b`.
    let (cmd, file) = if first.ends_with(".ooph") {
        passed = args.by_ref().collect();
        ("run".to_string(), PathBuf::from(first))
    } else {
        (first, PathBuf::from(args.next().ok_or(USAGE)?))
    };
    while let Some(flag) = args.next() {
        // Everything after `--` belongs to the program being run.
        if flag == "--" && cmd == "run" {
            passed = args.by_ref().collect();
            break;
        }
        let value = args.next().ok_or(USAGE)?;
        match flag.as_str() {
            "-o" => out = Some(PathBuf::from(value)),
            "--heap" => heap = Some(value.parse::<u32>().map_err(|_| "--heap needs a number of bytes")?),
            "--profile" => {
                profile = match value.as_str() {
                    "managed" => Profile::Managed,
                    "embedded" => Profile::Embedded,
                    "bare-metal" => Profile::BareMetal,
                    _ => return Err("the profile is managed, embedded or bare-metal".into()),
                }
            }
            _ => return Err(USAGE.into()),
        }
    }
    if !["build", "run", "check", "emit-c", "emit-asm"].contains(&cmd.as_str()) {
        return Err(USAGE.into());
    }
    if file.extension().map_or(true, |e| e != "ooph") {
        return Err("source files must end in .ooph".into());
    }
    if cmd == "run" && profile == Profile::BareMetal {
        return Err("a bare-metal program cannot be run here; use 'build' and link it for your device".into());
    }
    let Built { c, link } = compile(&file, profile, cmd == "run" || cmd == "build" && profile != Profile::BareMetal)?;

    let mut flags = Vec::new();
    if let Some(n) = heap {
        flags.push(format!("-DOO_HEAP_SIZE={n}"));
    }
    let bare = profile == Profile::BareMetal;
    if bare {
        flags.push("-ffreestanding".into());
    }
    let with = |more: &str| -> Vec<String> { flags.iter().cloned().chain([more.to_string()]).collect() };
    let stem = PathBuf::from(file.file_stem().expect("has a name"));
    let exe_ext = std::env::consts::EXE_EXTENSION;
    match cmd.as_str() {
        "check" => {}
        "emit-c" => {
            let out = out.unwrap_or_else(|| stem.with_extension("c"));
            // Keep `--heap` when the C is built by hand.
            let c = heap.map_or(c.clone(), |n| format!("#define OO_HEAP_SIZE {n}\n{c}"));
            std::fs::write(&out, c).map_err(|e| format!("{}: {e}", out.display()))?;
        }
        "emit-asm" => cc(&c, &out.unwrap_or_else(|| stem.with_extension("s")), &with("-S"), None)?,
        "build" if bare => cc(&c, &out.unwrap_or_else(|| stem.with_extension("o")), &with("-c"), None)?,
        "build" => cc(&c, &out.unwrap_or_else(|| stem.with_extension(exe_ext)), &flags, Some(&link))?,
        _ => {
            let exe = std::env::temp_dir()
                .join(format!("oophaga-run-{}", std::process::id()))
                .with_extension(exe_ext);
            cc(&c, &exe, &flags, Some(&link))?;
            let status = Command::new(&exe).args(&passed).status().map_err(|e| e.to_string());
            let _ = std::fs::remove_file(&exe);
            return Ok(status?.code().unwrap_or(1));
        }
    }
    Ok(0)
}

fn main() {
    match real_main() {
        Ok(code) => exit(code),
        Err(msg) => {
            eprintln!("{msg}");
            exit(1);
        }
    }
}
