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
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut cc = Command::new("cc");
    cc.arg("-std=c11")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Werror")
        .arg(format!("-I{}", root.display()))
        .arg(root.join("bamm.c"))
        .arg(&asm_path);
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
    let mut args = env::args().skip(1);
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
                    process::exit(2);
                };
                link_libs.push(lib);
            }
            "-L" => {
                let Some(dir) = args.next() else {
                    eprintln!("monk: `-L` needs a directory");
                    process::exit(2);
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
                    eprintln!("usage: monk [--emit-qbe] [-L dir] [-l lib] <file.mk>");
                    process::exit(2);
                }
            }
        }
    }
    let Some(path) = path else {
        eprintln!("usage: monk [--emit-qbe] [-L dir] [-l lib] <file.mk>");
        process::exit(2);
    };
    let program = match monk::load_file(Path::new(&path)) {
        Ok(program) => program,
        Err(errors) => {
            for error in errors {
                eprintln!("{path}:{error}");
            }
            process::exit(1);
        }
    };
    match monk::check_typed(&program) {
        Ok(checked) => match monk::lower(&program, &checked) {
            Ok(qbe) if emit_qbe => print!("{qbe}"),
            Ok(qbe) => match build(Path::new(&path), &qbe, &link_paths, &link_libs) {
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
    }
}
