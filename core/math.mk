// scalar math helpers.
//
// abs-i64 wraps for the minimum i64 value because the positive result does
// not fit in i64.

--@ i64 i64
abs-i64 value =
  if (< value 0)
    (- 0 value)
  else
    value
  end
end

--@ i64 i64 i64
min-i64 left right =
  if (< left right)
    left
  else
    right
  end
end

--@ i64 i64 i64
max-i64 left right =
  if (> left right)
    left
  else
    right
  end
end

--@ i64 i64 i64 i64
clamp-i64 value low high =
  (max-i64 low (min-i64 high value))
end

--@ f64 f64
abs-f64 value =
  if (< value 0.0)
    (- 0.0 value)
  else
    value
  end
end

--@ f64 f64 f64
min-f64 left right =
  if (< left right)
    left
  else
    right
  end
end

--@ f64 f64 f64
max-f64 left right =
  if (> left right)
    left
  else
    right
  end
end

--@ f64 f64 f64 f64
clamp-f64 value low high =
  (max-f64 low (min-f64 high value))
end
