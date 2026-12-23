// process arguments exposed as ordinary Monk values.
//
// `argv[0]` is the program path; `argv[1..]` are the arguments passed by the
// caller. Bounds-checked access is also available through `(arg i)`.

--@ i32
extern c-argc = "bamm_get_argc"

--@ i32 ptr
extern c-argv index = "bamm_get_argv"

--@ ptr u64
extern c-strlen text = "strlen"

--@ i32 [] []u8
collect-args count =
  mut out := (new [] []u8 count)
  mut i := 0
  while (< i count)
    p := (c-argv i)
    n := (c-strlen p)
    out[i] = (ffi-copy p n)
    i = (+ i 1)
  end
  out
end

--@ i32
argc = (c-argc)

--@ [] []u8
argv = (collect-args (c-argc))

--@ i32 (option []u8)
arg index =
  if (and (>= index 0) (< index (c-argc)))
    (.some argv[index])
  else
    .none
  end
end
