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

## Scope tokens and per-arena entry stacks (implementing)

Replace the per-arena linked entry list and per-entry free list with:

- A per-arena stack of handle entries (`entry_count` checkpoint), stored in
  pooled chunks that stay mapped for the process lifetime.
- A pooled `bamm_scope` token per arena root and per subarena. Scope tokens
  carry a unique, never-repeating generation from a separate counter
  (`active_gen`; close sets it to 0, reopening takes the next generation).
- Entry liveness is `alive && serial match && scope->active_gen == scope_gen`
  for arena entries. The serial is globally monotonic. Subarena close resets
  the arena's entry stack and bump watermarks, deactivates the scope token,
  subtracts per-scope accounting, and destroys child arenas attached to the
  scope. It does not walk entries.
- `e->scope` is the scope of the destination arena (`a->scope`), never the
  caller's current scope. Allocating into an outer arena from an inner block
  uses the outer arena's scope and survives the inner close.
- Storage arenas belong to the owner's birth scope (`e->scope`), even when
  created later by `owner_ensure_storage` inside an inner scope. Transmute
  and escape re-home storage to the owner's new scope.
- Payload zeroing moves from `arena_rewind` to allocation. Escape's moved
  allocation skips zeroing and copies with `memmove` because source and
  destination ranges may overlap.
- `escape` closes the subarena scope token, resets the arena to the
  checkpoint, allocates one parent-scope entry, and copies the escaped
  payload once.
