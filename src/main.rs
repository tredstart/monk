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

fn runtime_input(root: &Path) -> Result<PathBuf, String> {
    let installed = root.join("bamm.o");
    if installed.is_file() {
        return Ok(installed);
    }

    let source = root.join("bamm.c");
    // Keep source-only MONK_HOME overrides working without writing into them.
    if root != Path::new(env!("CARGO_MANIFEST_DIR")) {
        return Ok(source);
    }

    // Development builds share the object even when compiling in different
    // working directories. Publish only complete objects to parallel callers.
    let dir = root.join("build");
    let object = dir.join("bamm.o");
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
    let tmp = dir.join(format!("bamm.{}.tmp", process::id()));
    run(Command::new("cc")
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-O2", "-fPIC", "-c"])
        .arg(&source)
        .arg("-o")
        .arg(&tmp))?;
    fs::rename(&tmp, &object).map_err(|e| format!("cannot install runtime object: {e}"))?;
    Ok(object)
}

fn build(
    path: &Path,
    qbe: &str,
    link_paths: &[String],
    link_libs: &[String],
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
    let runtime = runtime_input(&monk::runtime_root())?;
    let mut cc = Command::new("cc");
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
        _ => run_compile(argv),
    };
    process::exit(code);
}

fn run_compile(argv: Vec<String>) -> i32 {
    let mut args = argv.into_iter();
    let mut emit_qbe = false;
    let mut path = None;
    let mut link_paths = Vec::new();
    let mut link_libs = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--emit-qbe" => emit_qbe = true,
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
    match monk::check_typed(&loaded.program) {
        Ok(checked) => match monk::lower(&loaded.program, &checked) {
            Ok(qbe) if emit_qbe => {
                print!("{qbe}");
                0
            }
            Ok(qbe) => match build(Path::new(&path), &qbe, &link_paths, &link_libs) {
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
    "usage: monk [--emit-qbe] [-L dir] [-l lib] <file.mk>\n       monk check [--stdin] <file.mk>\n       monk hover [--stdin] <file.mk> <line> <col>\n       monk definition [--stdin] <file.mk> <line> <col>\n       monk symbols [--stdin] <file.mk>\n       monk complete [--stdin] <file.mk> <line> <col>"
}

fn error_path(loaded: &monk::Loaded, span: monk::Span, fallback: &str) -> String {
    loaded
        .files
        .iter()
        .find(|file| span.start >= file.start && span.start <= file.end())
        .map(|file| file.path.to_string_lossy().into_owned())
        .unwrap_or_else(|| fallback.to_string())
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
    if diagnostics.is_empty() { 0 } else { 1 }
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
