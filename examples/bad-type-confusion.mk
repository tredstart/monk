// A few type-confusion probes in one file.

union value =
  small u8
  large i64
end

enum color =
  red
  green
end

union paint =
  red i32
  green []u8
end

// Snapshot test: mutate the matched union to a different variant inside the
// arm, then use the old arm's payload. If the match is not a snapshot this
// can read the large payload through the small binding.
--@ i32
snapshot-small =
  mut v := (.small 7)
  match v
  .small x
    v = (.large 1099511627775)
    (as i32 x)
  .large y
    (as i32 y)
  end
end

// Two tagged types share variant names `red`/`green`; make sure annotations
// keep the payload typed correctly for each owner.
--@ i32
enum-red-byte =
  --@ color
  c := (.red)
  match c
  .red
    1
  .green
    2
  end
end

--@ i32
union-red-byte =
  --@ paint
  p := (.red 9)
  match p
  .red n
    n
  .green s
    (as i32 (len s))
  end
end

// Nested generic unions: option of result.
--@ i32 (result i32 i32)
make-err x =
  (.err x)
end

--@ i32
nested-unions =
  --@ (option (result i32 i32))
  v := (.some (make-err 13))
  match v
  .none
    0
  .some r
    match r
    .ok n
      n
    .err e
      e
    end
  end
end

// Union array with different payload shapes.
--@ []value
union-array =
  (new []value [.small 3, .large 250, .small 11])
end

main =
  (puts (new []u8 "snapshot:"))
  (puts (new []u8 [(as u8 (+ 48 (snapshot-small)))]))
  (puts (new []u8 [(as u8 (+ 48 (enum-red-byte)))]))
  (puts (new []u8 [(as u8 (+ 48 (union-red-byte)))]))
  (puts (new []u8 [(as u8 (+ 48 (nested-unions)))]))
  arr := (union-array)
  mut total := 0
  mut i := 0
  while (< i (len arr))
    match arr[i]
    .small x
      total = (+ total (as i32 x))
    .large y
      total = (+ total (as i32 y))
    end
    i = (+ i 1)
  end
  (puts (new []u8 "types-ok"))
end
