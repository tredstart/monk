use monk::{
    Expr, ExprKind, ItemKind, PatternKind, StmtKind, TypeBody, TypeExpr, TypeExprKind, parse,
};

fn item<'a>(program: &'a monk::Program, name: &str) -> &'a ItemKind {
    program
        .items
        .iter()
        .map(|item| &item.kind)
        .find(|kind| match kind {
            ItemKind::Let { name: item, .. }
            | ItemKind::Fn { name: item, .. }
            | ItemKind::Type {
                head: monk::TypeHead { name: item, .. },
                ..
            }
            | ItemKind::Union {
                head: monk::TypeHead { name: item, .. },
                ..
            }
            | ItemKind::Enum {
                head: monk::TypeHead { name: item, .. },
                ..
            } => item == name,
            ItemKind::Import { .. } | ItemKind::Extern { .. } | ItemKind::Test { .. } => false,
        })
        .unwrap()
}

#[test]
fn parses_tour() {
    let program = parse(include_str!("fixtures/tour.mk")).unwrap();
    assert_eq!(program.items.len(), 105);
    assert!(matches!(item(&program, "app-name"), ItemKind::Let { .. }));
    assert!(matches!(item(&program, "answer"), ItemKind::Fn { .. }));
    assert!(matches!(item(&program, "shape"), ItemKind::Union { .. }));
    assert!(matches!(item(&program, "color"), ItemKind::Enum { .. }));
    assert!(matches!(item(&program, "point"), ItemKind::Type { .. }));
}

#[test]
fn parses_json_examples() {
    for source in [
        include_str!("fixtures/json/value.mk"),
        include_str!("fixtures/json/lexer.mk"),
        include_str!("fixtures/json/parse.mk"),
        include_str!("fixtures/json/emit.mk"),
        include_str!("fixtures/text.mk"),
    ] {
        parse(source).unwrap();
    }
}

#[test]
fn union_variants_may_omit_payloads() {
    let program = parse(include_str!("fixtures/json/value.mk")).unwrap();
    let ItemKind::Union { variants, .. } = item(&program, "json-value") else {
        panic!("json-value should be a union");
    };
    assert!(
        variants
            .iter()
            .any(|variant| variant.name == "null" && variant.payload.is_none())
    );
    assert!(
        variants
            .iter()
            .any(|variant| variant.name == "boolean" && variant.payload.is_some())
    );
}

#[test]
fn immutable_top_level_values_are_lets() {
    let program = parse("answer = 42\nmain = answer end\n").unwrap();
    assert!(matches!(
        program.items[0].kind,
        ItemKind::Let { ref name, .. } if name == "answer"
    ));
    assert!(matches!(
        program.items[1].kind,
        ItemKind::Fn { ref name, .. } if name == "main"
    ));
}

#[test]
fn else_if_is_one_chain() {
    let program = parse(
        "f x =\n    if (> x 0)\n        x\n    else if (= x 0)\n        1\n    else\n        2\n    end\nend\n",
    )
    .unwrap();
    let ItemKind::Fn { body, .. } = &program.items[0].kind else {
        panic!("f should be a function");
    };
    let StmtKind::Expr(expr) = &body.stmts[0].kind else {
        panic!("if should be an expression");
    };
    let ExprKind::If {
        branches,
        otherwise,
    } = &expr.kind
    else {
        panic!("expected if");
    };
    assert_eq!(branches.len(), 2);
    assert!(otherwise.is_some());
}

#[test]
fn nested_match_patterns_and_slices() {
    let program = parse(
        "f tok s =\n    match tok\n    .punct .lbrace\n        s[1:3]\n    .word\n        s[0]\n    end\nend\n",
    )
    .unwrap();
    let ItemKind::Fn { body, .. } = &program.items[0].kind else {
        panic!("f should be a function");
    };
    let StmtKind::Expr(expr) = &body.stmts[0].kind else {
        panic!("match should be an expression");
    };
    let ExprKind::Match { arms, .. } = &expr.kind else {
        panic!("expected match");
    };
    let PatternKind::Variant { name, fields } = &arms[0].pattern.kind else {
        panic!("expected variant pattern");
    };
    assert_eq!(name, "punct");
    assert!(matches!(
        &fields[0].kind,
        PatternKind::Variant { name, .. } if name == "lbrace"
    ));
    let StmtKind::Expr(slice) = &arms[0].body.stmts[0].kind else {
        panic!("expected slice expression");
    };
    assert!(matches!(slice.kind, ExprKind::Slice { .. }));
}

