# monk

Compiler front end and runtime for Monk. The runtime implements the Bolt
Action Memory Model (BAMM) and exposes a C ABI for QBE generated code. See
`/home/salty/projects/monk-tour/bamm.md` for the language specification.

## Compiler front end

The Rust crate in `src/` lexes, parses, checks, and lowers Monk to QBE.
`monk <file.mk>` parses and checks one source file, writes the generated QBE
to `build/<name>.qbe` for review, runs `qbe` to produce `build/<name>.s`, and
links with the runtime to produce `build/<name>`. `monk --emit-qbe <file.mk>`
prints the QBE to stdout instead. The parser keeps spans on every item,
statement, expression, type, and pattern.

The checker uses HM-style inference with a signature-first two-pass
region/ownership analysis. Annotations are optional escape hatches for cases
inference cannot resolve, such as ambiguous fields or variant owners; partial
parameter annotations and per-binding `--@ type` annotations pin the needed
type without requiring full signatures. Any type still unknown after
inference is rejected with a request to add an annotation. Primitive scalar
casts use `(as T value)`, with both target and source restricted to `bool`,
integers, or floats. The pre-signature pass records
lexically scoped region names, `using` requirements propagated through
function signatures, and `consume` markings; the body pass validates
allocations, movement destinations, escapes, call sites, uniqueness, liveness,
closure captures, and typed function-handle restrictions, rejecting unknown or
conflicting regions before lowering.

Identifiers are symbols: uppercase letters and punctuation are allowed.
Keywords are lowercase and are recognized by the parser in context.

## Scope

Current language and runtime model:

- root `main` region, named `region` scopes, retractable `subregion`
  checkpoints, and `using` owner storage or required regions
- owning headers with separate tied storage
- bounds-checked handles and first-class non-owning slices `[]T`; text is
  `[]u8`; slices allocate with `(new []T)`, `(new []T n)`, or
  `(new []T [value, ...])`
- downward-only closures, typed function handles without captures, and
  dynamic handle isolation
- movement forms `copy`, `clone`, `transmute`, `transmute/deep`, and `escape`
- `invalidate` with deep invalidation of tied storage (no drop/free)
- integer comparisons widen the smaller integer type to the larger one
- primitive scalar casts `(as T value)`
- runtime accounting and leak verification

Not part of the minimal model / not yet implemented:

- built-in `string` or `copy-bytes`; text is `[]u8`
- built-in growable arrays such as `(buffer t)`; growable collections are
  future ordinary library owning types built on `[]T` and `using`
- FFI pinning and pinned region APIs
- region compaction (invalidated slots stay holes until region close)

## QBE-facing ABI

Every exported function takes and returns scalars or pointers. Structs
(`bamm_slice`, `bamm_stats`) cross the ABI only by pointer. No `bool` values
cross the ABI; predicate results are `int` (`0` or `1`).

Handles and region ids are opaque 64-bit integers; zero is never valid.
Allocation targets are selected through open region/subregion/`using` contexts
or passed explicitly as destination region ids to the movement forms. Raw
pointers returned by `bamm_handle_at`/`bamm_slice_at` are transient ABI values
for the immediate access; generated code must not keep them live across calls
that may grow or compact a region.

Movement paths copy bytes to their fresh destination with `memmove` and
invalidate the source handle. `copy` and `clone` remain byte copies by
definition; `copy` rejects owning values and directs callers to `clone`.
User-defined owning types are lowered by the compiler using owner/storage
primitives; `bamm_clone` and `bamm_transmute_deep` directly support plain
values.

## Region backing

Each region owns one virtual reservation made with `mmap(PROT_NONE)`: 16 MiB
for `main` and named regions, one page for an owning value's storage region.
Pages are committed on demand in 64 KiB batches with `mprotect`, and the whole
reservation is released with one `munmap` when the region closes. If a region
outgrows its reservation, a larger reservation is mapped, live handle base
pointers are rebased, used bytes are copied, and the old mapping is unmapped.
Subregion open/close/escape only move the bump offset inside the parent
region; no mapping syscalls happen there.

## Leak verification

All runtime memory, both region reservations and bookkeeping tables, is mapped
through `mmap` and tracked internally. No external leak checker is required.

- `bamm_stats_get` reports live regions, handles, bytes, reserved and committed
  region bytes, open contexts, tied storage regions, and orphaned storage
  regions.
- `bamm_leak_check` returns `1` when no open region/subregion/`using` context,
  named/subregion leak, or orphaned storage region remains; live handles in
  `main` are not leaks because `main` releases them at shutdown.
- `bamm_shutdown` returns the clean flag from `bamm_leak_check`, releases all
  runtime mappings, and asserts that live handles, regions, reservations,
  committed pages, and bookkeeping return to zero.

## Build and test

```sh
cargo test
cargo run -- tests/fixtures/tour.mk   # writes build/tour.qbe and build/tour
./build/tour

make test
make test-sanitize
make test-compiler
```
