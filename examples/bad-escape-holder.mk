// Accepted by the compiler.
// bamm.md Rule 15: an escaped value must not contain non-owning handles or
// slices that point into subregion scratch memory. `holder` is a plain product
// holding a slice backed by `scratch`; the compiler only checks `holder`
// itself, not its slice field. After the subregion ends, `h.s` points at dead
// subregion storage.

// FIX: escape was intended to be deep by definition. bamm.md rule 15 is made up by an llm

type holder =
  s []u8
end

--@ holder
leak-holder =
  subregion scratch
    b := (new []u8 "Alpha")
    h := (holder b)
    (escape h)
  end
end

main =
  h := (leak-holder)
  (puts h.s)
end
