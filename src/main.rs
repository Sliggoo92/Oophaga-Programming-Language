mod ast;
mod check;
mod cimport;
mod codegen;
mod complete;
mod diag;
mod fmt;
mod ir;
mod lexer;
mod package;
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
  build      build a native program (bare-metal: an object file); --debug for a debugger;
             --shared for a library another program loads
  debug      build for debugging and start gdb or lldb
  fmt        tidy source files (fmt --check only reports)
  add        add a library from a git URL or folder
  install    fetch the libraries listed in oophaga.toml
  remove     remove a library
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
    /// An editor's unsaved text, used instead of what is on disk.
    buffer: Option<(PathBuf, String)>,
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

fn collect_mentions(tokens: &[lexer::Token], out: &mut Vec<(String, String)>) {
    for w in tokens.windows(3) {
        match (&w[0].tok, &w[1].tok, &w[2].tok) {
            (Tok::Ident(a), Tok::Sym("."), Tok::Ident(b)) => out.push((a.clone(), b.clone())),
            (Tok::Ident(a), Tok::Sym("."), Tok::Keyword(b)) => out.push((a.clone(), b.to_string())),
            _ => {}
        }
    }
    for t in tokens {
        if let Tok::Interp(pieces) = &t.tok {
            for p in pieces {
                if let lexer::Piece::Code(inner, _) = p {
                    collect_mentions(inner, out);
                }
            }
        }
    }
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
        self.files.push(full.clone());
        self.program.imports.push(Vec::new());
        self.program.namespaces.push(String::new());
        self.program.renames.push(Default::default());
        let src = match &self.buffer {
            Some((p, text)) if *p == full => text.clone(),
            _ => std::fs::read_to_string(path).map_err(|e| fail(Pos::default(), e.to_string()))?,
        };
        let mut own = ast::Program::default();
        let tokens = lexer::lex(&src, id).map_err(|e| (path.to_path_buf(), e))?;
        // Every `a.b` pair, so only the C names a file mentions get declared.
        let mut mentions = Vec::new();
        collect_mentions(&tokens, &mut mentions);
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
            let mut next = path.parent().unwrap_or(Path::new(".")).join(&name);
            // `import "physics"` names a library added with `oophaga add`.
            if !name.ends_with(".h") && !name.ends_with(".ooph") {
                next = package::resolve(path, &name).ok_or_else(|| {
                    fail(pos, format!("library '{name}' is not installed (try 'oophaga add' or 'oophaga install')"))
                })?;
            }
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

fn compile(path: &Path, profile: Profile, build: bool, debug: bool) -> Result<Built, String> {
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
    let program = check::check(&loader.program, names, profile != Profile::BareMetal, matches!(profile, Profile::Managed | Profile::Library))
        .map_err(|list| {
            let lines: Vec<String> = list.iter().map(|e| report(&loader.files[e.pos.file as usize], e)).collect();
            lines.join("\n")
        })?;
    let paths: Vec<String> = loader
        .files
        .iter()
        .map(|f| f.to_string_lossy().trim_start_matches(r"\\?\").to_string())
        .collect();
    let c = codegen::emit(&program, profile, debug.then_some(&paths[..]));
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
    // `-g` in `extra` asks for a debugger build: keep symbols and do not optimize.
    let debug = extra.iter().any(|a| a == "-g");
    cmd.args(base[1..].iter().filter(|a| !(debug && *a == "-s")));
    cmd.args(["-std=gnu11", if debug { "-O0" } else { "-O2" }, "-w"]).args(extra);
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

/// Where built programs are kept for `run`. `OOPHAGA_CACHE=off` turns it off.
fn cache_dir() -> Option<PathBuf> {
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = match var("OOPHAGA_CACHE") {
        Some(d) if d.as_os_str() == "off" => return None,
        Some(d) => d,
        None if cfg!(windows) => var("LOCALAPPDATA")?.join("Oophaga-cache"),
        None => var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|h| h.join(".cache")))?.join("oophaga"),
    };
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Covers everything that goes into the build: code, compiler and settings.
fn fingerprint(c: &str, flags: &[String], link: &[String]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let settings = [c_compiler(), flags.to_vec(), link.to_vec(), vec![std::env::var("OOFLAGS").unwrap_or_default()]].concat();
    for part in settings.iter().map(String::as_str).chain([c]) {
        for b in part.bytes().chain([0]) {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }
    hash
}

/// Keeps the newest few dozen programs.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<_> = entries.filter_map(|e| e.ok()).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if files.len() > 40 {
        files.sort();
        for (_, path) in &files[..files.len() - 40] {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// `fmt file...` rewrites; `--check` only reports; `-` formats standard input.
fn format_files(args: &[String]) -> Result<i32, String> {
    let check = args.iter().any(|a| a == "--check");
    let files: Vec<&String> = args.iter().filter(|a| *a != "--check").collect();
    if files.is_empty() {
        return Err("usage: oophaga fmt [--check] <file.ooph>...   or   oophaga fmt -".into());
    }
    let mut changed = 0;
    for name in files {
        if name == "-" {
            let src = std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?;
            print!("{}", fmt::format(&src)?);
            continue;
        }
        if !name.ends_with(".ooph") {
            return Err(format!("{name}: source files must end in .ooph"));
        }
        let src = std::fs::read_to_string(name).map_err(|e| format!("{name}: {e}"))?;
        let out = fmt::format(&src).map_err(|e| format!("{name}: {e}"))?;
        if out != src.replace("\r\n", "\n") {
            changed += 1;
            println!("{}{name}", if check { "needs formatting: " } else { "formatted " });
            if !check {
                std::fs::write(name, out).map_err(|e| format!("{name}: {e}"))?;
            }
        }
    }
    Ok(i32::from(check && changed > 0))
}

/// Prints `label<TAB>kind<TAB>detail` lines for the cursor position.
fn suggest(args: &[String]) -> Result<i32, String> {
    let [file, line, column] = args else { return Err("usage: oophaga complete <file.ooph> <line> <column>  (text on stdin)".into()) };
    let number = |s: &String| s.parse::<usize>().map_err(|_| "line and column are numbers".to_string());
    let (line, column) = (number(line)?, number(column)?);
    let src = std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?;
    let path = PathBuf::from(file);
    let mut loader = Loader::default();
    if let Ok(full) = path.canonicalize() {
        loader.buffer = Some((full, complete::without_line(&src, line)));
    }
    // Problems elsewhere in the project must not stop suggestions.
    if loader.load(&path).is_err() && loader.program.funcs.is_empty() && loader.program.types.is_empty() {
        // A file that was never saved, or one whose imports are broken.
        let text = complete::without_line(&src, line);
        if let Ok(tokens) = lexer::lex(&text, 0) {
            let _ = parser::Parser::new(tokens).file(&mut loader.program);
        }
    }
    let c_names = loader.c_headers.iter().map(|h| (h.alias.clone(), cimport::names(&h.include))).collect();
    let world = complete::World { program: &loader.program, c_names };
    for i in world.complete(&src, line, column) {
        println!("{}\t{}\t{}", i.label, i.kind, i.detail);
    }
    Ok(0)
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
    if ["add", "install", "remove"].contains(&first.as_str()) {
        let rest: Vec<String> = args.collect();
        package::command(&first, &rest)?;
        return Ok(0);
    }
    if first == "complete" {
        return suggest(&args.collect::<Vec<_>>());
    }
    if first == "fmt" {
        return format_files(&args.collect::<Vec<_>>());
    }
    let (mut out, mut profile, mut heap) = (None, Profile::Managed, None);
    let mut passed = Vec::new();
    let mut debug = first == "debug";
    // `oophaga file.ooph a b` runs the file and hands it `a b`.
    let (cmd, file) = if first.ends_with(".ooph") {
        passed = args.by_ref().collect();
        ("run".to_string(), PathBuf::from(first))
    } else {
        (first, PathBuf::from(args.next().ok_or(USAGE)?))
    };
    while let Some(flag) = args.next() {
        // Everything after `--` belongs to the program being run.
        if flag == "--shared" && (cmd == "build" || cmd == "emit-c") {
            profile = Profile::Library;
            continue;
        }
        if flag == "--debug" && cmd == "build" {
            debug = true;
            continue;
        }
        if flag == "--" && (cmd == "run" || cmd == "debug") {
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
    if !["build", "run", "check", "emit-c", "emit-asm", "debug"].contains(&cmd.as_str()) {
        return Err(USAGE.into());
    }
    if file.extension().map_or(true, |e| e != "ooph") {
        return Err("source files must end in .ooph".into());
    }
    if (cmd == "run" || cmd == "debug") && profile == Profile::BareMetal {
        return Err("a bare-metal program cannot be run here; use 'build' and link it for your device".into());
    }
    let Built { c, link } = compile(&file, profile, cmd == "run" || cmd == "debug" || cmd == "build" && profile != Profile::BareMetal, debug)?;

    let mut flags = Vec::new();
    if let Some(n) = heap {
        flags.push(format!("-DOO_HEAP_SIZE={n}"));
    }
    if debug {
        flags.push("-g".into());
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
        "debug" => {
            let exe = PathBuf::from(format!("{}-debug", stem.display())).with_extension(exe_ext);
            cc(&c, &exe, &flags, Some(&link))?;
            let exe = std::env::current_dir().map_err(|e| e.to_string())?.join(exe);
            for (debugger, separator) in [("gdb", "--args"), ("lldb", "--")] {
                if Command::new(debugger).arg("--version").output().is_ok() {
                    let status = Command::new(debugger).arg(separator).arg(&exe).args(&passed).status().map_err(|e| e.to_string())?;
                    return Ok(status.code().unwrap_or(1));
                }
            }
            println!("Built {} for debugging. Install gdb or lldb, or open it in your editor's debugger.", exe.display());
        }
        "build" if profile == Profile::Library => {
            let name = format!("{}{}{}", std::env::consts::DLL_PREFIX, stem.display(), std::env::consts::DLL_SUFFIX);
            let mut shared = flags.clone();
            shared.push("-shared".into());
            if !cfg!(windows) {
                shared.push("-fPIC".into());
            }
            cc(&c, &out.unwrap_or_else(|| name.into()), &shared, Some(&link))?
        }
        "build" => cc(&c, &out.unwrap_or_else(|| stem.with_extension(exe_ext)), &flags, Some(&link))?,
        _ => {
            // Own C files can include headers we cannot see, so never reuse those.
            let cache = if link.iter().any(|a| a == "none") { None } else { cache_dir() };
            let exe = match &cache {
                Some(dir) => dir.join(format!("{:016x}", fingerprint(&c, &flags, &link))),
                None => std::env::temp_dir().join(format!("oophaga-run-{}", std::process::id())),
            };
            let exe = exe.with_extension(exe_ext);
            if cache.is_none() || !exe.is_file() {
                // Build under another name so a half-written program is never run.
                let partial = exe.with_extension(format!("{}.tmp", std::process::id()));
                cc(&c, &partial, &flags, Some(&link))?;
                std::fs::rename(&partial, &exe).map_err(|e| e.to_string())?;
                if let Some(dir) = &cache {
                    prune(dir);
                }
            }
            let status = Command::new(&exe).args(&passed).status().map_err(|e| e.to_string());
            if cache.is_none() {
                let _ = std::fs::remove_file(&exe);
            }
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
