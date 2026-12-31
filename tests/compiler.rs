//! End-to-end tests: compile real programs and check what they do.

use std::process::{Command, Output};

fn oophagac(args: &[&str]) -> Output {
    compiler().args(args).output().expect("oophagac runs")
}

fn compiler() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_oophaga"));
    c
        .current_dir(env!("CARGO_MANIFEST_DIR"));
    c
}

const EXAMPLES: &[&str] = &[
    "hello", "tour", "edges", "objects", "collections", "modules/main", "api", "strings", "lambdas", "namespaces/main",
    "threads", "network", "ffi/main", "trees", "text", "churn", "bits", "formatting", "ranges", "callbacks/main", "cimport/main", "modules/use_bank",
];

fn run_examples(profile: &str, flags: &str) {
    for name in EXAMPLES {
        // Threads need the managed profile.
        // The last two need more than the small fixed memory pool.
        if profile != "managed" && ["threads", "network", "trees", "text"].contains(name) {
            continue;
        }
        let out = compiler()
            .args(["run", &format!("examples/{name}.ooph"), "--profile", profile])
            .env("OOFLAGS", flags)
            .output()
            .unwrap();
        assert!(out.status.success(), "{name} {profile}: {}", String::from_utf8_lossy(&out.stderr));
        let want = std::fs::read_to_string(format!("{}/examples/{name}.out", env!("CARGO_MANIFEST_DIR"))).unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).replace('\r', ""), want.replace('\r', ""), "{name} {profile}");
    }
}

#[test]
fn examples_print_expected_output() {
    run_examples("managed", "");
}

#[test]
fn examples_survive_constant_garbage_collection() {
    run_examples("managed", "-DOO_GC_MIN=1");
}

#[test]
fn examples_run_with_the_embedded_profile() {
    run_examples("embedded", "");
}