#[test]
fn closures_and_or_fail() {
    let program =
        parse("f x =\n    scale := (fn y = (* y x) end)\n    (scale x) or fail\nend\n").unwrap();
    let ItemKind::Fn { body, .. } = &program.items[0].kind else {
        panic!("f should be a function");
    };
    let StmtKind::Let { value, .. } = &body.stmts[0].kind else {
        panic!("scale should be a binding");
    };
    assert!(matches!(value.kind, ExprKind::Fn { .. }));
    let StmtKind::Expr(expr) = &body.stmts[1].kind else {
        panic!("or should be an expression");
    };
    assert!(matches!(expr.kind, ExprKind::Or { .. }));
}

#[test]
fn types_slices_and_function_types() {
    let program = parse(
        "type (owning map k v) =\n    keys []k\n    values []v\nend\n\ntype handler =\n    fn (pair i32 i32) void\nend\n",
    )
    .unwrap();
    let ItemKind::Type { head, body } = &program.items[0].kind else {
        panic!("map should be a type");
    };
    assert!(head.owning);
    assert_eq!(head.params, ["k", "v"]);
    let TypeBody::Fields(fields) = body else {
        panic!("map should have fields");
    };
    assert!(matches!(fields[0].ty.kind, TypeExprKind::Slice(_)));
    let ItemKind::Type { body, .. } = &program.items[1].kind else {
        panic!("handler should be a type");
    };
    assert!(matches!(body, TypeBody::Fn { .. }));
}

#[test]
fn mutable_bindings_and_assignments() {
    let program = parse("f =\n    mut i := 0\n    i = (+ i 1)\nend\n").unwrap();
    let ItemKind::Fn { body, .. } = &program.items[0].kind else {
        panic!("f should be a function");
    };
    assert!(matches!(
        &body.stmts[0].kind,
        StmtKind::Let { mutable: true, .. }
    ));
    assert!(matches!(&body.stmts[1].kind, StmtKind::Assign { .. }));
}

#[test]
fn region_subregion_and_using_blocks() {
    let program = parse(
        "f =\n    region local\n        x := 1\n    end\n    subregion scratch\n        y := 2\n    end\n    using p\n        z := 3\n    end\nend\n",
    )
    .unwrap();
    let ItemKind::Fn { body, .. } = &program.items[0].kind else {
        panic!("f should be a function");
    };
    let kinds: Vec<_> = body
        .stmts
        .iter()
        .map(|stmt| match &stmt.kind {
            StmtKind::Expr(expr) => &expr.kind,
            _ => panic!("expected expression statement"),
        })
        .collect();
    assert!(matches!(kinds[0], ExprKind::Region { name: Some(name), .. } if name == "local"));
    assert!(matches!(kinds[1], ExprKind::Subregion { name: Some(name), .. } if name == "scratch"));
    assert!(matches!(kinds[2], ExprKind::Using { .. }));
}

#[test]
fn variants_work_bare_and_in_parens() {
    let program = parse("f =\n    .some 1\nend\ng =\n    (.none)\nend\n").unwrap();
    let ItemKind::Fn { body, .. } = &program.items[0].kind else {
        panic!("f should be a function");
    };
    let StmtKind::Expr(expr) = &body.stmts[0].kind else {
        panic!("variant should be an expression");
    };
    let ExprKind::Variant { name, payload } = &expr.kind else {
        panic!("expected variant");
    };
    assert_eq!(name, "some");
    assert_eq!(payload.len(), 1);

    let ItemKind::Fn { body, .. } = &program.items[1].kind else {
        panic!("g should be a function");
    };
    let StmtKind::Expr(expr) = &body.stmts[0].kind else {
        panic!("variant should be an expression");
    };
    assert!(matches!(
        &expr.kind,
        ExprKind::Variant { name, payload } if name == "none" && payload.is_empty()
    ));
}

#[test]
fn binding_statements_take_annotations() {
    let program =
        parse("f =\n    --@ i32\n    x := 1\n    --@ []u8\n    mut bytes := \"hi\"\n    x\nend\n")
            .unwrap();
    let ItemKind::Fn { body, .. } = &program.items[0].kind else {
        panic!("f should be a function");
    };
    assert_eq!(body.stmts.len(), 3);
    assert!(matches!(
        &body.stmts[0].annotations[..],
        [TypeExpr {
            kind: TypeExprKind::Name(name),
            ..
        }] if name == "i32"
    ));
    assert!(matches!(
        &body.stmts[0].kind,
        StmtKind::Let { mutable: false, .. }
    ));
    assert!(matches!(
        &body.stmts[1].annotations[..],
        [TypeExpr {
            kind: TypeExprKind::Slice(_),
            ..
        }]
    ));
    assert!(matches!(
        &body.stmts[1].kind,
        StmtKind::Let { mutable: true, .. }
    ));
    assert!(body.stmts[2].annotations.is_empty());
}

