//! Libraries: `oophaga.toml` lists them, and they are fetched into `oophaga_modules/`.
//!
//! ```toml
//! [dependencies]
//! physics = "https://github.com/someone/physics#3f2a9c1"
//! tools = "path:../tools"
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const MANIFEST: &str = "oophaga.toml";
pub const FOLDER: &str = "oophaga_modules";

type Deps = BTreeMap<String, String>;

fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn read(dir: &Path) -> Result<Deps, String> {
    let path = dir.join(MANIFEST);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Deps::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut deps = Deps::new();
    let mut inside = false;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == "[dependencies]";
        } else if inside && !line.is_empty() && !line.starts_with('#') {
            let entry = line.split_once('=').and_then(|(k, v)| {
                Some((k.trim(), v.trim().strip_prefix('"')?.strip_suffix('"')?))
            });
            match entry {
                Some((k, v)) if valid_name(k) => deps.insert(k.to_string(), v.to_string()),
                _ => return Err(format!("{}:{}: expected  name = \"source\"", path.display(), n + 1)),
            };
        }
    }
    Ok(deps)
}

/// Rewrites the dependency list and leaves any other sections as they were.
fn write(dir: &Path, deps: &Deps) -> Result<(), String> {
    let path = dir.join(MANIFEST);
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let mut out = String::new();
    let mut skipping = false;
    for line in old.lines() {
        if line.trim().starts_with('[') {
            skipping = line.trim() == "[dependencies]";
        }
        if !skipping {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str("[dependencies]\n");
    for (name, source) in deps {
        out.push_str(&format!("{name} = \"{source}\"\n"));
    }
    std::fs::write(&path, out).map_err(|e| format!("{}: {e}", path.display()))
}

fn git(args: &[&str], dir: Option<&Path>) -> Result<String, String> {
    let mut cmd = Command::new("git");
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let out = cmd.args(args).output().map_err(|e| format!("could not run git (is it installed?): {e}"))?;
    if !out.status.success() {
        return Err(format!("git {} failed: {}", args[0], String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn copy_tree(from: &Path, to: &Path, depth: u32) -> Result<(), String> {
    if depth > 16 {
        return Err("library folders are nested too deeply".into());
    }
    let fail = |e: std::io::Error| format!("{}: {e}", from.display());
    std::fs::create_dir_all(to).map_err(fail)?;
    for entry in std::fs::read_dir(from).map_err(fail)? {
        let entry = entry.map_err(fail)?;
        let name = entry.file_name();
        if name == ".git" || name == FOLDER || name == "target" {
            continue;
        }
        let kind = entry.file_type().map_err(fail)?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &to.join(&name), depth + 1)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), to.join(&name)).map_err(fail)?;
        }
    }
    Ok(())
}

/// Splits `https://host/owner/repo//folder` into the repository and the folder.
fn split_folder(url: &str) -> (&str, Option<&str>) {
    let start = url.find("://").map_or(0, |i| i + 3);
    match url[start..].find("//") {
        Some(at) => (&url[..start + at], Some(url[start + at + 2..].trim_end_matches('/'))),
        None => (url, None),
    }
}

/// Puts one library in place and returns its source with the exact version.
fn fetch(root: &Path, name: &str, source: &str) -> Result<String, String> {
    let modules = root.join(FOLDER);
    let target = modules.join(name);
    let staging = modules.join(format!(".fetch-{name}"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&modules).map_err(|e| e.to_string())?;
    let pinned = if let Some(path) = source.strip_prefix("path:") {
        let from = root.join(path);
        if !from.is_dir() {
            return Err(format!("{name}: '{path}' is not a folder"));
        }
        copy_tree(&from, &staging, 0)?;
        source.to_string()
    } else {
        let (url, version) = source.split_once('#').unwrap_or((source, ""));
        if url.starts_with('-') || version.starts_with('-') {
            return Err(format!("{name}: '{source}' is not a valid source"));
        }
        // `repo//folder` takes one library out of a repository that holds several.
        let (repo, inside) = split_folder(url);
        if inside.map_or(false, |f| !Path::new(f).components().all(|c| matches!(c, std::path::Component::Normal(_)))) {
            return Err(format!("{name}: '{source}' has a folder that leaves the repository"));
        }
        let clone = if inside.is_some() { modules.join(format!(".clone-{name}")) } else { staging.clone() };
        let _ = std::fs::remove_dir_all(&clone);
        let folder = clone.to_string_lossy().into_owned();
        git(&["clone", "--quiet", "--", repo, &folder], None)?;
        if !version.is_empty() {
            git(&["checkout", "--quiet", version, "--"], Some(&clone))?;
        }
        let commit = git(&["rev-parse", "HEAD"], Some(&clone))?;
        if let Some(inside) = inside {
            let from = clone.join(inside);
            // A link could point anywhere on this computer.
            let real = from.canonicalize().ok().zip(clone.canonicalize().ok()).map_or(false, |(f, c)| f.starts_with(c) && f.is_dir());
            let copied = if real { copy_tree(&from, &staging, 0) } else { Err(format!("{name}: the repository has no folder '{inside}'")) };
            let _ = std::fs::remove_dir_all(&clone);
            copied?;
        }
        format!("{url}#{commit}")
    };
    if !["lib.ooph".to_string(), format!("{name}.ooph")].iter().any(|f| staging.join(f).is_file()) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("{name}: a library needs 'lib.ooph' or '{name}.ooph' at its top level"));
    }
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(&staging, &target).map_err(|e| e.to_string())?;
    Ok(pinned)
}

/// Fetches everything listed, including what the libraries themselves need.
fn install(root: &Path) -> Result<Deps, String> {
    let mut deps = read(root)?;
    let mut done: Deps = Deps::new();
    let mut waiting: Vec<(String, String)> = deps.clone().into_iter().collect();
    while let Some((name, source)) = waiting.pop() {
        if let Some(had) = done.get(&name) {
            // The project's own choice wins; libraries must otherwise agree.
            if *had != source && !deps.contains_key(&name) {
                return Err(format!("two libraries want different versions of '{name}': add the one you want to {MANIFEST}"));
            }
            continue;
        }
        println!("fetching {name}");
        let pinned = fetch(root, &name, &source)?;
        if deps.contains_key(&name) {
            deps.insert(name.clone(), pinned.clone());
        }
        done.insert(name.clone(), source);
        for (n, s) in read(&root.join(FOLDER).join(&name))? {
            if s.starts_with("path:") {
                return Err(format!("{name}: a library cannot depend on a folder path ('{n}')"));
            }
            if !deps.contains_key(&n) {
                waiting.push((n, s));
            }
        }
    }
    Ok(deps)
}

/// The project folder: the nearest one above that has a manifest, or this one.
fn project() -> Result<PathBuf, String> {
    let here = std::env::current_dir().map_err(|e| e.to_string())?;
    Ok(here.ancestors().find(|d| d.join(MANIFEST).is_file()).unwrap_or(&here).to_path_buf())
}

/// Deletes fetched libraries that nothing listed needs any more.
fn tidy(root: &Path, deps: &Deps) -> Result<(), String> {
    let mut needed: Vec<String> = deps.keys().cloned().collect();
    let mut i = 0;
    while i < needed.len() {
        for name in read(&root.join(FOLDER).join(&needed[i]))?.into_keys() {
            if !needed.contains(&name) {
                needed.push(name);
            }
        }
        i += 1;
    }
    let Ok(entries) = std::fs::read_dir(root.join(FOLDER)) else { return Ok(()) };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        // `file_type` does not follow links, so nothing outside is ever removed.
        if !needed.contains(&name) && entry.file_type().map_or(false, |t| t.is_dir()) {
            std::fs::remove_dir_all(entry.path()).map_err(|e| format!("{name}: {e}"))?;
        }
    }
    Ok(())
}

