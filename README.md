# monk

Compiler front end and runtime for Monk. The runtime implements the Bolt
Action Memory Model (BAMM) and exposes a C ABI for QBE generated code. See
`/home/salty/projects/monk-tour/bamm.md` for the language specification.

## Compiler front end

The Rust crate in `src/` lexes and parses Monk. `monk <file.mk>` parses one
source file and reports the top-level item count or the first syntax error.
The parser keeps spans on every item, statement, expression, type, and pattern.

Identifiers are symbols: uppercase letters and punctuation are allowed.
Keywords are lowercase and are recognized by the parser in context.

## Scope

Current runtime supports:

- root `main` arena, named arena scopes, retractable subarena checkpoints, and
  `using` owner storage
- owning headers with separate tied storage arenas
- bounds-checked handles and non-owning slices
- movement forms `copy`, `clone`, `transmute`, `transmute/deep`, and `escape`
- `invalidate` with deep invalidation of tied storage (no drop/free)
- built-in `string`
- runtime accounting and leak verification

Not yet implemented:

- dynamic arrays such as `(buffer t)` (future library owning type)
- FFI pinning and pinned arena APIs
- arena compaction (invalidated slots stay holes until arena close)

## QBE-facing ABI

Every exported function takes and returns scalars or pointers. Structs
(`bamm_slice`, `bamm_stats`) cross the ABI only by pointer. No `bool` values
cross the ABI; predicate results are `int` (`0` or `1`).

Handles and arena ids are opaque 64-bit integers; zero is never valid.
Allocation targets are selected through open arena/subarena/`using` contexts or
passed explicitly as destination arena ids to the movement forms. Raw pointers
returned by `bamm_handle_at`/`bamm_slice_at` are transient ABI values for the
immediate access; generated code must not keep them live across calls that may
grow or compact an arena.

Movement paths copy bytes to their fresh destination with `memmove` and
invalidate the source handle. `copy` and `clone` remain byte copies by
definition; `copy` rejects owning values and directs callers to `clone`.
User-defined owning types are lowered by the compiler using owner/storage
primitives; `bamm_clone` and `bamm_transmute_deep` directly support plain
values and `string`.

## Arena backing

Each arena owns one virtual reservation made with `mmap(PROT_NONE)`: 16 MiB
for `main` and named arenas, one page for an owning value's storage arena.
Pages are committed on demand in 64 KiB batches with `mprotect`, and the whole
reservation is released with one `munmap` when the arena closes. If an arena
outgrows its reservation, a larger reservation is mapped, live handle base
pointers are rebased, used bytes are copied, and the old mapping is unmapped.
Subarena open/close/escape only move the bump offset inside the parent arena;
no mapping syscalls happen there.

## Leak verification

All runtime memory, both arena reservations and bookkeeping tables, is mapped
through `mmap` and tracked internally. No external leak checker is required.

- `bamm_stats_get` reports live arenas, handles, bytes, reserved and committed
  arena bytes, open contexts, tied storage arenas, and orphaned storage arenas.
- `bamm_leak_check` returns `1` when no open arena/subarena/`using` context,
  named/subarena leak, or orphaned storage arena remains; live handles in
  `main` are not leaks because `main` releases them at shutdown.
- `bamm_shutdown` returns the clean flag from `bamm_leak_check`, releases all
  runtime mappings, and asserts that live handles, arenas, reservations,
  committed pages, and bookkeeping return to zero.

## Build and test

```sh
cargo test
cargo run -- tests/fixtures/tour.mk

make test
make test-sanitize
make test-compiler
```
