// []T is built in: items + len, non-owning.
// string owns its bytes; it is not a slice.
type (owning string) =
    bytes []u8
end
