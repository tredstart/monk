// []T is built in: handle + len, non-owning.
// text is []u8; a growable collection is an ordinary library owning type.
type (owning text) =
    bytes []u8
end
