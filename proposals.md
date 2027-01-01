# Proposals

## Reject scalar `new` at compile time

**Implemented.** Monk rejects `(new i32)`, `(new i32 42)`,
and equivalent forms for all scalar types. A scalar binding holds a value.
Allocating a scalar and returning only its value would discard the handle.

Use `mut x := 42` for a mutable local. For shared mutable state in a region,
wrap the scalar in a struct and allocate the struct with `new`.
Slices of scalars such as `(new []i32 4)` remain valid.

## Slice assignment and cloning

Reading a slice copies its descriptor, including the handle, offset and length.
Replacing the source slice leaves the copy intact. Both views see edits to
the shared elements. This applies equally to immutable and mutable bindings.

A deep `clone` copies the data for each slice independently. If two fields
refer to the same bytes, editing one cloned field leaves the other field
and the original bytes unchanged.

## Top-level required named lifetimes

```monk
bytes =
    using scratch
        (new []u8 4)
    end
end
```

Future behavior: accept this. Record `scratch` as a required named lifetime on
the top-level value's signature instead of rejecting unknown regions outside
functions. If no consumer provides `scratch`, reject at the program root.

## Scope tokens and per-arena entry stacks (implemented)

- Each arena keeps a chunked stack of handle entries. Chunks stay mapped
  until runtime shutdown. Each arena root and subregion has a scope token.
  Serials and scope generations increase across runtime restarts.
- An arena handle needs a live entry, matching serial and matching active
  scope generation. Closing a subregion clears the token's generation,
  subtracts its direct counts and resets both watermarks in constant time.
- Owned storage belongs to the owner's birth scope, even if opened later.
  Closing that scope also invalidates all descendant storage immediately.
  While reclamation is pending, storage lookups check the ancestor tokens.
  Normal allocations reclaim one retired arena at a time. Profiling settles
  retired per-site totals before the next handle allocation. Statistics,
  leak checks and shutdown drain pending work.
- The destination arena supplies the scope for a new entry. Data allocated
  in an outer arena from inside a full region survives the inner close.
  Allocation zeros the payload. Rewinding leaves its bytes untouched.
- Escape compacts survivors with `memmove` in allocation order and keeps
  their entries and serials. It transfers their accounting and owned
  storage to the parent. Slots through the last survivor stay reserved.
