// scalar and template formatting plus stdout helpers.

io = import "core/io"

union format-arg =
  text []u8
  int i64
  uint u64
  bool bool
end

--@ bool []u8
format-bool value =
  if value
    "true"
  else
    "false"
  end
end

--@ u64 []u8
format-uint value =
  mut n := value
  mut digits := (as u64 1)
  if (> n (as u64 0))
    mut count := (as u64 0)
    while (> n (as u64 0))
      n = (/ n (as u64 10))
      count = (+ count (as u64 1))
    end
    digits = count
  end
  mut out := (new []u8 digits)
  mut pos := digits
  n = value
  if (= n (as u64 0))
    out[0] = '0'
  else
    while (> n (as u64 0))
      pos = (- pos (as u64 1))
      out[pos] = (as u8 (+ (as u64 48) (% n (as u64 10))))
      n = (/ n (as u64 10))
    end
  end
  out
end

--@ i64 []u8
format-int value =
  negative := (< value (as i64 0))
  mag := if negative
    (as u64 (- (as i64 0) value))
  else
    (as u64 value)
  end
  mut n := mag
  mut digits := (as u64 1)
  if (> n (as u64 0))
    mut count := (as u64 0)
    while (> n (as u64 0))
      n = (/ n (as u64 10))
      count = (+ count (as u64 1))
    end
    digits = count
  end
  mut width := digits
  if negative
    width = (+ width (as u64 1))
  end
  mut out := (new []u8 width)
  if negative
    out[0] = '-'
  end
  mut pos := width
  n = mag
  if (= n (as u64 0))
    out[0] = '0'
  else
    while (> n (as u64 0))
      pos = (- pos (as u64 1))
      out[pos] = (as u8 (+ (as u64 48) (% n (as u64 10))))
      n = (/ n (as u64 10))
    end
  end
  out
end

--@ format-arg []u8
format-value arg =
  match arg
  .text value
    value
  .int value
    (format-int value)
  .uint value
    (format-uint value)
  .bool value
    (format-bool value)
  end
end

// Replace `{}` with the next format argument in order.
// `{{` and `}}` emit literal braces; missing arguments leave `{}` intact.
--@ []u8 []format-arg []u8
format template args =
  mut out := (new [..]u8 0)
  mut i := 0
  mut next-arg := 0
  while (< i (len template))
    byte := template[i]
    if (= byte '{')
      if (< (+ i 1) (len template))
        after := template[(+ i 1)]
        if (= after '{')
          (append out '{')
          i = (+ i 2)
        else if (= after '}')
          if (< next-arg (len args))
            piece := (format-value args[next-arg])
            mut j := 0
            while (< j (len piece))
              (append out piece[j])
              j = (+ j 1)
            end
            next-arg = (+ next-arg 1)
          else
            (append out '{')
            (append out '}')
          end
          i = (+ i 2)
        else
          (append out byte)
          i = (+ i 1)
        end
      else
        (append out byte)
        i = (+ i 1)
      end
    else if (= byte '}')
      if (and (< (+ i 1) (len template))
              (= template[(+ i 1)] '}'))
        (append out '}')
        i = (+ i 2)
      else
        (append out byte)
        i = (+ i 1)
      end
    else
      (append out byte)
      i = (+ i 1)
    end
  end
  out
end

--@ []u8 (result u64 io.io-error)
print text =
  (io.write-stdout text)
end

--@ []u8 (result u64 io.io-error)
println text =
  match (io.write-stdout text)
  .ok written
    match (io.write-stdout "\n")
    .ok _
      (.ok (+ written 1))
    .err e
      (.err e)
    end
  .err e
    (.err e)
  end
end
