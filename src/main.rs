use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

fn run(command: &mut Command) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|error| format!("failed to run {:?}: {error}", command.get_program()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{:?} exited with {status}", command.get_program()))
    }
}

fn runtime_input(root: &Path, profile: bool) -> Result<PathBuf, String> {
    let name = if profile { "bamm-prof.o" } else { "bamm.o" };
    let installed = root.join(name);
    if installed.is_file() {
        return Ok(installed);
    }

    let source = root.join("bamm.c");
    // Keep source-only MONK_HOME overrides working without writing into them.
    if root != Path::new(env!("CARGO_MANIFEST_DIR")) {
        if !source.is_file() {
            return Err(format!("runtime source missing: {}", source.display()));
        }
        return Ok(source);
    }

    // Development builds share the object even when compiling in different
    // working directories. Publish only complete objects to parallel callers.
    let dir = root.join("build");
    let object = dir.join(name);
    let modified = |p: &Path| fs::metadata(p).and_then(|m| m.modified());
    if let Ok(built) = modified(&object) {
        if [&source, &root.join("bamm.h")]
            .iter()
            .all(|p| modified(p).is_ok_and(|t| t <= built))
        {
            return Ok(object);
        }
    }
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create runtime directory: {e}"))?;
    let tmp = dir.join(format!("{name}.{}.tmp", process::id()));
    let mut cc = Command::new("cc");
    cc.args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-O2", "-fPIC", "-c"]);
    if profile {
        cc.args(["-DBAMM_PROFILE", "-g"]);
    }
    run(cc.arg(&source).arg("-o").arg(&tmp))?;
    fs::rename(&tmp, &object).map_err(|e| format!("cannot install runtime object: {e}"))?;
    Ok(object)
}

fn build(
    path: &Path,
    qbe: &str,
    link_paths: &[String],
    link_libs: &[String],
    profile: bool,
) -> Result<PathBuf, String> {
    // Temporary: write the QBE file to disk first so I can review the
    // generated output and verify we're producing correct code.
    let out_dir = Path::new("build");
    fs::create_dir_all(out_dir)
        .map_err(|error| format!("failed to create build directory: {error}"))?;
    let name = path
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("cannot derive output name from {}", path.display()))?;
    let qbe_path = out_dir.join(format!("{name}.qbe"));
    let asm_path = out_dir.join(format!("{name}.s"));
    let binary_path = out_dir.join(name);
    fs::write(&qbe_path, qbe)
        .map_err(|error| format!("failed to write {}: {error}", qbe_path.display()))?;
    run(Command::new("qbe").arg("-o").arg(&asm_path).arg(&qbe_path))?;
    let runtime = runtime_input(&monk::runtime_root(), profile)?;
    let mut cc = Command::new("cc");
    if profile {
        cc.args(["-DBAMM_PROFILE", "-g"]);
    }
    cc.arg(runtime).arg(&asm_path);
    for dir in link_paths {
        cc.arg(format!("-L{dir}"));
    }
    for lib in link_libs {
        cc.arg(format!("-l{lib}"));
    }
    cc.arg("-o").arg(&binary_path);
    run(&mut cc)?;
    Ok(binary_path)
}

fn main() {
    let argv: Vec<String> = env::args().skip(1).collect();
    let code = match argv.first().map(String::as_str) {
        Some("check") => run_check(&argv[1..]),
        Some("hover") => run_hover(&argv[1..]),
        Some("definition") => run_definition(&argv[1..]),
        Some("symbols") => run_symbols(&argv[1..]),
        Some("complete") => run_complete(&argv[1..]),
        Some("test") => run_test(&argv[1..]),
        _ => run_compile(argv),
    };
    process::exit(code);
}

