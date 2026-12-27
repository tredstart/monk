// slash-separated POSIX-style path helpers.
//
// dirname, basename, and extension borrow their input; join allocates.

bytes = import "core/bytes"

--@ []u8 bool
is-absolute path =
  if (= (len path) 0)
    false
  else
    (= path[0] '/')
  end
end

--@ []u8 []u8
dirname path =
  if (= (len path) 0)
    "."
  else
    mut stop := (len path)
    while (and (> stop 1) (= path[(- stop 1)] '/'))
      stop = (- stop 1)
    end
    mut i := stop
    mut found := false
    while (and (not found) (> i 0))
      i = (- i 1)
      if (= path[i] '/')
        found = true
      end
    end
    if (not found)
      "."
    else if (= i 0)
      path[0:1]
    else
      path[0:i]
    end
  end
end

--@ []u8 []u8
basename path =
  if (= (len path) 0)
    "."
  else
    mut stop := (len path)
    while (and (> stop 1) (= path[(- stop 1)] '/'))
      stop = (- stop 1)
    end
    if (and (= stop 1) (= path[0] '/'))
      path[0:1]
    else
      mut i := stop
      mut found := false
      while (and (not found) (> i 0))
        i = (- i 1)
        if (= path[i] '/')
          found = true
        end
      end
      if found
        path[(+ i 1):stop]
      else
        path[0:stop]
      end
    end
  end
end

--@ []u8 []u8
extension path =
  if (= (len path) 0)
    ""
  else
    mut base := 0
    mut i := 0
    while (< i (len path))
      if (= path[i] '/')
        base = (+ i 1)
      end
      i = (+ i 1)
    end
    mut dot := base
    mut found := false
    i = base
    while (< i (len path))
      if (= path[i] '.')
        dot = i
        found = true
      end
      i = (+ i 1)
    end
    if (or (not found) (= dot base))
      path[(len path):(len path)]
    else
      path[(+ dot 1):(len path)]
    end
  end
end

--@ []u8 []u8 []u8
join left right =
  if (= (len left) 0)
    (bytes.copy-bytes right)
  else if (= (len right) 0)
    (bytes.copy-bytes left)
  else if (is-absolute right)
    (bytes.copy-bytes right)
  else
    left-slash := (= left[(- (len left) 1)] '/')
    right-slash := (= right[0] '/')
    mut skip := 0
    mut sep := 1
    if (and left-slash right-slash)
      skip = 1
      sep = 0
    else if (or left-slash right-slash)
      sep = 0
    end
    total := (+ (+ (len left) sep) (- (len right) skip))
    mut out := (new []u8 total)
    mut at := 0
    mut i := 0
    while (< i (len left))
      out[at] = left[i]
      at = (+ at 1)
      i = (+ i 1)
    end
    if (> sep 0)
      out[at] = '/'
      at = (+ at 1)
    end
    mut j := skip
    while (< j (len right))
      out[at] = right[j]
      at = (+ at 1)
      j = (+ j 1)
    end
    out
  end
end
