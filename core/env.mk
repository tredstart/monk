// environment variable lookup over libc.

--@ ptr ptr
extern c-getenv name = "getenv"

--@ ptr u64
extern c-strlen text = "strlen"

--@ []u8 (option []u8)
get name =
  mut i := 0
  mut bad := false
  while (and (not bad) (< i (len name)))
    if (= name[i] 0)
      bad = true
    end
    i = (+ i 1)
  end
  if bad
    .none
  else
    p := (c-getenv (cstr name))
    if (= p null)
      .none
    else
      (.some (ffi-copy p (c-strlen p)))
    end
  end
end

--@ []u8 bool
has name =
  mut i := 0
  mut bad := false
  while (and (not bad) (< i (len name)))
    if (= name[i] 0)
      bad = true
    end
    i = (+ i 1)
  end
  if bad
    false
  else
    p := (c-getenv (cstr name))
    (not (= p null))
  end
end
