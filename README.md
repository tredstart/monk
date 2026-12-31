# Monk

A simple language with semi-automatic memory management model.
> **Disclaimer**: this is an experiment for the deeper work I've been 
doing for memory management. The compiler code is llm generated but I made 
sure it follows (at least most) of the ideas I have been working on. This is 
not a finished product.

If you would like to learn more why I am doing this, please, read [this](reasoning.md).

The goal of this particular excercise was to make a langauge that as easy to write as
Lua sprinkled with occasional type and memory safety.

# Hello there

```monk
general-kenobi = true

main =
  if general-kenobi
    (println "Hello there!")
  else
    (println "General Kenobi!")
  end
end
```

All of the (available) language features are located in the [tour](/examples/tour.mk).

# Installation

Requirements: Rust/Cargo, [QBE](https://c9x.me/compile/) (`qbe` on `PATH`), and a C compiler (`cc`).

Build and run from the checkout:

```sh
cargo run -- examples/extern.mk
./build/extern
```

Install system-wide:

```sh
make install
```

Or install for your user without `sudo`:

```sh
make install PREFIX=$HOME/.local
export PATH="$HOME/.local/bin:$PATH"
hash -r
```

If you add that `export` to your shell config, new terminals will find the user-local `monk` first. Use `make install` rather than `cargo install --path .`: `cargo install` only installs the executable, not the BAMM runtime or `core/` library. If an older `monk` exists in `~/.cargo/bin`, remove it or make sure `~/.local/bin` comes first in `PATH`.

`make install` puts the compiler in `$(PREFIX)/bin` and the precompiled BAMM runtime (`bamm.o`) and `core/` library in `$(PREFIX)/lib/monk`. Rerun it after changing the runtime. Check the active binary with:

```sh
command -v monk
```

Programs can then be compiled from any directory:

```sh
monk path/to/program.mk
```

Set `MONK_HOME` to override the runtime and `core/` library location.

# Tests

Tests can live in any `.mk` file as top-level `test` blocks:

```monk
test "addition" =
  (assert (= (+ 1 2) 3) "1 + 2 should be 3")
end
```

Run the tests in one file:

```sh
monk test path/to/file.mk
```

Run every `.mk` file with tests under the current directory (skipping hidden directories, `build/`, and `target/`):

```sh
monk test
```

Each passing test prints `test "<name>" ... ok`. `(assert condition "message")` exits with status 1 and prints `assertion failed: <message>` to stderr when the condition is `false`. Test blocks are ignored during normal compilation and are not included in the resulting binary.

# Development

Checkout builds reuse `build/bamm.o` and rebuild it when `bamm.c` or `bamm.h` changes.

Useful `make` targets:
- `make test` — run the BAMM runtime tests.
- `make test-sanitize` — run BAMM tests under ASan/UBSan.
- `make test-compiler` — run the Rust compiler tests.
- `make test-all` — run all of the above.
- `make clean` — remove `build/` and `target/`.

`scripts/mmap-leaks.sh <executable>` is helpful when checking BAMM mappings for leaks: it reports `mmap`s that are never `munmap`ped (requires `strace`). Use `--all` to include loader/libc mappings, or `--keep-trace PATH` to keep the raw `strace` output.

# Future works
- [ ] Compaction mechanism and compiler setting
- [ ] FFI and arena pinning
- [ ] Concurrency
- [ ] More types
- [ ] Core lib
- [ ] Macros

* Only first two should come in this particular order since they're related
