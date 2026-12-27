// strict ASCII parsing for integers and booleans.
//
// inputs are not trimmed; the whole slice must be valid.

enum parse-error =
  empty
  invalid
  overflow
end

--@ []u8 (result u64 parse-error)
parse-uint bytes =
  if (= (len bytes) 0)
    .err .empty
  else
    mut i := 0
    mut value := (as u64 0)
    mut ok := true
    mut overflow := false
    while (and ok (< i (len bytes)))
      b := bytes[i]
      if (or (< b '0') (> b '9'))
        ok = false
      else
        digit := (as u64 (- b '0'))
        if (or (> value (as u64 1844674407370955161))
               (and (= value (as u64 1844674407370955161))
                    (> digit (as u64 5))))
          overflow = true
          ok = false
        else
          value = (+ (* value (as u64 10)) digit)
          i = (+ i 1)
        end
      end
    end
    if (not ok)
      if overflow
        .err .overflow
      else
        .err .invalid
      end
    else
      .ok value
    end
  end
end

--@ []u8 (result i64 parse-error)
parse-int bytes =
  if (= (len bytes) 0)
    .err .empty
  else
    mut i := 0
    mut negative := false
    if (= bytes[0] '-')
      negative = true
      i = 1
    else if (= bytes[0] '+')
      i = 1
    end
    if (>= i (len bytes))
      .err .invalid
    else
      max-before := (as u64 922337203685477580)
      last-digit := if negative (as u64 8) else (as u64 7) end
      limit := (+ (* max-before (as u64 10)) last-digit)
      mut value := (as u64 0)
      mut ok := true
      mut overflow := false
      while (and ok (< i (len bytes)))
        b := bytes[i]
        if (or (< b '0') (> b '9'))
          ok = false
        else
          digit := (as u64 (- b '0'))
          if (or (> value max-before)
                 (and (= value max-before) (> digit last-digit)))
            overflow = true
            ok = false
          else
            value = (+ (* value (as u64 10)) digit)
            i = (+ i 1)
          end
        end
      end
      if (not ok)
        if overflow
          .err .overflow
        else
          .err .invalid
        end
      else if negative
        if (= value limit)
          .ok (- (as i64 -9223372036854775807) (as i64 1))
        else
          .ok (- 0 (as i64 value))
        end
      else
        .ok (as i64 value)
      end
    end
  end
end

--@ []u8 (result bool parse-error)
parse-bool bytes =
  if (= (len bytes) 0)
    .err .empty
  else if (= (len bytes) 4)
    if (and (and (= bytes[0] 't') (= bytes[1] 'r'))
            (and (= bytes[2] 'u') (= bytes[3] 'e')))
      .ok true
    else
      .err .invalid
    end
  else if (= (len bytes) 5)
    if (and (and (= bytes[0] 'f') (= bytes[1] 'a'))
            (and (and (= bytes[2] 'l') (= bytes[3] 's')) (= bytes[4] 'e')))
      .ok false
    else
      .err .invalid
    end
  else
    .err .invalid
  end
end

