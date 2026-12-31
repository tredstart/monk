use std::collections::HashSet;

use crate::ast::*;
use crate::span::Span;

pub struct PreparedTests {
    pub program: Program,
    pub entry: String,
    pub tests: Vec<String>,
}

fn collect_names(program: &Program) -> HashSet<String> {
    let mut names = HashSet::new();
    for item in &program.items {
        match &item.kind {
            ItemKind::Import { alias, .. } => {
                names.insert(alias.clone());
            }
            ItemKind::Let { name, .. }
            | ItemKind::Fn { name, .. }
            | ItemKind::Extern { name, .. } => {
                names.insert(name.clone());
            }
            ItemKind::Type { head, .. }
            | ItemKind::Union { head, .. }
            | ItemKind::Enum { head, .. } => {
                names.insert(head.name.clone());
            }
            ItemKind::Test { .. } => {}
        }
    }
    names
}

fn unique_name(used: &mut HashSet<String>, prefix: &str, serial: &mut usize) -> String {
    loop {
        let name = format!("${prefix}_{}", *serial);
        *serial += 1;
        if used.insert(name.clone()) {
            return name;
        }
    }
}

fn escape_template(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn prepare_tests(program: &Program, entry_start: usize, entry_end: usize) -> Option<PreparedTests> {
    let has_tests = program.items.iter().any(|item| {
        matches!(item.kind, ItemKind::Test { .. })
            && item.span.start >= entry_start
            && item.span.start < entry_end
            && item.span.end <= entry_end
    });
    if !has_tests {
        return None;
    }

    let mut used = collect_names(program);
    let mut serial = 0usize;
    let mut cursor = program
        .items
        .iter()
        .map(|item| item.span.end)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let span = |cursor: &mut usize| {
        let start = *cursor;
        *cursor += 1;
        Span::new(start, *cursor, 1, 1)
    };

    let mut items = Vec::with_capacity(program.items.len() + 1);
    let mut tests: Vec<(String, String)> = Vec::new();
    for item in &program.items {
        let activate = matches!(item.kind, ItemKind::Test { .. })
            && item.span.start >= entry_start
            && item.span.start < entry_end
            && item.span.end <= entry_end;
        if !activate {
            items.push(item.clone());
            continue;
        }
        let ItemKind::Test { name, body } = item.kind.clone() else {
            unreachable!();
        };
        let fn_name = unique_name(&mut used, "monk_test", &mut serial);
        let annotations = vec![TypeExpr {
            kind: TypeExprKind::Name("void".to_string()),
            span: item.span,
        }];
        items.push(Item {
            annotations,
            module: item.module.clone(),
            kind: ItemKind::Fn {
                name: fn_name.clone(),
                params: Vec::new(),
                body,
            },
            span: item.span,
        });
        tests.push((fn_name, name));
    }

    let runner_name = unique_name(&mut used, "monk_test_runner", &mut serial);
    let mut stmts = Vec::new();
    for (fn_name, test_name) in &tests {
        let fn_callee = Expr {
            kind: ExprKind::Name(fn_name.clone()),
            span: span(&mut cursor),
        };
        let call = Expr {
            kind: ExprKind::Call {
                callee: Box::new(fn_callee),
                args: Vec::new(),
            },
            span: span(&mut cursor),
        };
        stmts.push(Stmt {
            annotations: Vec::new(),
            kind: StmtKind::Expr(call),
            span: span(&mut cursor),
        });

        let message = format!("test \"{test_name}\" ... ok");
        let message = escape_template(&message);
        let print_callee = Expr {
            kind: ExprKind::Name("println".to_string()),
            span: span(&mut cursor),
        };
        let print_arg = Expr {
            kind: ExprKind::Str(message),
            span: span(&mut cursor),
        };
        let print = Expr {
            kind: ExprKind::Call {
                callee: Box::new(print_callee),
                args: vec![print_arg],
            },
            span: span(&mut cursor),
        };
        stmts.push(Stmt {
            annotations: Vec::new(),
            kind: StmtKind::Expr(print),
            span: span(&mut cursor),
        });
    }
    let runner_span = span(&mut cursor);
    let annotation_span = span(&mut cursor);
    let body_span = span(&mut cursor);
    items.push(Item {
        annotations: vec![TypeExpr {
            kind: TypeExprKind::Name("void".to_string()),
            span: annotation_span,
        }],
        module: Some("$entry".to_string()),
        kind: ItemKind::Fn {
            name: runner_name.clone(),
            params: Vec::new(),
            body: Block {
                stmts,
                span: body_span,
            },
        },
        span: runner_span,
    });

    Some(PreparedTests {
        program: Program { items },
        entry: runner_name,
        tests: tests.into_iter().map(|(_, name)| name).collect(),
    })
}
