value = import "json/value"
lexer = import "json/lexer"

max-depth = 256
initial-capacity = 8

type parser =
    lex lexer.lexer
    tok lexer.token
    failed bool
    error value.parse-error
end

type value-list =
    items []value.json-value
    len i32
    capacity i32
end

type member-list =
    items []value.member
    len i32
    capacity i32
end

--@ value-list
value-list-new =
    (new value-list
         (new []value.json-value initial-capacity)
         0
         initial-capacity)
end

--@ member-list
member-list-new =
    (new member-list
         (new []value.member initial-capacity)
         0
         initial-capacity)
end

--@ value-list value.json-value void
value-list-push list item =
    if (= list.len list.capacity)
        capacity := (* list.capacity 2)
        items := (new []value.json-value capacity)
        (copy-array items list.items list.len)
        list.items = items
        list.capacity = capacity
    end
    (set-at list.items list.len item)
    list.len = (+ list.len 1)
end

--@ member-list value.member void
member-list-push list item =
    if (= list.len list.capacity)
        capacity := (* list.capacity 2)
        items := (new []value.member capacity)
        (copy-array items list.items list.len)
        list.items = items
        list.capacity = capacity
    end
    (set-at list.items list.len item)
    list.len = (+ list.len 1)
end

--@ value-list []value.json-value
value-list-finish list = (slice list.items 0 list.len) end

--@ member-list []value.member
member-list-finish list = (slice list.items 0 list.len) end

--@ []u8 []u8
copy-token-text text =
    dst := (new []u8 (len text))
    (copy-bytes dst text (len text))
    dst
end

--@ lexer.lexer parser
parser-new lex =
    p := (new parser
              lex
              (lexer.next lex)
              false
              (value.parse-error .unexpected-token 0 0))
    if lex.failed
        p.failed = true
        p.error = lex.error
    end
    p
end

--@ parser void
advance p =
    p.tok = (lexer.next p.lex)
    if p.lex.failed
        p.failed = true
        p.error = p.lex.error
    end
end

--@ parser value.parse-error-kind void
fail p kind =
    p.failed = true
    p.error = (value.parse-error kind p.tok.line p.tok.column)
end

--@ parser lexer.token-kind void
expect p kind =
    if (not p.failed)
        if (= p.tok.kind kind)
            (advance p)
        else
            (fail p .unexpected-token)
        end
    end
end

--@ parser i32 value.json-value
parse-value p depth =
    if p.failed
        .null
    else if (> depth max-depth)
        (fail p .depth-limit)
        .null
    else if (= p.tok.kind .null)
        (advance p)
        .null
    else if (= p.tok.kind .true)
        (advance p)
        .boolean true
    else if (= p.tok.kind .false)
        (advance p)
        .boolean false
    else if (= p.tok.kind .text)
        text := (copy-token-text p.tok.text)
        (advance p)
        .text text
    else if (= p.tok.kind .number)
        text := (copy-token-text p.tok.text)
        (advance p)
        .number text
    else if (= p.tok.kind .lbracket)
        (parse-array p depth)
    else if (= p.tok.kind .lbrace)
        (parse-object p depth)
    else if (= p.tok.kind .eof)
        (fail p .unexpected-eof)
        .null
    else
        (fail p .unexpected-token)
        .null
    end
end

--@ parser i32 value.json-value
parse-array p depth =
    (expect p .lbracket)
    if p.failed
        .null
    else
        list := (value-list-new)
        if (= p.tok.kind .rbracket)
            (advance p)
            .array (value-list-finish list)
        else
            while (and (not p.failed) (not= p.tok.kind .rbracket))
                item := (parse-value p (+ depth 1))
                if (not p.failed)
                    (value-list-push list item)
                    if (= p.tok.kind .comma)
                        (advance p)
                        if (= p.tok.kind .rbracket)
                            (fail p .unexpected-token)
                        end
                    else if (not= p.tok.kind .rbracket)
                        (fail p .unexpected-token)
                    end
                end
            end
            if (not p.failed)
                (expect p .rbracket)
            end
            .array (value-list-finish list)
        end
    end
end

--@ parser i32 value.json-value
parse-object p depth =
    (expect p .lbrace)
    if p.failed
        .null
    else
        list := (member-list-new)
        if (= p.tok.kind .rbrace)
            (advance p)
            .object (member-list-finish list)
        else
            while (and (not p.failed) (not= p.tok.kind .rbrace))
                if (not= p.tok.kind .text)
                    (fail p .unexpected-token)
                else
                    key := (copy-token-text p.tok.text)
                    (advance p)
                    (expect p .colon)
                    if (not p.failed)
                        item := (parse-value p (+ depth 1))
                        if (not p.failed)
                            (member-list-push list (value.member key item))
                            if (= p.tok.kind .comma)
                                (advance p)
                                if (= p.tok.kind .rbrace)
                                    (fail p .unexpected-token)
                                end
                            else if (not= p.tok.kind .rbrace)
                                (fail p .unexpected-token)
                            end
                        end
                    end
                end
            end
            if (not p.failed)
                (expect p .rbrace)
            end
            .object (member-list-finish list)
        end
    end
end

--@ []u8 value.parse-result
parse source =
    doc := (new value.document .null)
    lex := (lexer.lexer-new source)
    p := (parser-new lex)
    using doc
        root := (parse-value p 0)
        if (and (not p.failed) (not= p.tok.kind .eof))
            (fail p .trailing-garbage)
        end
        if p.failed
            (invalidate doc)
            .err p.error
        else
            doc.root = root
            .ok doc
        end
    end
end