fn run_compile(argv: Vec<String>) -> i32 {
    let mut args = argv.into_iter();
    let mut emit_qbe = false;
    let mut profile = false;
    let mut path = None;
    let mut link_paths = Vec::new();
    let mut link_libs = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--emit-qbe" => emit_qbe = true,
            "--profile" => profile = true,
            "-l" => {
                let Some(lib) = args.next() else {
                    eprintln!("monk: `-l` needs a library name");
                    return 2;
                };
                link_libs.push(lib);
            }
            "-L" => {
                let Some(dir) = args.next() else {
                    eprintln!("monk: `-L` needs a directory");
                    return 2;
                };
                link_paths.push(dir);
            }
            other if other.starts_with("-l") && other.len() > 2 => {
                link_libs.push(other[2..].to_string());
            }
            other if other.starts_with("-L") && other.len() > 2 => {
                link_paths.push(other[2..].to_string());
            }
            other => {
                if path.replace(other.to_string()).is_some() {
                    eprintln!("{}", usage());
                    return 2;
                }
            }
        }
    }
    let Some(path) = path else {
        eprintln!("{}", usage());
        return 2;
    };
    let loaded = monk::load_file_with_sources(Path::new(&path), None, &HashMap::new());
    if !loaded.errors.is_empty() {
        print_errors(&loaded, &loaded.errors, &path);
        return 1;
    }
    let checked = monk::check_typed(&loaded.program);
    if let Ok(checked) = &checked {
        print_warnings(&loaded, &checked.warnings, &path);
    }
    match checked {
        Ok(checked) => match monk::lower(&loaded.program, &checked) {
            Ok(qbe) if emit_qbe => {
                print!("{qbe}");
                0
            }
            Ok(qbe) => match build(Path::new(&path), &qbe, &link_paths, &link_libs, profile) {
                Ok(output) => {
                    println!("built {}", output.display());
                    0
                }
                Err(error) => {
                    eprintln!("{path}: {error}");
                    1
                }
            },
            Err(error) => {
                eprintln!("{path}: {error}");
                1
            }
        },
        Err(errors) => {
            print_errors(&loaded, &errors, &path);
            1
        }
    }
}

fn usage() -> &'static str {
    "usage: monk [--emit-qbe] [--profile] [-L dir] [-l lib] <file.mk>\n       monk check [--stdin] <file.mk>\n       monk hover [--stdin] <file.mk> <line> <col>\n       monk definition [--stdin] <file.mk> <line> <col>\n       monk symbols [--stdin] <file.mk>\n       monk complete [--stdin] <file.mk> <line> <col>\n       monk test [file.mk]"
}

fn run_test(args: &[String]) -> i32 {
    match args {
        [] => run_all_tests(),
        [path] if !path.starts_with('-') => run_test_path(Path::new(path)),
        _ => {
            eprintln!("monk test: expected at most one file\n{}", usage());
            2
        }
    }
}

fn run_test_path(path: &Path) -> i32 {
    let fallback = path.to_string_lossy().into_owned();
    let loaded = monk::load_file_with_sources(path, None, &HashMap::new());
    if !loaded.errors.is_empty() {
        print_errors(&loaded, &loaded.errors, &fallback);
        return 1;
    }
    let Some(entry) = loaded.files.iter().find(|file| file.entry) else {
        eprintln!("{fallback}: no entry file loaded");
        return 1;
    };
    let Some(prepared) = monk::test_runner::prepare_tests(&loaded.program, entry.start, entry.end())
    else {
        println!("no tests found in {}", path.display());
        return 0;
    };
    let checked = match monk::check_typed(&prepared.program) {
        Ok(checked) => checked,
        Err(errors) => {
            print_errors(&loaded, &errors, &fallback);
            return 1;
        }
    };
    print_warnings(&loaded, &checked.warnings, &fallback);
    let qbe = match monk::lower_entry(&prepared.program, &checked, &prepared.entry) {
        Ok(qbe) => qbe,
        Err(error) => {
            eprintln!("{fallback}: {error}");
            return 1;
        }
    };
    let binary = match build(path, &qbe, &[], &[], false) {
        Ok(binary) => binary,
        Err(error) => {
            eprintln!("{fallback}: {error}");
            return 1;
        }
    };
    run_test_binary(&binary, &fallback)
}

fn run_test_binary(binary: &Path, fallback: &str) -> i32 {
    match Command::new(binary).status() {
        Ok(status) => {
            if status.success() {
                0
            } else {
                status.code().unwrap_or(1).max(1)
            }
        }
        Err(error) => {
            eprintln!("{fallback}: failed to run tests: {error}");
            1
        }
    }
}

fn collect_test_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if name.starts_with('.') || matches!(name.as_ref(), "build" | "target") {
                continue;
            }
            collect_test_files(&path, out);
        } else if file_type.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("mk") {
            out.push(path);
        }
    }
}

fn run_all_tests() -> i32 {
    let mut files = Vec::new();
    collect_test_files(Path::new("."), &mut files);
    let mut found = false;
    let mut failed = false;
    for path in files {
        let Ok(source) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(program) = monk::parse(&source) else {
            continue;
        };
        if !program
            .items
            .iter()
            .any(|item| matches!(item.kind, monk::ItemKind::Test { .. }))
        {
            continue;
        }
        found = true;
        if run_test_path(&path) != 0 {
            failed = true;
        }
    }
    if !found {
        println!("no tests found");
        0
    } else if failed {
        1
    } else {
        0
    }
}

fn error_path(loaded: &monk::Loaded, span: monk::Span, fallback: &str) -> String {
    loaded
        .files
        .iter()
        .find(|file| span.start >= file.start && span.start <= file.end())
        .map(|file| file.path.to_string_lossy().into_owned())
        .unwrap_or_else(|| fallback.to_string())
}

