use std::env;
use std::fs;
use std::process;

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
            Ok(checked) => {
                if emit_qbe {
                    match monk::lower(&program, &checked) {
                        Ok(qbe) => print!("{qbe}"),
                        Err(error) => {
                            eprintln!("{path}: {error}");
                            process::exit(1);
                        }
                    }
                } else {
                    println!(
                        "checked {} top-level items from {path}",
                        program.items.len()
                    );
                }
            }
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
