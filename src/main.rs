use std::env;
use std::fs;
use std::process;

fn main() {
    let mut args = env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: monk <file.mk>");
        process::exit(2);
    };
    if args.next().is_some() {
        eprintln!("usage: monk <file.mk>");
        process::exit(2);
    }
    let source = match fs::read_to_string(&path) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("{path}: {error}");
            process::exit(1);
        }
    };
    match monk::parse(&source) {
        Ok(program) => println!("parsed {} top-level items from {path}", program.items.len()),
        Err(error) => {
            eprintln!("{path}:{error}");
            process::exit(1);
        }
    }
}
