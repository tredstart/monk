// Accepted by the compiler.
// `get` captures `bytes`, but capturing is not treated as an alias for
// uniqueness. `invalidate bytes` is accepted while the closure still holds
// the slice. Calling `get` afterward accesses dead slice storage.
// bamm.md Rule 18 requires the target of `invalidate` to be the only live
// handle to the value; a capturing closure is another live user of it.


// ACTUAL CASE, needs review according to bamm.

main =
  bytes := (new []u8 "Alpha")
  get := (fn i = bytes[i] end)
  (invalidate bytes)
  (puts (new []u8 [(get 0), (get 1), (get 2), (get 3), (get 4)]))
end
