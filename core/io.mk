// descriptor-based readers and writers over libc.

enum io-error =
  read-failed
  write-failed
end

type reader =
  fd i32
end

type writer =
  fd i32
end

--@ reader
stdin = (reader 0)

--@ writer
stdout = (writer 1)

--@ writer
stderr = (writer 2)

--@ i32 ptr u64 i64
extern c-read fd buf count = "read"

--@ i32 ptr u64 i64
extern c-write fd buf count = "write"

--@ writer []u8 (result u64 io-error)
write out data =
  fd := out.fd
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

--@ writer u8 (result u64 io-error)
write-byte out byte =
  mut data := (new []u8 1)
  data[0] = byte
  (write out data)
end

--@ []u8 (result u64 io-error)
write-stdout data =
  (write stdout data)
end

--@ []u8 (result u64 io-error)
write-stderr data =
  (write stderr data)
end

--@ reader (result []u8 io-error)
read-all input =
  fd := input.fd
  buffer := (cstr (new []u8 4096))
  mut out := (new [..]u8 0)
  mut running := true
  mut failed := false
  while running
    n := (c-read fd buffer 4096)
    if (< n 0)
      failed = true
      running = false
    else if (= n 0)
      running = false
    else
      part := (ffi-copy buffer (as u64 n))
      mut j := 0
      while (< j (len part))
        (append out part[j])
        j = (+ j 1)
      end
    end
  end
  if failed
    .err .read-failed
  else
    .ok out
  end
end

--@ (result []u8 io-error)
read-stdin =
  (read-all stdin)
end
