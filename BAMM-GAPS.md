# Monk memory model audit

Working tree on 2026-12-30, including the local compiler changes after `fa36586`.
Rule numbers refer to the older `../bamm.md`. Examples use current Monk syntax.

**Fix first — a region handle can survive its region through a struct field.**
The checker accepts the program below. The runtime catches the dead handle.
The current fuzzer cannot generate this case.

## Confirmed checker gaps

### 1. A struct containing only scalars can outlive its storage

```monk
type point =
  x i32
end
type box =
  p point
end
main =
  mut b := (new box)
  region scratch
    p := (new point 42)
    b.p = p
  end
  (println b.p.x)
end
```

| Case tested | Observed |
| --- | --- |
| Program above | Compiles, then aborts with `bamm: handle_at: dead or invalid handle` |
| Change `x` to `[]u8` and `42` to `"ok"` | Checker rejects the store because `scratch` ends first |

The [store check](src/check.rs#L4213) skips types classified as
[copyable](src/check.rs#L6202). The [QBE backend](src/qbe.rs#L1015)
represents both products as handles. The assignment copies a 16-byte handle
into the box. Closing `scratch` invalidates the point it refers to.

**Required behavior under the current assignment rule** — reject `b.p = p`
because the destination outlives the source. Keep same-region stores legal.
If a future operation promises a value copy, verify that it actually copies
the payload into storage that lives long enough.

**Regression cases to add** — field and indexed stores, constructor arguments,
returns through helpers, and option payloads. Test both region and stack
sources. Only the field example above is a confirmed failure.

### 2. A temporary alias can permanently block invalidation

```monk
type cell =
  x []u8
end
main =
  c := (new cell "ok")
  region scratch
    alias := c
    (println alias.x)
  end
  (invalidate c)
end
```

The checker reports that `c` is aliased even after `alias` leaves scope.
Removing the inner block makes the program compile. [Alias tracking](src/check.rs#L2684)
clears a uniqueness flag. Rule 10 calls for checking which aliases are still
live at the operation. This is a conservative rejection. Recover uniqueness
only when no alias remains in a binding, field, collection or closure.

## Where the old BAMM rules stand

| Area | Current behavior and remaining work |
| --- | --- |
| Regions, escape, lifetimes (2–6) | Region nesting, subregion escape and cross-region checks exist. The checker uses [function summaries](src/summary.rs#L4) for stores, returns and invalidation. An origin such as `Inside(0)` groups values loaded through one argument. Test whether distinct fields retain enough information across calls. |
| Copy, clone, moves, consume (7–11) | Implemented with restrictions. Some movement forms reject fixed arrays. Track live aliases more precisely before relaxing uniqueness checks. |
| Owned collections (12, 17a–b) | Owning storage and `using` exist. Missing a checked operation like `buf-swap-take` that removes an element and proves the collection surrendered it. |
| Handles and invalidation (13, 15) | Bounds and liveness checks exist. [Invalidation](bamm.c#L565) retires the entry and destroys owned storage. The old rule promising zeroed payload bytes differs from this behavior. |
| Compaction, pinning and FFI (14, 16–18) | [No compaction modes](bamm.h#L170) or arena pinning. Arena growth can move data. FFI has pointer restrictions, but stable borrowed pointers and general scoped resource cleanup are missing. Runtime state is process-global. Thread-local contexts remain future work. |
| Stack values, callbacks and matching (19–23) | QBE stack slots, caller-provided result storage, closure restrictions, typed function checks, match snapshots and options exist. The checker/backend disagreement in case 1 is the immediate gap. |

**Current design decisions** — ordinary aggregate storage uses QBE's native
`alloc8` where stack storage is needed. User code requests region allocation
with `new`. Scalar `new` is rejected. Strings follow `[]u8` rules.
[Assignment shares elements and clone copies each slice independently](proposals.md#slice-assignment-and-cloning).
The old spec leaves `escape/deep` and concurrency open.

## What fuzzing actually checks

[The script](fuzz-shard.sh) uses three seeds. At the default 200,000 iterations
per seed, that is **600,000 candidate programs**. Workers split the checks
by index. Each worker prints the full per-seed iteration count. Only accepted
cases normally reach native execution. A passing run gives no percentage
of checker branches or BAMM rules covered.

| Layer | Scope |
| --- | --- |
| [Generator](tests/fuzz.rs#L128) | 14 statement forms around a node and an owning list. Generates links, option matches, region and subregion blocks, owner storage, invalidation, clone and up to two nonrecursive helper functions. |
| [Model](tests/fuzz.rs#L541) | Checks whether executed reads and writes touch dead objects. Models region and subregion blocks alike. Strings have liveness but no byte contents. |
| [Native comparison](tests/fuzz.rs#L801) | Compares process success with the model's verdict. A build failure or disagreement fails the test. It does not compare returned values or printed output. |
| [Rejected cases](tests/fuzz.rs#L643) | Skipped before simulation. A safe program rejected by the checker, such as case 2, cannot be identified this way. |

**Outside the generator** — scalar-only products, general stack constructors
and returns, slice indexing and replacement, allocation sizes, loops,
recursion, `escape`, `copy`, `transmute`, `consume`, callbacks and FFI.
Some have [checker](tests/check.rs), [lifetime](tests/soundness.rs),
[execution](tests/handles.rs), [QBE](tests/qbe_stack.rs) and [FFI](tests/ffi.rs)
regressions. The last local suite passed 207 Rust tests plus C runtime and
sanitizer checks. This audit did not launch a fuzz run.

## Next steps

1. Turn case 1 into a regression and align lifetime checks with what each store actually copies.
2. Generate scalar-only products, stack returns and nested slices. Compare observable values so a wrong result that exits successfully is caught.
3. Add known-safe cases to measure false rejections. Track generated, accepted and executed counts by operation and storage kind.
4. Extend the model to cover escape, ownership transfer and calls through callbacks before increasing iteration counts again.