#[test]
fn named_fields_and_equals_bindings() {
    let program = parse(
        "f age name =\n    s = (new student (.name name .age age))\n    mut x = 1\n    s\nend\n",
    )
    .unwrap();
    let ItemKind::Fn { body, .. } = &program.items[0].kind else {
        panic!("f should be a function");
    };
    let StmtKind::Assign { target, value } = &body.stmts[0].kind else {
        panic!("s = ... should be an assignment");
    };
    assert!(matches!(&target.kind, ExprKind::Name(name) if name == "s"));
    let ExprKind::Call { args, .. } = &value.kind else {
        panic!("new should be a call");
    };
    let ExprKind::NamedFields(fields) = &args[1].kind else {
        panic!("named initializer should parse after the first new argument");
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].0, "name");
    assert!(matches!(&fields[0].1.kind, ExprKind::Name(name) if name == "name"));
    assert_eq!(fields[1].0, "age");
    assert!(matches!(&fields[1].1.kind, ExprKind::Name(name) if name == "age"));
    assert!(matches!(
        &body.stmts[1].kind,
        StmtKind::Let {
            name,
            mutable: true,
            ..
        } if name == "x"
    ));
    assert!(matches!(
        &body.stmts[2].kind,
        StmtKind::Expr(Expr {
            kind: ExprKind::Name(name),
            ..
        }) if name == "s"
    ));
}

#[test]
fn slice_types_and_lists_in_expressions() {
    let program = parse(
        "f =\n    a := (new []u8)\n    b := (new [][]u8 2)\n    c := (new []i32 [1 2 3])\n    d := [1 2]\nend\n",
    )
    .unwrap();
    let ItemKind::Fn { body, .. } = &program.items[0].kind else {
        panic!("f should be a function");
    };
    let StmtKind::Let { value: a, .. } = &body.stmts[0].kind else {
        panic!("a should be a binding");
    };
    let ExprKind::Call { args, .. } = &a.kind else {
        panic!("a should be a call");
    };
    assert!(matches!(
        &args[0].kind,
        ExprKind::Type(TypeExpr {
            kind: TypeExprKind::Slice(inner),
            ..
        }) if matches!(&inner.kind, TypeExprKind::Name(name) if name == "u8")
    ));

    let StmtKind::Let { value: b, .. } = &body.stmts[1].kind else {
        panic!("b should be a binding");
    };
    let ExprKind::Call { args, .. } = &b.kind else {
        panic!("b should be a call");
    };
    assert_eq!(args.len(), 2);
    assert!(matches!(
        &args[0].kind,
        ExprKind::Type(TypeExpr {
            kind: TypeExprKind::Slice(outer),
            ..
        }) if matches!(
            &outer.kind,
            TypeExprKind::Slice(inner)
                if matches!(&inner.kind, TypeExprKind::Name(name) if name == "u8")
        )
    ));

    let StmtKind::Let { value: c, .. } = &body.stmts[2].kind else {
        panic!("c should be a binding");
    };
    let ExprKind::Call { args, .. } = &c.kind else {
        panic!("c should be a call");
    };
    assert!(matches!(
        &args[1].kind,
        ExprKind::List(values) if values.len() == 3
    ));

    let StmtKind::Let { value: d, .. } = &body.stmts[3].kind else {
        panic!("d should be a binding");
    };
    assert!(matches!(
        &d.kind,
        ExprKind::List(values) if values.len() == 2
    ));
}

#[test]
fn parses_growable_slice_types() {
    let program = parse(
        "f =\n    --@ [..]i32\n    mut xs := (new [..][..]u8 0)\n    xs\nend\n",
    )
    .unwrap();
    let ItemKind::Fn { body, .. } = &program.items[0].kind else {
        panic!("f should be a function");
    };
    assert!(matches!(
        &body.stmts[0].annotations[..],
        [TypeExpr {
            kind: TypeExprKind::Growable(inner),
            ..
        }] if matches!(&inner.kind, TypeExprKind::Name(name) if name == "i32")
    ));
    let StmtKind::Let { value, .. } = &body.stmts[0].kind else {
        panic!("xs should be a binding");
    };
    let ExprKind::Call { args, .. } = &value.kind else {
        panic!("xs should be a call");
    };
    assert!(matches!(
        &args[0].kind,
        ExprKind::Type(TypeExpr {
            kind: TypeExprKind::Growable(outer),
            ..
        }) if matches!(
            &outer.kind,
            TypeExprKind::Growable(inner)
                if matches!(&inner.kind, TypeExprKind::Name(name) if name == "u8")
        )
    ));
}

