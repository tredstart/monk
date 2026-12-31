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

`make install` puts the compiler and `monk-profile` in `$(PREFIX)/bin`, and the precompiled BAMM runtimes (`bamm.o` for normal builds, `bamm-prof.o` for `--profile` builds) plus `core/` library in `$(PREFIX)/lib/monk`. Rerun it after changing the runtime. Check the active binary with:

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

# Profiling

Normal builds link `bamm.o`. Profiling code is compiled out of that object, so normal executables have no instrumentation overhead or runtime branch checks. Profile builds link `bamm-prof.o` (compiled with `-DBAMM_PROFILE`) using:

```sh
monk --profile program.mk
```

Installed distributions include both runtime objects (`bamm.o` and `bamm-prof.o`), so profiling works without rebuilding the runtime. `make install` also installs the visualizer as `monk-profile`; in a checkout, run `make build/monk-profile` and use `build/monk-profile`.

The profiled binary reports BAMM handle allocations by caller site at exit:

- With no environment variable it prints a human-readable table to stderr.
- With `BAMM_PROFILE_OUT=path` it writes tab-separated data for visual reports.

Generate visual HTML reports with `monk-profile`:

```sh
monk-profile mem -o memory.html -- ./build/program
monk-profile cpu -o cpu.html -- ./build/program
monk-profile all -o report.html -- ./build/program
```

- `mem` requires a binary built with `monk --profile`. It shows live/peak/allocated bytes, committed and reserved memory, metadata, churn, peak-live gap, unused committed pages, and a sortable per-site table with live/peak/total bytes, handles, allocation counts, and churn. An already-built normal binary cannot record allocation sites; rebuild it with `--profile`.
- `cpu` runs the command under Valgrind Callgrind (requires `valgrind`) and works on any binary, profile build or normal build. It renders a flamegraph plus self and inclusive instruction (Ir) tables; use it to locate hot call paths, not wall-clock waits.
- `all` runs once under Callgrind with memory profiling enabled and combines both views. If the binary was not built with `--profile`, it still produces the CPU report and notes that memory data was unavailable.

Profiler bookkeeping uses libc allocation, not BAMM arenas, so it does not pollute BAMM statistics. Caller symbols are resolved from the executable's ELF symbol table at shutdown; no `-rdynamic` or QBE output changes are needed.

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
