// raw []u8 byte operations.
//
// functions that return a new slice allocate in the caller's current target;
// views returned by find/strip/trim/split borrow their input.

--@ []u8 []u8 bool
equal a b =
  if (not= (len a) (len b))
    false
  else
    mut i := 0
    mut same := true
    while (and same (< i (len a)))
      if (not= a[i] b[i])
        same = false
      end
      i = (+ i 1)
    end
    same
  end
end

--@ []u8 []u8 i32
compare a b =
  mut i := 0
  mut done := false
  mut result := 0
  while (and (not done) (and (< i (len a)) (< i (len b))))
    if (< a[i] b[i])
      result = -1
      done = true
    else if (> a[i] b[i])
      result = 1
      done = true
    else
      i = (+ i 1)
    end
  end
  if done
    result
  else if (< (len a) (len b))
    -1
  else if (> (len a) (len b))
    1
  else
    0
  end
end

--@ []u8 []u8 bool
starts-with bytes prefix =
  if (> (len prefix) (len bytes))
    false
  else
    mut i := 0
    mut ok := true
    while (and ok (< i (len prefix)))
      if (not= bytes[i] prefix[i])
        ok = false
      end
      i = (+ i 1)
    end
    ok
  end
end

--@ []u8 []u8 bool
ends-with bytes suffix =
  if (> (len suffix) (len bytes))
    false
  else
    offset := (- (len bytes) (len suffix))
    mut i := 0
    mut ok := true
    while (and ok (< i (len suffix)))
      if (not= bytes[(+ offset i)] suffix[i])
        ok = false
      end
      i = (+ i 1)
    end
    ok
  end
end

--@ []u8 u8 (option u64)
find-byte bytes byte =
  mut i := (as u64 0)
  mut found := false
  mut result := (as u64 0)
  while (and (not found) (< i (len bytes)))
    if (= bytes[i] byte)
      result = i
      found = true
    else
      i = (+ i 1)
    end
  end
  if found
    (.some result)
  else
    .none
  end
end

--@ []u8 []u8 (option u64)
find bytes needle =
  if (= (len needle) 0)
    (.some 0)
  else
    mut i := (as u64 0)
    mut found := false
    mut result := (as u64 0)
    while (and (not found) (<= (+ i (len needle)) (len bytes)))
      mut j := 0
      mut same := true
      while (and same (< j (len needle)))
        if (not= bytes[(+ i j)] needle[j])
          same = false
        end
        j = (+ j 1)
      end
      if same
        result = i
        found = true
      else
        i = (+ i 1)
      end
    end
    if found
      (.some result)
    else
      .none
    end
  end
end

--@ []u8 []u8 bool
contains bytes needle =
  match (find bytes needle)
  .some _
    true
  .none
    false
  end
end

--@ []u8 u8 (option u64)
find-last-byte bytes byte =
  mut i := (len bytes)
  mut found := false
  mut result := (as u64 0)
  while (and (not found) (> i 0))
    i = (- i 1)
    if (= bytes[i] byte)
      result = i
      found = true
    end
  end
  if found
    (.some result)
  else
    .none
  end
end

--@ u8 bool
is-space byte =
  (or (= byte ' ')
      (or (= byte '\t')
          (or (= byte '\n')
              (or (= byte '\r') (or (= byte 11) (= byte 12))))))
end

--@ []u8 []u8 []u8
strip-prefix bytes prefix =
  if (starts-with bytes prefix)
    bytes[(len prefix):(len bytes)]
  else
    bytes
  end
end

--@ []u8 []u8 []u8
strip-suffix bytes suffix =
  if (ends-with bytes suffix)
    bytes[0:(- (len bytes) (len suffix))]
  else
    bytes
  end
end

--@ []u8 []u8
trim-left bytes =
  mut i := 0
  while (and (< i (len bytes)) (is-space bytes[i]))
    i = (+ i 1)
  end
  bytes[i:(len bytes)]
end

--@ []u8 []u8
trim-right bytes =
  mut stop := (len bytes)
  while (and (> stop 0) (is-space bytes[(- stop 1)]))
    stop = (- stop 1)
  end
  bytes[0:stop]
end

--@ []u8 []u8
trim bytes =
  (trim-right (trim-left bytes))
end

--@ []u8 []u8
copy-bytes bytes =
  mut out := (new []u8 (len bytes))
  mut i := 0
  while (< i (len bytes))
    out[i] = bytes[i]
    i = (+ i 1)
  end
  out
end

--@ []u8 []u8 u64
copy-bytes-into dest src =
  mut n := (len dest)
  if (< (len src) n)
    n = (len src)
  end
  mut i := 0
  while (< i n)
    dest[i] = src[i]
    i = (+ i 1)
  end
  n
end

--@ []u8 u8 u64
fill bytes byte =
  mut i := 0
  while (< i (len bytes))
    bytes[i] = byte
    i = (+ i 1)
  end
  (len bytes)
end

--@ []u8 []u8 []u8
concat left right =
  mut out := (new []u8 (+ (len left) (len right)))
  mut i := 0
  while (< i (len left))
    out[i] = left[i]
    i = (+ i 1)
  end
  mut j := 0
  while (< j (len right))
    out[(+ i j)] = right[j]
    j = (+ j 1)
  end
  out
end

--@ []u8 u64 []u8
repeat bytes count =
  if (or (= (len bytes) 0) (= count 0))
    (new []u8 0)
  else
    mut out := (new []u8 (* (len bytes) count))
    mut i := 0
    while (< i (len out))
      out[i] = bytes[(% i (len bytes))]
      i = (+ i 1)
    end
    out
  end
end

--@ [][]u8 []u8 []u8
join parts sep =
  if (= (len parts) 0)
    (new []u8 0)
  else
    mut total := 0
    mut i := 0
    while (< i (len parts))
      total = (+ total (len parts[i]))
      i = (+ i 1)
    end
    total = (+ total (* (len sep) (- (len parts) 1)))
    mut out := (new []u8 total)
    mut at := 0
    i = 0
    while (< i (len parts))
      if (> i 0)
        mut k := 0
        while (< k (len sep))
          out[at] = sep[k]
          at = (+ at 1)
          k = (+ k 1)
        end
      end
      mut j := 0
      while (< j (len parts[i]))
        out[at] = parts[i][j]
        at = (+ at 1)
        j = (+ j 1)
      end
      i = (+ i 1)
    end
    out
  end
end

--@ []u8 u8 [][]u8
split bytes delimiter =
  mut parts := 1
  mut i := 0
  while (< i (len bytes))
    if (= bytes[i] delimiter)
      parts = (+ parts 1)
    end
    i = (+ i 1)
  end
  mut out := (new [][]u8 parts)
  mut start := 0
  mut slot := 0
  i = 0
  while (< i (len bytes))
    if (= bytes[i] delimiter)
      out[slot] = bytes[start:i]
      slot = (+ slot 1)
      start = (+ i 1)
    end
    i = (+ i 1)
  end
  out[slot] = bytes[start:(len bytes)]
  out
end

