value = import "json/value"

enum token-kind =
    eof
    lbrace
    rbrace
    lbracket
    rbracket
    colon
    comma
    text
    number
    true
    false
    null
end

type token =
    kind token-kind
    text []u8
    line i32
    column i32
end

type lexer =
    source []u8
    pos i32
    line i32
    column i32
    failed bool
    error value.parse-error
end

--@ []u8 lexer
lexer-new source =
    (new lexer source 0 1 1 false (value.parse-error .unexpected-token 0 0))
end

--@ lexer bool
at-end lex = (>= lex.pos (len lex.source)) end

--@ lexer u8
peek lex =
    if (at-end lex)
        0
    else
        (at lex.source lex.pos)
    end
end

--@ lexer void
advance lex =
    if (not (at-end lex))
        c := (at lex.source lex.pos)
        lex.pos = (+ lex.pos 1)
        if (= c '\n')
            lex.line = (+ lex.line 1)
            lex.column = 1
        else
            lex.column = (+ lex.column 1)
        end
    end
end

--@ lexer value.parse-error-kind i32 i32 void
fail lex kind line column =
    lex.failed = true
    lex.error = (value.parse-error kind line column)
end

--@ u8 bool
is-digit c = (and (>= c '0') (<= c '9')) end

--@ u8 bool
is-nonzero-digit c = (and (>= c '1') (<= c '9')) end

--@ u8 bool
is-hex c =
    (or (is-digit c)
        (and (>= c 'a') (<= c 'f'))
        (and (>= c 'A') (<= c 'F')))
end

--@ lexer void
skip-space lex =
    mut skipping := true
    while (and skipping (not (at-end lex)))
        c := (peek lex)
        if (or (= c ' ') (= c '\t') (= c '\n') (= c '\r'))
            (advance lex)
        else
            skipping = false
        end
    end
end

--@ lexer u8 void
expect-char lex expected =
    if (= (peek lex) expected)
        (advance lex)
    else
        (fail lex .unexpected-token lex.line lex.column)
    end
end

--@ lexer void
scan-digits lex =
    while (is-digit (peek lex))
        (advance lex)
    end
end

--@ lexer void
scan-hex4 lex =
    mut i := 0
    while (and (< i 4) (not lex.failed))
        if (is-hex (peek lex))
            (advance lex)
            i = (+ i 1)
        else
            (fail lex .invalid-escape lex.line lex.column)
        end
    end
end

// returns the bytes between the quotes; escapes stay intact
--@ lexer []u8
scan-string lex =
    (advance lex)                      // opening quote
    start := lex.pos
    mut result := (slice lex.source start 0)
    mut done := false
    while (and (not done) (not lex.failed) (not (at-end lex)))
        c := (peek lex)
        if (= c '"')
            stop := lex.pos
            (advance lex)
            result = (slice lex.source start (- stop start))
            done = true
        else if (= c '\\')
            (advance lex)
            if (at-end lex)
                (fail lex .unterminated-string lex.line lex.column)
            else
                e := (peek lex)
                if (or (= e '"') (= e '\\') (= e '/') (= e 'b')
                       (= e 'f') (= e 'n') (= e 'r') (= e 't'))
                    (advance lex)
                else if (= e 'u')
                    (advance lex)
                    (scan-hex4 lex)
                else
                    (fail lex .invalid-escape lex.line lex.column)
                end
            end
        else if (< c ' ')
            (fail lex .unexpected-token lex.line lex.column)
        else
            (advance lex)
        end
    end
    if (and (not done) (not lex.failed))
        (fail lex .unterminated-string lex.line lex.column)
    end
    result
end

// returns the raw number token; no conversion
--@ lexer []u8
scan-number lex =
    start := lex.pos
    if (= (peek lex) '-')
        (advance lex)
    end
    if (= (peek lex) '0')
        (advance lex)
    else if (is-nonzero-digit (peek lex))
        (scan-digits lex)
    else
        (fail lex .invalid-number lex.line lex.column)
    end
    if (and (not lex.failed) (= (peek lex) '.'))
        (advance lex)
        if (is-digit (peek lex))
            (scan-digits lex)
        else
            (fail lex .invalid-number lex.line lex.column)
        end
    end
    if (and (not lex.failed)
            (or (= (peek lex) 'e') (= (peek lex) 'E')))
        (advance lex)
        if (or (= (peek lex) '+') (= (peek lex) '-'))
            (advance lex)
        end
        if (is-digit (peek lex))
            (scan-digits lex)
        else
            (fail lex .invalid-number lex.line lex.column)
        end
    end
    (slice lex.source start (- lex.pos start))
end

--@ lexer token
next lex =
    (skip-space lex)
    line := lex.line
    column := lex.column
    if (at-end lex)
        (token .eof "" line column)
    else
        c := (peek lex)
        if (= c '"')
            (token .text (scan-string lex) line column)
        else if (or (= c '-') (is-digit c))
            (token .number (scan-number lex) line column)
        else if (= c '{')
            (advance lex)
            (token .lbrace "" line column)
        else if (= c '}')
            (advance lex)
            (token .rbrace "" line column)
        else if (= c '[')
            (advance lex)
            (token .lbracket "" line column)
        else if (= c ']')
            (advance lex)
            (token .rbracket "" line column)
        else if (= c ':')
            (advance lex)
            (token .colon "" line column)
        else if (= c ',')
            (advance lex)
            (token .comma "" line column)
        else if (= c 't')
            (advance lex)
            (expect-char lex 'r')
            (expect-char lex 'u')
            (expect-char lex 'e')
            (token .true "" line column)
        else if (= c 'f')
            (advance lex)
            (expect-char lex 'a')
            (expect-char lex 'l')
            (expect-char lex 's')
            (expect-char lex 'e')
            (token .false "" line column)
        else if (= c 'n')
            (advance lex)
            (expect-char lex 'u')
            (expect-char lex 'l')
            (expect-char lex 'l')
            (token .null "" line column)
        else
            (fail lex .unexpected-token line column)
            (token .eof "" line column)
        end
    end
end