fn print_warnings(loaded: &monk::Loaded, warnings: &[monk::Error], fallback: &str) {
    for warning in warnings {
        let path = error_path(loaded, warning.span, fallback);
        eprintln!("{path}: warning: {warning}");
    }
}

fn print_errors(loaded: &monk::Loaded, errors: &[monk::Error], fallback: &str) {
    for error in errors {
        let path = error_path(loaded, error.span, fallback);
        eprintln!("{path}:{error}");
    }
}

struct QueryArgs {
    stdin: bool,
    path: String,
    nums: Vec<usize>,
}

fn parse_query_args(args: &[String], num_count: usize) -> Result<QueryArgs, String> {
    let mut stdin = false;
    let mut rest = Vec::new();
    for arg in args {
        if arg == "--stdin" {
            stdin = true;
        } else {
            rest.push(arg.clone());
        }
    }
    if rest.len() != 1 + num_count {
        return Err(format!("expected a file and {num_count} number(s)"));
    }
    let mut nums = Vec::new();
    for text in &rest[1..] {
        let value: usize = text
            .parse()
            .map_err(|_| format!("expected a number, got `{text}`"))?;
        if value == 0 {
            return Err("line and column are 1-based".to_string());
        }
        nums.push(value);
    }
    Ok(QueryArgs {
        stdin,
        path: rest[0].clone(),
        nums,
    })
}

fn read_stdin() -> Result<String, String> {
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|error| format!("failed to read stdin: {error}"))?;
    Ok(text)
}

fn source_for(parsed: &QueryArgs) -> Result<Option<String>, String> {
    if parsed.stdin {
        read_stdin().map(Some)
    } else {
        Ok(None)
    }
}

fn run_check(args: &[String]) -> i32 {
    let parsed = match parse_query_args(args, 0) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("monk check: {error}\n{}", usage());
            return 2;
        }
    };
    let source = match source_for(&parsed) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("monk check: {error}");
            return 2;
        }
    };
    let diagnostics = monk::analysis::check(Path::new(&parsed.path), source);
    for diagnostic in &diagnostics {
        if diagnostic.warning {
            eprintln!("{}:{}:{}: warning: {}", diagnostic.path, diagnostic.line,
                      diagnostic.col, diagnostic.message);
            continue;
        }
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            diagnostic.path,
            diagnostic.line,
            diagnostic.col,
            diagnostic.end_line,
            diagnostic.end_col,
            diagnostic.message
        );
    }
    if diagnostics.iter().any(|d| !d.warning) { 1 } else { 0 }
}

fn run_hover(args: &[String]) -> i32 {
    let parsed = match parse_query_args(args, 2) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("monk hover: {error}\n{}", usage());
            return 2;
        }
    };
    let source = match source_for(&parsed) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("monk hover: {error}");
            return 2;
        }
    };
    if let Some(text) = monk::analysis::hover(
        Path::new(&parsed.path),
        source,
        parsed.nums[0],
        parsed.nums[1],
    ) {
        println!("{text}");
    }
    0
}

fn run_definition(args: &[String]) -> i32 {
    let parsed = match parse_query_args(args, 2) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("monk definition: {error}\n{}", usage());
            return 2;
        }
    };
    let source = match source_for(&parsed) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("monk definition: {error}");
            return 2;
        }
    };
    if let Some(location) = monk::analysis::definition(
        Path::new(&parsed.path),
        source,
        parsed.nums[0],
        parsed.nums[1],
    ) {
        println!(
            "{}\t{}\t{}\t{}\t{}",
            location.path, location.line, location.col, location.end_line, location.end_col
        );
    }
    0
}

fn run_symbols(args: &[String]) -> i32 {
    let parsed = match parse_query_args(args, 0) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("monk symbols: {error}\n{}", usage());
            return 2;
        }
    };
    let source = match source_for(&parsed) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("monk symbols: {error}");
            return 2;
        }
    };
    for symbol in monk::analysis::symbols(Path::new(&parsed.path), source) {
        println!("{}\t{}\t{}\t{}", symbol.line, symbol.col, symbol.kind, symbol.name);
    }
    0
}

fn run_complete(args: &[String]) -> i32 {
    let parsed = match parse_query_args(args, 2) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("monk complete: {error}\n{}", usage());
            return 2;
        }
    };
    let source = match source_for(&parsed) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("monk complete: {error}");
            return 2;
        }
    };
    let items = monk::analysis::complete(
        Path::new(&parsed.path),
        source,
        parsed.nums[0],
        parsed.nums[1],
    );
    for item in items {
        println!("{}\t{}\t{}", item.kind, item.name, item.detail);
    }
    0
}
