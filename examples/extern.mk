// a small `extern` example.
//
// `extern` declares a private C-ABI function that the linker resolves.
// annotations list parameter types in order, then the return type.
// extern names are not exported: wrap them in ordinary Monk functions so
// callers only see normal Monk values.

fmt = import "core/fmt"

// ptr and other c types are only available on extern function calls

--@ ptr u64
extern c-strlen text = "strlen"

--@ ptr i32
extern c-puts text = "puts"

// `cstr` copies a []u8 to a NUL-terminated C string and returns a transient
// pointer. The pointer cannot escape the binding module or be stored in a
// normal value; it can only be passed to an extern call.

--@ []u8 u64
text-length text =
  (c-strlen (cstr text))
end

--@ []u8 i32
say text =
  (c-puts (cstr text))
end

main =
  n := (text-length "extern")
  if (= n 6)
    (fmt.println "strlen ok")
  else
    (fmt.println "strlen bad")
  end
  (say "puts ok\n")
end
