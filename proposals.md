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