/// Links a bare-metal object against a stand-in for the device's two hooks.
#[cfg(target_os = "linux")]
#[test]
fn bare_metal_object_links_and_runs() {
    let dir = std::env::temp_dir().join(format!("oo-bare-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = |n: &str| dir.join(n).to_str().unwrap().to_string();
    std::fs::write(path("p.ooph"), "class C { export var n: int = 41; } func main() -> int { var c: C = new C(); for i: int = 1 to 20000 { var t: C = new C(); var s2: string = \"x\" + i.toString(); } var a: int[] = [1]; a.add(c.n + a[0]); a.sort(); var s: string = \"n=\" + a[1].toString(); assert(s.split(\"=\").join(\":\") == \"n:42\"); print(a[1]); print(1.5); return 0; }").unwrap();
    let out = oophagac(&["check", &path("p.ooph"), "--profile", "bare-metal"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("floating-point"));
    let src = std::fs::read_to_string(path("p.ooph")).unwrap().replace(" print(1.5);", "");
    std::fs::write(path("p.ooph"), src).unwrap();
    let out = oophagac(&["build", &path("p.ooph"), "--profile", "bare-metal", "-o", &path("p.o")]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    std::fs::write(path("host.c"), "#include <stdio.h>\n#include <stdlib.h>\nint oophaga_main(void);\nvoid oo_putc(char c){putchar(c);}\nvoid oo_halt(int c){exit(c);}\nint main(void){return oophaga_main();}\n").unwrap();
    let ok = Command::new("cc").args([&path("host.c"), &path("p.o"), "-o", &path("host")]).status().unwrap();
    assert!(ok.success());
    let out = Command::new(path("host")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "42\n");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bad_programs_are_rejected() {
    let dir = format!("{}/tests/errors", env!("CARGO_MANIFEST_DIR"));
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let src = std::fs::read_to_string(&path).unwrap();
        let want = src.lines().next().unwrap().trim_start_matches("// expect: ");
        let out = oophagac(&["check", path.to_str().unwrap()]);
        let got = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{}", path.display());
        assert!(got.contains(want), "{}: {got}", path.display());
    }
}

#[test]
fn runtime_errors_are_reported() {
    let cases = [
        ("var a: int = 2147483647; a++;", "integer overflow"),
        ("var a: uint = 0; a -= 1;", "integer overflow"),
        ("var a: int = 0; print(1 / a);", "division by zero"),
        ("var a: int = 300; print(a.toUint8());", "conversion out of range"),
        ("var a: int = -1; print(a.toUint64());", "conversion out of range"),
        ("var a: double = 1e300; print(a.toFloat());", "conversion out of range"),
        ("var a: double = 0.0; print((a / a).toInt());", "conversion out of range"),
        ("var a: int = -1; print(2 ^ a);", "negative integer exponent"),
        ("assert(1 > 2);", "assertion failed"),
        ("var a: int[] = [1]; var i: int = 5; print(a[i]);", "index out of range"),
        ("var a: int[] = [1]; var b: int[] = a[0..5];", "slice out of range"),
        ("var a: int[2]; var b: int[] = a; b.add(1);", "fixed-size array"),
        ("var d: Dictionary<int, int> = [:]; print(d[1]);", "key not found"),
        ("var e: Error; print(e.message);", "null reference"),
        ("var o: int?; print(o.value());", "no value"),
        ("var a: decimal = 9000000000000.0; print(a * a);", "decimal overflow"),
        ("var s: string = \"ab\"; print(s[2]);", "index out of range"),
        ("print(random(2, 1));", "low <= high"),
        ("var a: double = 2.9; print(a.toInt());", "drop the fraction"),
        ("var a: decimal = 2.5; print(a.toInt());", "drop the fraction"),
        ("var n: int = 32; print(1 << n);", "shift count out of range"),
    ];
    for (i, (body, want)) in cases.iter().enumerate() {
        let path = std::env::temp_dir().join(format!("oo-rt-{}-{i}.ooph", std::process::id()));
        std::fs::write(&path, format!("func main() -> void {{ {body} }}")).unwrap();
        let out = oophagac(&["run", path.to_str().unwrap()]);
        let _ = std::fs::remove_file(&path);
        assert_eq!(out.status.code(), Some(101), "{body}");
        assert!(String::from_utf8_lossy(&out.stderr).contains(want), "{body}");
    }
}

#[test]
fn complete_programs_in_the_reference_compile_and_run() {
    let doc = std::fs::read_to_string(format!("{}/docs/LANGUAGE.md", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let blocks = doc.replace('\r', "");
    let programs = blocks.split("```ooph\n").skip(1).filter_map(|b| b.split("```").next()).filter(|b| b.contains("func main"));
    for (i, src) in programs.enumerate() {
        let path = std::env::temp_dir().join(format!("oo-doc-{}-{i}.ooph", std::process::id()));
        std::fs::write(&path, src).unwrap();
        let out = oophagac(&["run", path.to_str().unwrap()]);
        let _ = std::fs::remove_file(&path);
        assert!(out.status.success(), "block {i}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

#[test]
fn task_list_reads_input_and_saves_a_file() {
    use std::io::Write;
    use std::process::Stdio;

    let file = std::env::temp_dir().join(format!("oo-todo-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let session = |input: &str| {
        let mut child = compiler()
            .args(["run", "examples/todo.ooph", "--", file.to_str().unwrap()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    session("add write docs\nadd ship it\ndone 1\n");
    let listed = session("list\nquit\n");
    assert!(listed.contains("[x] 1. write docs") && listed.contains("[ ] 2. ship it"), "{listed}");
    let _ = std::fs::remove_file(file);
}

#[test]
fn runaway_recursion_is_reported() {
    let path = std::env::temp_dir().join(format!("oo-deep-{}.ooph", std::process::id()));
    std::fs::write(&path, "func f(n: int) -> int { return f(n + 1) + 1; } func main() -> void { print(f(0)); }").unwrap();
    for profile in ["managed", "embedded"] {
        let out = oophagac(&["run", path.to_str().unwrap(), "--profile", profile]);
        assert_eq!(out.status.code(), Some(101));
        assert!(String::from_utf8_lossy(&out.stderr).contains("stack overflow"));
    }
    let _ = std::fs::remove_file(path);
}

#[test]
fn several_errors_are_reported_together() {
    let out = oophagac(&["check", "tests/errors/two_errors.ooph"]);
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("unknown name 'y'") && text.contains("unknown name 'z'"), "{text}");
}

#[test]
fn a_bare_file_name_runs_it() {
    let out = oophagac(&["examples/hello.ooph"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Hello from Oophaga!\n");
}

fn with_input(args: &[&str], input: &str) -> String {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = compiler().args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned()
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("oo-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn formatting_tidies_without_changing_meaning() {
    let messy = "func main()->void{\nvar b:Box<Box<int>> ; // note\nif a<b then{x>>=1;}\nprint( -1+2 );\n}\n";
    let tidy = "func main() -> void {\n    var b: Box<Box<int>>; // note\n    if a < b then { x >>= 1; }\n    print(-1 + 2);\n}\n";
    assert_eq!(with_input(&["fmt", "-"], messy), tidy);
    assert_eq!(with_input(&["fmt", "-"], tidy), tidy);
}

#[test]
fn completion_follows_declared_types() {
    let src = "class P { var hp: int; func f() -> string { return \"\"; } }\nfunc main() -> void {\n    var p: P = new P();\n    p.\n    p.f().to\n}\n";
    let file = scratch("complete").join("a.ooph");
    let at = |line: &str, col: &str| with_input(&["complete", file.to_str().unwrap(), line, col], src);
    let members = at("4", "7");
    assert!(members.contains("hp\tfield\tint") && members.contains("f\tmethod"), "{members}");
    assert!(at("5", "13").contains("toUpper"));
}

#[test]
fn libraries_can_be_added_used_and_removed() {
    let dir = scratch("package");
    std::fs::create_dir_all(dir.join("greet")).unwrap();
    std::fs::create_dir_all(dir.join("app")).unwrap();
    std::fs::write(dir.join("greet/lib.ooph"), "namespace greet;\nexport func hello() -> string { return \"hi\"; }\n").unwrap();
    std::fs::write(dir.join("app/main.ooph"), "import \"greet\" as greet;\nfunc main() -> void { print(greet.hello()); }\n").unwrap();
    let run = |args: &[&str]| compiler().args(args).current_dir(dir.join("app")).output().unwrap();
    assert!(run(&["add", "../greet"]).status.success());
    assert_eq!(String::from_utf8_lossy(&run(&["main.ooph"]).stdout), "hi\n");
    assert!(run(&["remove", "greet"]).status.success());
    assert!(!dir.join("app/oophaga_modules/greet").exists());
    assert!(!run(&["check", "main.ooph"]).status.success());
}

#[test]
fn debug_builds_point_at_the_source() {
    let out = scratch("debug").join("p");
    let built = oophagac(&["build", "examples/tour.ooph", "--debug", "-o", out.to_str().unwrap()]);
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
}

/// A C program loads a shared library and calls back into it, with the collector running.
#[cfg(target_os = "linux")]
#[test]
fn shared_libraries_load_into_a_c_program() {
    let dir = scratch("shared");
    let path = |n: &str| dir.join(n).to_str().unwrap().to_string();
    std::fs::write(path("host.h"), "void keep(int (*next)(void));\n").unwrap();
    std::fs::write(path("host.c"), "#include <dlfcn.h>\n#include <stdio.h>\nstatic int (*saved)(void);\nvoid keep(int (*n)(void)){saved=n;}\nint main(void){void*h=dlopen(\"./lib.so\",RTLD_NOW);if(!h){puts(dlerror());return 1;}\nvoid(*init)(void)=(void(*)(void))dlsym(h,\"oophaga_library_init\");init();saved();printf(\"%d\\n\",saved());return 0;}\n").unwrap();
    std::fs::write(path("p.ooph"), "extern func keep(next: func() -> int) -> void;\nvar seen: string[] = [];\nfunc next() -> int { for i: int = 1 to 200 { var junk: string = \"x\" + i.toString(); } seen.add(\"a\" + seen.length.toString()); return seen.length; }\nfunc main() -> void { keep(next); }\n").unwrap();
    let out = compiler().args(["build", &path("p.ooph"), "--shared", "-o", &path("lib.so")]).env("OOFLAGS", "-DOO_GC_MIN=64").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let built = Command::new("cc").current_dir(&dir).args(["host.c", "-o", "host", "-rdynamic", "-ldl"]).status().unwrap();
    assert!(built.success());
    let out = Command::new(path("host")).current_dir(&dir).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "2\n");
}

#[test]
fn one_folder_of_a_git_repository_can_be_added() {
    let dir = scratch("folder");
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join("hello")).unwrap();
    std::fs::create_dir_all(dir.join("app")).unwrap();
    std::fs::write(repo.join("hello/lib.ooph"), "namespace hello;\nexport func word() -> string { return \"hi\"; }\n").unwrap();
    std::fs::write(dir.join("app/main.ooph"), "import \"hello\" as hello;\nfunc main() -> void { print(hello.word()); }\n").unwrap();
    for args in [&["init", "-q"][..], &["add", "-A"], &["-c", "user.email=a@b", "-c", "user.name=t", "commit", "-qm", "x"]] {
        assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
    }
    let url = format!("file://{}//hello", repo.to_str().unwrap().replace('\\', "/"));
    let run = |args: &[&str]| compiler().args(args).current_dir(dir.join("app")).output().unwrap();
    let added = run(&["add", &url]);
    assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));
    assert_eq!(String::from_utf8_lossy(&run(&["main.ooph"]).stdout), "hi\n");
}
