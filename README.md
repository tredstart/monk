# monk runtime

Runtime for Monk's Bolt Action Memory Model (BAMM), exposing a C ABI for QBE
generated code. See `/home/salty/projects/monk-tour/bamm.md` for the language
specification.

## Scope

Current runtime supports:

- root `main` arena, named arena scopes, subarenas, and `using` owner storage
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
passed explicitly as destination arena ids to the movement forms.

Movement paths copy bytes to their fresh destination with `memmove` and
invalidate the source handle. `copy` and `clone` remain byte copies by
definition; `copy` rejects owning values and directs callers to `clone`.
User-defined owning types are lowered by the compiler using owner/storage
primitives; `bamm_clone` and `bamm_transmute_deep` directly support plain
values and `string`.

## Leak verification

All runtime memory, both arena chunks and bookkeeping tables, is mapped through
`mmap` and tracked internally. No external leak checker is required.

- `bamm_stats_get` reports live arenas, handles, bytes, mapped bytes, open
  contexts, tied storage arenas, and orphaned storage arenas.
- `bamm_leak_check` returns `1` when no open arena/subarena/`using` context,
  named/subarena leak, or orphaned storage arena remains; live handles in
  `main` are not leaks because `main` releases them at shutdown.
- `bamm_shutdown` returns the clean flag from `bamm_leak_check`, releases all
  runtime mappings, and asserts that live handles, arenas, chunks, and
  bookkeeping return to zero.

## Build and test

```sh
make test
make test-sanitize
```