pub fn command(cmd: &str, args: &[String]) -> Result<(), String> {
    let root = project()?;
    match (cmd, args) {
        ("install", []) => {
            let deps = install(&root)?;
            write(&root, &deps)
        }
        ("add", [source]) | ("add", [source, ..]) => {
            let given = args.get(2).filter(|_| args.get(1).map(String::as_str) == Some("--name"));
            if args.len() != 1 && given.is_none() {
                return Err("usage: oophaga add <git url or folder> [--name name]".into());
            }
            let plain = source.split('#').next().unwrap_or(source).trim_end_matches(['/', '\\']);
            let last = plain.rsplit(['/', '\\', ':']).next().unwrap_or("").trim_end_matches(".git");
            let name = given.map_or_else(|| last.to_string(), String::clone);
            if !valid_name(&name) {
                return Err(format!("'{name}' is not a usable library name; pick one with --name"));
            }
            let is_git = source.contains("://") || source.starts_with("git@") || plain.ends_with(".git");
            let source = if is_git || source.starts_with("path:") { source.clone() } else { format!("path:{source}") };
            let before = read(&root)?;
            let mut deps = before.clone();
            deps.insert(name.clone(), source);
            write(&root, &deps)?;
            match install(&root) {
                Ok(pinned) => {
                    write(&root, &pinned)?;
                    println!("added {name}; use it with  import \"{name}\" as {};", name.replace('-', "_"));
                    Ok(())
                }
                Err(e) => {
                    write(&root, &before)?;
                    Err(e)
                }
            }
        }
        ("remove", [name]) => {
            let mut deps = read(&root)?;
            if !valid_name(name) || deps.remove(name).is_none() {
                return Err(format!("'{name}' is not in {MANIFEST}"));
            }
            write(&root, &deps)?;
            tidy(&root, &deps)
        }
        _ => Err("usage: oophaga add <source> | install | remove <name>".into()),
    }
}

/// The file behind `import "name"`, looking upward from the importing file.
pub fn resolve(from: &Path, name: &str) -> Option<PathBuf> {
    if !valid_name(name) {
        return None;
    }
    let start = from.canonicalize().ok()?;
    start.ancestors().skip(1).find_map(|dir| {
        let library = dir.join(FOLDER).join(name);
        [library.join("lib.ooph"), library.join(format!("{name}.ooph"))].into_iter().find(|p| p.is_file())
    })
}
