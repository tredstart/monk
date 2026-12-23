value = import "json/value"
io = import "io"

indent-width = 2

--@ value.json-value io.writer void
emit root out =
    (emit-value root out 0)
end

--@ value.json-value io.writer i32 void
emit-value value out depth =
    match value
    .null
        (io.write out "null")
    .boolean b
        if b
            (io.write out "true")
        else
            (io.write out "false")
        end
    .number n
        (io.write out n)
    .text s
        (emit-text out s)
    .array items
        (emit-array items out depth)
    .object members
        (emit-object members out depth)
    end
end

--@ []value.json-value io.writer i32 void
emit-array items out depth =
    if (= (len items) 0)
        (io.write out "[]")
    else
        (io.write out "[\n")
        mut i := 0
        while (< i (len items))
            (emit-indent out (+ depth 1))
            (emit-value (at items i) out (+ depth 1))
            if (< i (- (len items) 1))
                (io.write out ",\n")
            else
                (io.write out "\n")
            end
            i = (+ i 1)
        end
        (emit-indent out depth)
        (io.write out "]")
    end
end

--@ []value.member io.writer i32 void
emit-object members out depth =
    if (= (len members) 0)
        (io.write out "{}")
    else
        (io.write out "{\n")
        mut i := 0
        while (< i (len members))
            member := (at members i)
            (emit-indent out (+ depth 1))
            (emit-text out member.key)
            (io.write out ": ")
            (emit-value member.value out (+ depth 1))
            if (< i (- (len members) 1))
                (io.write out ",\n")
            else
                (io.write out "\n")
            end
            i = (+ i 1)
        end
        (emit-indent out depth)
        (io.write out "}")
    end
end

--@ io.writer []u8 void
emit-text out bytes =
    (io.write-byte out '"')
    (io.write out bytes)
    (io.write-byte out '"')
end

--@ io.writer i32 void
emit-indent out depth =
    mut i := 0
    while (< i (* depth indent-width))
        (io.write-byte out ' ')
        i = (+ i 1)
    end
end
