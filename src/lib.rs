pub mod analysis;
pub mod ast;
pub mod check;
pub mod lexer;
pub mod loader;
pub mod parser;
pub mod qbe;
pub mod span;
pub mod summary;
pub mod template;
pub mod test_runner;

pub use ast::*;
pub use check::{check, check_all, check_typed};
pub use lexer::{Token, TokenKind, lex};
pub use loader::{Loaded, LoadedFile, load_file, load_file_with_sources};
pub use parser::parse;
pub use qbe::{lower, lower_entry};
pub use span::{Error, Span};

/// Directory containing the BAMM runtime and `core/` library.
///
/// `MONK_HOME` overrides everything. Otherwise an installed executable finds
/// `<prefix>/lib/monk`, and development builds fall back to the source tree.
pub fn runtime_root() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("MONK_HOME") {
        if !home.is_empty() {
            return std::path::PathBuf::from(home);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
        if let Some(prefix) = exe.parent().and_then(std::path::Path::parent) {
            let candidate = prefix.join("lib").join("monk");
            if candidate.join("bamm.o").is_file()
                || candidate.join("bamm.c").is_file()
                || candidate.join("core").is_dir()
            {
                return candidate;
            }
        }
    }
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}
