use std::env;
use std::fs;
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

fn build(path: &Path, qbe: &str) -> Result<PathBuf, String> {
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    run(Command::new("cc")
        .arg("-std=c11")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Werror")
        .arg(format!("-I{}", root.display()))
        .arg(root.join("bamm.c"))
        .arg(&asm_path)
        .arg("-o")
        .arg(&binary_path))?;
    Ok(binary_path)
}

fn main() {
    let mut args = env::args().skip(1);
    let mut emit_qbe = false;
    let mut path = None;
    for arg in args.by_ref() {
        match arg.as_str() {
            "--emit-qbe" => emit_qbe = true,
            other => {
                if path.replace(other.to_string()).is_some() {
                    eprintln!("usage: monk [--emit-qbe] <file.mk>");
                    process::exit(2);
                }
            }
        }
    }
    let Some(path) = path else {
        eprintln!("usage: monk [--emit-qbe] <file.mk>");
        process::exit(2);
    };
    let source = match fs::read_to_string(&path) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("{path}: {error}");
            process::exit(1);
        }
    };
    match monk::parse(&source) {
        Ok(program) => match monk::check_typed(&program) {
            Ok(checked) => match monk::lower(&program, &checked) {
                Ok(qbe) if emit_qbe => print!("{qbe}"),
                Ok(qbe) => match build(Path::new(&path), &qbe) {
                    Ok(output) => println!("built {}", output.display()),
                    Err(error) => {
                        eprintln!("{path}: {error}");
                        process::exit(1);
                    }
                },
                Err(error) => {
                    eprintln!("{path}: {error}");
                    process::exit(1);
                }
            },
            Err(errors) => {
                for error in errors {
                    eprintln!("{path}:{error}");
                }
                process::exit(1);
            }
        },
        Err(error) => {
            eprintln!("{path}:{error}");
            process::exit(1);
        }
    }
}
