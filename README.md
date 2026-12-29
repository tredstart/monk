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

# Memory and allocation

`new` is the only ordinary way to allocate in a region. It works for scalars as
well as aggregates, slices, and growable slices:

```monk
(new i32 7)
(new student (.name "Salty" .age 25))
(new []u8 32)
(new [..]i32 0)
```

Every value created without `new` is stack-backed, and top-level values are
static. That includes string-literal data, list literals, fixed arrays,
products, unions, options, and results. Top-level values cannot use `new`; a
top-level allocation is a compile-time error.

Fixed arrays (`[N]T`) are always stack or static values. They can be created
blank, from a value list, or inferred from a list:

```monk
a := ([2]i32)             // zero-filled [2]i32 on the stack
b := ([2]i32 [2 7])       // explicit constructor
c := ([]i32 [2 7])        // infers [2]i32
d := [2 7]                // infers [2]i32
```

`new [N]T` is a compile error. Growable slices (`[..]T`) can only be created
with `new`; bare list literals expected to be `[..]T` are rejected. A `[]T`
parameter accepts `[]T`, `[..]T`, and `[N]T` arguments without copying their
elements, so mutations through the parameter update the original storage.

The checker rejects references to stack storage that could outlive its scope.
Values that do not escape stay valid for their enclosing scope, and safe
returns or assignments are placed directly into the destination storage
(copying or inlining when needed). Storing literal bytes into region-owned
storage may allocate hidden backing in that destination region.

`format`, `map`, `table-entries`, and `ffi-copy` may allocate internally;
`copy` and `clone` keep their existing semantics and return new handles in the
named region; `append` grows a `[..]T` region.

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

`make install` installs the `monk` compiler, the BAMM runtime, and the `core/` library under `$(PREFIX)/lib/monk`. Check the active binary with:

```sh
command -v monk
```

Programs can then be compiled from any directory:

```sh
monk path/to/program.mk
```

Set `MONK_HOME` to override the runtime and `core/` library location.

# Development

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