#[test]
fn rejects_malformed_slice_and_list_syntax() {
    assert!(parse("f =\n    x := (new []u8 [])\nend\n").is_err());
    assert!(parse("f =\n    x := [1, 2]\nend\n").is_err());
    assert!(parse("f =\n    x := [1 2,]\nend\n").is_err());
}

#[test]
fn missing_end_reports_a_parse_error() {
    let error = parse("f =\n    1\n").unwrap_err();
    assert_eq!(error.span.line, 3);
}


#[test]
fn parses_extern_declarations_and_null() {
    let program = parse(
        "--@ ptr i32\nextern c-puts s = \"puts\"\n\nf =\n    p := null\n    (c-puts p)\nend\n",
    )
    .unwrap();
    let ItemKind::Extern {
        name,
        symbol,
        params,
    } = &program.items[0].kind
    else {
        panic!("expected extern");
    };
    assert_eq!(name, "c-puts");
    assert_eq!(symbol, "puts");
    assert_eq!(params.len(), 1);
    assert_eq!(params[0].name, "s");
    let ItemKind::Fn { body, .. } = &program.items[1].kind else {
        panic!("expected function");
    };
    let StmtKind::Let { value, .. } = &body.stmts[0].kind else {
        panic!("expected binding");
    };
    assert!(matches!(value.kind, ExprKind::Null));
    let StmtKind::Expr(expr) = &body.stmts[1].kind else {
        panic!("expected call");
    };
    let ExprKind::Call { callee, .. } = &expr.kind else {
        panic!("expected call");
    };
    assert!(matches!(&callee.kind, ExprKind::Name(name) if name == "c-puts"));
}

#[test]
fn parses_fixed_array_types() {
    let program = parse(
        "--@ [4]i32\nnums = [1 2 3 4]\n\nf =\n    (new [2][]u8 [\"a\" \"b\"])\nend\n",
    )
    .unwrap();
    let ItemKind::Let { .. } = &program.items[0].kind else {
        panic!("nums should be a top-level value");
    };
    assert!(matches!(
        &program.items[0].annotations[..],
        [TypeExpr {
            kind: TypeExprKind::Fixed { len: 4, elem },
            ..
        }] if matches!(&elem.kind, TypeExprKind::Name(name) if name == "i32")
    ));
    let ItemKind::Fn { body, .. } = &program.items[1].kind else {
        panic!("f should be a function");
    };
    let StmtKind::Expr(expr) = &body.stmts[0].kind else {
        panic!("expected call expression");
    };
    let ExprKind::Call { args, .. } = &expr.kind else {
        panic!("expected new call");
    };
    assert!(matches!(
        &args[0].kind,
        ExprKind::Type(TypeExpr {
            kind: TypeExprKind::Fixed { len: 2, elem },
            ..
        }) if matches!(&elem.kind, TypeExprKind::Slice(inner)
            if matches!(&inner.kind, TypeExprKind::Name(name) if name == "u8"))
    ));
}

#[test]
fn rejects_non_positive_fixed_array_lengths() {
    for src in [
        "--@ [0]i32\nnums = 0\n",
        "--@ [-2]i32\nnums = 0\n",
        "f =\n    (new [0]i32)\nend\n",
    ] {
        let error = parse(src).unwrap_err();
        assert!(
            error.message.contains("fixed array length must be greater than zero"),
            "unexpected error: {}",
            error.message
        );
    }
}

#[test]
fn parses_test_blocks() {
    let program = parse(
        r#"
test "one line" = (assert true "ok") end

test "block" =
  x := 1
  (assert (= x 1) "x")
end

// a definition may still be named test
test = 1
"#,
    )
    .unwrap();
    let tests: Vec<_> = program
        .items
        .iter()
        .filter_map(|item| match &item.kind {
            ItemKind::Test { name, body } => Some((name.as_str(), body.stmts.len())),
            _ => None,
        })
        .collect();
    assert_eq!(tests, vec![("one line", 1), ("block", 2)]);
    assert!(matches!(item(&program, "test"), ItemKind::Let { .. }));
}
