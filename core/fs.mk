// basic file and stream helpers over POSIX libc.
//
// all pointers are transient locals inside this binding module; callers only
// see slices, scalars, and the fs-error enum.

enum fs-error =
  open-failed
  read-failed
  write-failed
  close-failed
  remove-failed
  rename-failed
  invalid-path
end

--@ fs-error []u8
error-message error =
  match error
  .open-failed
    "open failed"
  .read-failed
    "read failed"
  .write-failed
    "write failed"
  .close-failed
    "close failed"
  .remove-failed
    "remove failed"
  .rename-failed
    "rename failed"
  .invalid-path
    "invalid path"
  end
end

// POSIX open constants and 0666 creation mode (masked by the process umask).
// Values are Linux/Unix; a platform binding can replace this module later.
read-only = 0
write-only = 1
create-truncate-write = (+ 1 (+ 64 512))
create-append-write = (+ 1 (+ 64 1024))
create-mode = 438

--@ ptr i32 i32 i32
extern c-open path flags mode = "open"

--@ ptr i32 i32
extern c-access path mode = "access"

--@ i32 ptr u64 i64
extern c-read fd buf count = "read"

--@ i32 ptr u64 i64
extern c-write fd buf count = "write"

--@ i32 i64
extern c-close fd = "close"

--@ ptr i32
extern c-unlink path = "unlink"

--@ ptr ptr i32
extern c-rename from to = "rename"

--@ []u8 []u8 []u8
append-bytes left right =
  mut out := (new [..]u8 0)
  mut i := 0
  while (< i (len left))
    (append out left[i])
    i = (+ i 1)
  end
  mut j := 0
  while (< j (len right))
    (append out right[j])
    j = (+ j 1)
  end
  out
end

--@ []u8 bool
valid-path path =
  mut i := 0
  mut ok := true
  while (and ok (< i (len path)))
    if (= path[i] 0)
      ok = false
    end
    i = (+ i 1)
  end
  ok
end

--@ i32 (result []u8 fs-error)
read-all-fd fd =
  input := (cstr (new []u8 4096))
  mut out := (new [..]u8 0)
  mut running := true
  mut failed := false
  while running
    n := (c-read fd input 4096)
    if (< n 0)
      failed = true
      running = false
    else
      if (= n 0)
        running = false
      else
        part := (ffi-copy input (as u64 n))
        mut j := 0
        while (< j (len part))
          (append out part[j])
          j = (+ j 1)
        end
      end
    end
  end
  if failed
    .err .read-failed
  else
    .ok out
  end
end

--@ i32 []u8 (result u64 fs-error)
write-all-fd fd data =
  mut offset := 0
  mut failed := false
  while (and (not failed) (< offset (len data)))
    rest := data[offset:(len data)]
    p := (cstr rest)
    n := (c-write fd p (len rest))
    if (<= n 0)
      failed = true
    else
      offset = (+ offset (as u64 n))
    end
  end
  if failed
    .err .write-failed
  else
    .ok offset
  end
end

--@ []u8 (result []u8 fs-error)
read-file path =
  if (not (valid-path path))
    .err .invalid-path
  else
    fd := (c-open (cstr path) read-only 0)
    if (< fd 0)
      .err .open-failed
    else
      result := (read-all-fd fd)
      closed := (c-close fd)
      match result
      .ok bytes
        if (< closed 0)
          .err .close-failed
        else
          .ok bytes
        end
      .err e
        (.err e)
      end
    end
  end
end

--@ (result []u8 fs-error)
read-stdin =
  (read-all-fd 0)
end

--@ []u8 (result u64 fs-error)
write-stdout data =
  (write-all-fd 1 data)
end

--@ []u8 (result u64 fs-error)
write-stderr data =
  (write-all-fd 2 data)
end

--@ []u8 []u8 (result u64 fs-error)
write-file path data =
  if (not (valid-path path))
    .err .invalid-path
  else
    fd := (c-open (cstr path) create-truncate-write create-mode)
    if (< fd 0)
      .err .open-failed
    else
      result := (write-all-fd fd data)
      closed := (c-close fd)
      match result
      .ok written
        if (< closed 0)
          .err .close-failed
        else
          .ok written
        end
      .err e
        (.err e)
      end
    end
  end
end

--@ []u8 []u8 (result u64 fs-error)
append-file path data =
  if (not (valid-path path))
    .err .invalid-path
  else
    fd := (c-open (cstr path) create-append-write create-mode)
    if (< fd 0)
      .err .open-failed
    else
      result := (write-all-fd fd data)
      closed := (c-close fd)
      match result
      .ok written
        if (< closed 0)
          .err .close-failed
        else
          .ok written
        end
      .err e
        (.err e)
      end
    end
  end
end

--@ []u8 bool
file-exists path =
  if (valid-path path)
    (= (c-access (cstr path) 0) 0)
  else
    false
  end
end

--@ []u8 (result bool fs-error)
remove-file path =
  if (not (valid-path path))
    .err .invalid-path
  else if (< (c-unlink (cstr path)) 0)
    .err .remove-failed
  else
    .ok true
  end
end

--@ []u8 []u8 (result bool fs-error)
rename-file from to =
  if (or (not (valid-path from)) (not (valid-path to)))
    .err .invalid-path
  else if (< (c-rename (cstr from) (cstr to)) 0)
    .err .rename-failed
  else
    .ok true
  end
end
