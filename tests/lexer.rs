use monk::TokenKind;
use monk::lex;

fn kinds(source: &str) -> Vec<TokenKind> {
    lex(source)
        .unwrap()
        .into_iter()
        .map(|token| token.kind)
        .filter(|kind| !matches!(kind, TokenKind::Eof))
        .collect()
}

#[test]
fn symbols_are_lispy() {
    let tokens = kinds("Foo? <= not= new/mut kebab-name +");
    assert_eq!(
        tokens,
        vec![
            TokenKind::Ident("Foo?".to_string()),
            TokenKind::Ident("<=".to_string()),
            TokenKind::Ident("not=".to_string()),
            TokenKind::Ident("new/mut".to_string()),
            TokenKind::Ident("kebab-name".to_string()),
            TokenKind::Ident("+".to_string()),
        ]
    );
}

#[test]
fn comments_and_annotations() {
    let tokens = kinds("// a comment\n--@ []u8\nx");
    assert_eq!(
        tokens,
        vec![
            TokenKind::Annotation,
            TokenKind::LBracket,
            TokenKind::RBracket,
            TokenKind::Ident("u8".to_string()),
            TokenKind::Ident("x".to_string()),
        ]
    );
}

#[test]
fn literals() {
    let tokens = kinds(r#""monk\n" 'm' '\n' -1 .5 1.5e2 true"#);
    assert_eq!(
        tokens,
        vec![
            TokenKind::Str("monk\n".to_string()),
            TokenKind::Char('m'),
            TokenKind::Char('\n'),
            TokenKind::Int(-1),
            TokenKind::Float(0.5),
            TokenKind::Float(150.0),
            TokenKind::Ident("true".to_string()),
        ]
    );
}

#[test]
fn number_stops_before_field_dot() {
    let tokens = kinds("1.foo");
    assert_eq!(
        tokens,
        vec![
            TokenKind::Int(1),
            TokenKind::Dot,
            TokenKind::Ident("foo".to_string()),
        ]
    );
}

#[test]
fn unterminated_string_reports_position() {
    let error = lex("\"oops").unwrap_err();
    assert_eq!(error.span.line, 1);
    assert_eq!(error.span.column, 1);
}
