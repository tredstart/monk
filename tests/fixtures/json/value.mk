// Types may refer to each other within a module.

type member =
    key []u8
    value json-value
end

union json-value =
    null
    boolean bool
    number []u8      // raw token text; formatter preserves it
    text []u8        // raw bytes between quotes; escapes preserved
    array []json-value
    object []member
end

type (owning document) =
    root json-value
end

enum parse-error-kind =
    unexpected-token
    unexpected-eof
    trailing-garbage
    depth-limit
    invalid-number
    invalid-escape
    unterminated-string
end

type parse-error =
    kind parse-error-kind
    line i32
    column i32
end

union parse-result =
    ok document
    err parse-error
end

--@ parse-error-kind []u8
error-message kind =
    match kind
    .unexpected-token
        "unexpected token"
    .unexpected-eof
        "unexpected end of input"
    .trailing-garbage
        "trailing garbage"
    .depth-limit
        "nesting too deep"
    .invalid-number
        "invalid number"
    .invalid-escape
        "invalid escape"
    .unterminated-string
        "unterminated string"
    end
end
