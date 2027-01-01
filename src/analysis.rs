use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::check::{
    Checked, ExternDef, FnSig, ParamTy, Ty, TypeDef, TypeShape, ValueDef, check_all,
};
use crate::lexer::{Token, TokenKind, lex};
use crate::loader::{Loaded, LoadedFile, load_file_with_sources};
use crate::parser::parse;
use crate::span::{Error, Span};

pub struct Diagnostic {
    pub warning: bool,
    pub path: String,
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
    pub message: String,
}

pub struct Location {
    pub path: String,
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
}

pub struct Symbol {
    pub line: usize,
    pub col: usize,
    pub kind: &'static str,
    pub name: String,
}

struct Target {
    file: usize,
    name_span: Span,
}

struct Binding {
    name: String,
    decl: Span,
    scope_start: usize,
    scope_end: usize,
    ty: Option<String>,
}

struct Analysis {
    path: PathBuf,
    loaded: Loaded,
    entry: usize,
    errors: Vec<Error>,
    raw: Option<Program>,
    checked: Option<Checked>,
    tokens: Vec<Token>,
    resolved: HashMap<Span, String>,
    value_targets: HashMap<String, Target>,
    type_targets: HashMap<String, Target>,
    extern_targets: HashMap<String, Target>,
}

pub fn check(path: &Path, source: Option<String>) -> Vec<Diagnostic> {
    let analysis = analyze(path, source);
    let mut out = Vec::new();
    let warnings = analysis.checked.iter().flat_map(|info| &info.warnings);
    for (error, warning) in analysis.errors.iter().map(|e| (e, false))
        .chain(warnings.map(|w| (w, true)))
    {
        let Some((file_index, local)) = locate_error(&analysis.loaded.files, error.span) else {
            out.push(Diagnostic {
                warning,
                path: analysis.path.display().to_string(),
                line: 1,
                col: 1,
                end_line: 1,
                end_col: 1,
                message: clean_message(&error.message),
            });
            continue;
        };
        let file = &analysis.loaded.files[file_index];
        let (line, col) = line_col_from_offset(&file.source, local.start);
        let (end_line, end_col) = line_col_from_offset(&file.source, local.end);
        out.push(Diagnostic {
            warning,
            path: file.path.to_string_lossy().into_owned(),
            line,
            col,
            end_line,
            end_col,
            message: clean_message(&error.message),
        });
    }
    out.sort_by(|a, b| {
        (&a.path, a.line, a.col, &a.message).cmp(&(&b.path, b.line, b.col, &b.message))
    });
    out.dedup_by(|a, b| {
        a.path == b.path
            && a.line == b.line
            && a.col == b.col
            && a.end_line == b.end_line
            && a.end_col == b.end_col
            && a.message == b.message
    });
    out
}

pub fn hover(path: &Path, source: Option<String>, line: usize, col: usize) -> Option<String> {
    let analysis = analyze(path, source);
    let checked = analysis.checked.as_ref()?;
    let raw = analysis.raw.as_ref()?;
    let entry_file = analysis.loaded.files.get(analysis.entry)?;
    let offset = offset_from_line_col(&entry_file.source, line, col);
    let bindings = collect_bindings(raw, checked, &analysis.tokens);
    if let Some(binding) = bindings.iter().find(|b| contains(b.decl, offset)) {
        return Some(wrap_code(&format_binding(binding)));
    }
    for item in &raw.items {
        if !contains(item.span, offset) {
            continue;
        }
        if let Some(text) = hover_item(item, offset, &analysis, checked) {
            return Some(wrap_code(&text));
        }
    }
    if let Some(expr) = smallest_expr(&raw.items, offset) {
        if let Some(text) = hover_expr(expr, offset, &analysis, checked, &bindings) {
            return Some(wrap_code(&text));
        }
    }
    if let Some(ty) = smallest_type(&raw.items, offset) {
        if let Some(text) = hover_type(ty, &analysis, checked) {
            return Some(wrap_code(&text));
        }
    }
    None
}

pub fn definition(
    path: &Path,
    source: Option<String>,
    line: usize,
    col: usize,
) -> Option<Location> {
    let analysis = analyze(path, source);
    let checked = analysis.checked.as_ref()?;
    let raw = analysis.raw.as_ref()?;
    let entry_file = analysis.loaded.files.get(analysis.entry)?;
    let offset = offset_from_line_col(&entry_file.source, line, col);
    let bindings = collect_bindings(raw, checked, &analysis.tokens);
    if let Some(binding) = bindings.iter().find(|b| contains(b.decl, offset)) {
        return Some(location_from_span(entry_file, binding.decl));
    }
    for item in &raw.items {
        if !contains(item.span, offset) {
            continue;
        }
        let Some((_, name)) = raw_item_kind_name(item) else {
            continue;
        };
        let name_span = name_span_in(&analysis.tokens, item.span, name);
        if contains(name_span, offset) {
            return Some(location_from_span(entry_file, name_span));
        }
    }
    if let Some(expr) = smallest_expr(&raw.items, offset) {
        if let Some(location) = definition_expr(
            expr,
            offset,
            &analysis,
            checked,
            &bindings,
            entry_file,
        ) {
            return Some(location);
        }
    }
    if let Some(ty) = smallest_type(&raw.items, offset) {
        if let Some(location) = definition_type(ty, &analysis) {
            return Some(location);
        }
    }
    None
}

pub fn symbols(path: &Path, source: Option<String>) -> Vec<Symbol> {
    let analysis = analyze(path, source);
    let Some(raw) = &analysis.raw else {
        return Vec::new();
    };
    let Some(entry_file) = analysis.loaded.files.get(analysis.entry) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in &raw.items {
        let Some((kind, name)) = raw_item_kind_name(item) else {
            continue;
        };
        let span = name_span_in(&analysis.tokens, item.span, name);
        let (line, col) = line_col_from_offset(&entry_file.source, span.start);
        out.push(Symbol {
            line,
            col,
            kind,
            name: name.to_string(),
        });
    }
    out
}

fn analyze(path: &Path, source: Option<String>) -> Analysis {
    let mut loaded = load_file_with_sources(path, source, &HashMap::new());
    let entry = loaded.files.iter().position(|file| file.entry).unwrap_or(0);
    let load_ok = loaded.errors.is_empty();
    let raw = loaded.files.get(entry).and_then(|file| parse(&file.source).ok());
    let tokens = loaded
        .files
        .get(entry)
        .and_then(|file| lex(&file.source).ok())
        .unwrap_or_default();
    let mut checked = None;
    let errors = if load_ok {
        let (check_errors, info) = check_all(&loaded.program);
        checked = Some(info);
        check_errors
    } else {
        std::mem::take(&mut loaded.errors)
    };
    let mut analysis = Analysis {
        path: path.to_path_buf(),
        resolved: HashMap::new(),
        value_targets: HashMap::new(),
        type_targets: HashMap::new(),
        extern_targets: HashMap::new(),
        loaded,
        entry,
        errors,
        raw,
        checked,
        tokens,
    };
    if load_ok {
        build_targets(&mut analysis);
        if let Some(entry_file) = analysis.loaded.files.get(analysis.entry).cloned() {
            collect_resolved(&analysis.loaded.program, &entry_file, &mut analysis.resolved);
        }
    }
    analysis
}

fn build_targets(analysis: &mut Analysis) {
    let file_tokens: Vec<Vec<Token>> = analysis
        .loaded
        .files
        .iter()
        .map(|file| lex(&file.source).unwrap_or_default())
        .collect();
    let items = analysis.loaded.program.items.clone();
    for item in &items {
        let Some(file_index) = find_file(&analysis.loaded.files, item.span.start) else {
            continue;
        };
        let file = &analysis.loaded.files[file_index];
        let local_item = shift_span_down(item.span, file.start);
        let (kind, name) = match &item.kind {
            ItemKind::Let { name, .. } | ItemKind::Fn { name, .. } => ("value", name.clone()),
            ItemKind::Type { head, .. }
            | ItemKind::Union { head, .. }
            | ItemKind::Enum { head, .. } => ("type", head.name.clone()),
            ItemKind::Extern { name, .. } => ("extern", name.clone()),
            ItemKind::Import { .. } | ItemKind::Test { .. } => continue,
        };
        let local_name = name_span_in(&file_tokens[file_index], local_item, &name);
        let target = Target {
            file: file_index,
            name_span: shift_span_up(local_name, file.start),
        };
        match kind {
            "value" => {
                analysis.value_targets.insert(name, target);
            }
            "type" => {
                analysis.type_targets.insert(name, target);
            }
            "extern" => {
                analysis.extern_targets.insert(name, target);
            }
            _ => {}
        }
    }
}

fn hover_item(
    item: &Item,
    offset: usize,
    analysis: &Analysis,
    checked: &Checked,
) -> Option<String> {
    let (_, name) = raw_item_kind_name(item)?;
    let name_span = name_span_in(&analysis.tokens, item.span, name);
    if !contains(name_span, offset) {
        return None;
    }
    match &item.kind {
        ItemKind::Let { .. } | ItemKind::Fn { .. } => {
            let def = checked.values.get(name)?;
            Some(format_sig(name, def))
        }
        ItemKind::Type { .. } | ItemKind::Union { .. } | ItemKind::Enum { .. } => {
            let def = checked.types.get(name)?;
            Some(format_type_def(name, def))
        }
        ItemKind::Extern { .. } => {
            let key = find_extern_key(checked, name)?;
            let def = checked.externs.get(&key)?;
            Some(format_extern(name, def))
        }
        ItemKind::Import { path, .. } => Some(format!("module {name} = import \"{path}\"")),
        ItemKind::Test { .. } => None,
    }
}

fn hover_expr(
    expr: &Expr,
    offset: usize,
    analysis: &Analysis,
    checked: &Checked,
    bindings: &[Binding],
) -> Option<String> {
    let expr_ty = checked.expr_types.get(&expr.span);
    match &expr.kind {
        ExprKind::Name(name) => {
            if let Some(binding) = resolve_local(bindings, name, offset) {
                if let Some(ty) = expr_ty {
                    return Some(format!("{name}: {ty}"));
                }
                if let Some(ty) = &binding.ty {
                    return Some(format!("{name}: {ty}"));
                }
            }
            if let Some(import) = analysis.raw.as_ref().and_then(|raw| {
                raw.items.iter().find_map(|item| match &item.kind {
                    ItemKind::Import { path, alias } if alias == name => {
                        Some(path.as_str())
                    }
                    _ => None,
                })
            }) {
                return Some(format!("module {name} = import \"{import}\""));
            }
            let qname = analysis
                .resolved
                .get(&expr.span)
                .cloned()
                .unwrap_or_else(|| name.clone());
            if let Some(def) = checked.values.get(&qname) {
                return Some(format_sig(&qname, def));
            }
            if let Some(def) = checked.externs.get(&qname) {
                return Some(format_extern(short_name(&qname), def));
            }
            if let Some(def) = checked.types.get(&qname) {
                return Some(format_type_def(&qname, def));
            }
            if let Some(key) = find_extern_key(checked, name) {
                if let Some(def) = checked.externs.get(&key) {
                    return Some(format_extern(name, def));
                }
            }
            expr_ty.map(|ty| format!("{name}: {ty}"))
        }
        ExprKind::Field { target, name } => {
            if let Some(qname) = analysis.resolved.get(&expr.span) {
                if let Some(def) = checked.values.get(qname) {
                    return Some(format_sig(qname, def));
                }
                if let Some(def) = checked.types.get(qname) {
                    return Some(format_type_def(qname, def));
                }
            }
            if offset >= target.span.end {
                expr_ty.map(|ty| format!("{name}: {ty}"))
            } else {
                hover_expr(target, offset, analysis, checked, bindings)
            }
        }
        _ => expr_ty
            .filter(|ty| !matches!(ty, Ty::Unknown))
            .map(|ty| ty.to_string()),
    }
}

fn hover_type(ty: &TypeExpr, analysis: &Analysis, checked: &Checked) -> Option<String> {
    let raw_name = match &ty.kind {
        TypeExprKind::Name(name) => name.as_str(),
        TypeExprKind::Apply { name, .. } => name.as_str(),
        _ => return None,
    };
    let qname = analysis
        .resolved
        .get(&ty.span)
        .cloned()
        .unwrap_or_else(|| raw_name.to_string());
    if let Some(def) = checked.types.get(&qname) {
        return Some(format_type_def(&qname, def));
    }
    Some(raw_name.to_string())
}

fn definition_expr(
    expr: &Expr,
    offset: usize,
    analysis: &Analysis,
    checked: &Checked,
    bindings: &[Binding],
    entry_file: &LoadedFile,
) -> Option<Location> {
    match &expr.kind {
        ExprKind::Name(name) => {
            if let Some(binding) = resolve_local(bindings, name, offset) {
                return Some(location_from_span(entry_file, binding.decl));
            }
            if let Some(raw) = &analysis.raw {
                if let Some(import_item) = raw.items.iter().find(|item| {
                    matches!(&item.kind, ItemKind::Import { alias, .. } if alias == name)
                }) {
                    let span = name_span_in(&analysis.tokens, import_item.span, name);
                    return Some(location_from_span(entry_file, span));
                }
            }
            let qname = analysis
                .resolved
                .get(&expr.span)
                .cloned()
                .unwrap_or_else(|| name.clone());
            if let Some(target) = analysis
                .value_targets
                .get(&qname)
                .or_else(|| analysis.type_targets.get(&qname))
            {
                let file = analysis.loaded.files.get(target.file)?;
                return Some(location_from_span(file, target.name_span));
            }
            if let Some(key) = find_extern_key(checked, name) {
                if let Some(target) = analysis.extern_targets.get(&key) {
                    let file = analysis.loaded.files.get(target.file)?;
                    return Some(location_from_span(file, target.name_span));
                }
            }
            None
        }
        ExprKind::Field { target, name } => {
            if let Some(qname) = analysis.resolved.get(&expr.span) {
                if qname.contains('.') {
                    if offset < target.span.end {
                        if let ExprKind::Name(root) = &target.kind {
                            if let Some(raw) = &analysis.raw {
                                if let Some(import_item) = raw.items.iter().find(|item| {
                                    matches!(&item.kind, ItemKind::Import { alias, .. } if alias == root)
                                }) {
                                    let span = name_span_in(&analysis.tokens, import_item.span, root);
                                    return Some(location_from_span(entry_file, span));
                                }
                            }
                        }
                    } else if let Some(target) = analysis
                        .value_targets
                        .get(qname)
                        .or_else(|| analysis.type_targets.get(qname))
                    {
                        let file = analysis.loaded.files.get(target.file)?;
                        return Some(location_from_span(file, target.name_span));
                    }
                }
            }
            let target_ty = checked.expr_types.get(&target.span)?;
            if let Ty::Named(type_name, _) = target_ty {
                if let Some(target) = analysis.type_targets.get(type_name) {
                    let file = analysis.loaded.files.get(target.file)?;
                    return Some(location_from_span(file, target.name_span));
                }
            }
            let _ = name;
            None
        }
        ExprKind::Type(ty) => definition_type(ty, analysis),
        _ => None,
    }
}

fn definition_type(ty: &TypeExpr, analysis: &Analysis) -> Option<Location> {
    let raw_name = match &ty.kind {
        TypeExprKind::Name(name) => name.as_str(),
        TypeExprKind::Apply { name, .. } => name.as_str(),
        _ => return None,
    };
    let qname = analysis
        .resolved
        .get(&ty.span)
        .cloned()
        .unwrap_or_else(|| raw_name.to_string());
    let target = analysis.type_targets.get(&qname)?;
    let file = analysis.loaded.files.get(target.file)?;
    Some(location_from_span(file, target.name_span))
}

fn collect_resolved(program: &Program, entry: &LoadedFile, out: &mut HashMap<Span, String>) {
    for item in &program.items {
        if item.span.start < entry.start || item.span.start > entry.end() {
            continue;
        }
        let mut expr_names = Vec::new();
        let mut type_names = Vec::new();
        walk_item_nodes(
            item,
            &mut |expr: &Expr| {
                if let ExprKind::Name(name) = &expr.kind {
                    expr_names.push((expr.span, name.clone()));
                }
            },
            &mut |ty: &TypeExpr| match &ty.kind {
                TypeExprKind::Name(name) | TypeExprKind::Apply { name, .. } => {
                    type_names.push((ty.span, name.clone()));
                }
                _ => {}
            },
        );
        out.extend(expr_names);
        out.extend(type_names);
    }
}

fn collect_bindings(program: &Program, checked: &Checked, tokens: &[Token]) -> Vec<Binding> {
    let mut out = Vec::new();
    for item in &program.items {
        if let ItemKind::Fn { name, params, body } = &item.kind {
            let sig = checked.values.get(name).and_then(|def| def.sig.as_ref());
            add_params(
                params,
                body.span,
                sig.map(|sig| sig.params.as_slice()),
                tokens,
                &mut out,
            );
            collect_block_bindings(body, checked, tokens, &mut out);
        }
        if let ItemKind::Let { value, .. } = &item.kind {
            collect_expr_bindings(value, checked, tokens, &mut out);
        }
    }
    out
}

fn add_params(
    params: &[Param],
    scope: Span,
    types: Option<&[ParamTy]>,
    tokens: &[Token],
    out: &mut Vec<Binding>,
) {
    for (index, param) in params.iter().enumerate() {
        let decl = name_span_in(tokens, param.span, &param.name);
        let ty = types.and_then(|types| types.get(index)).map(|ty| match ty {
            ParamTy::Value(ty) => ty.to_string(),
            ParamTy::Type(_) => "type".to_string(),
        });
        out.push(Binding {
            name: param.name.clone(),
            decl,
            scope_start: scope.start,
            scope_end: scope.end,
            ty,
        });
    }
}

fn collect_block_bindings(
    block: &Block,
    checked: &Checked,
    tokens: &[Token],
    out: &mut Vec<Binding>,
) {
    for stmt in &block.stmts {
        match &stmt.kind {
            StmtKind::Let { name, value, .. } => {
                collect_expr_bindings(value, checked, tokens, out);
                let decl = binding_name_span(tokens, stmt.span, name);
                let ty = checked.binding_types.get(&stmt.span).map(ToString::to_string);
                out.push(Binding {
                    name: name.clone(),
                    decl,
                    scope_start: stmt.span.end,
                    scope_end: block.span.end,
                    ty,
                });
            }
            StmtKind::Assign { target, value } => {
                collect_expr_bindings(target, checked, tokens, out);
                collect_expr_bindings(value, checked, tokens, out);
            }
            StmtKind::Expr(expr) => collect_expr_bindings(expr, checked, tokens, out),
        }
    }
}

fn collect_expr_bindings(
    expr: &Expr,
    checked: &Checked,
    tokens: &[Token],
    out: &mut Vec<Binding>,
) {
    match &expr.kind {
        ExprKind::Field { target, .. } => {
            collect_expr_bindings(target, checked, tokens, out)
        }
        ExprKind::Variant { payload, .. } => {
            for arg in payload {
                collect_expr_bindings(arg, checked, tokens, out);
            }
        }
        ExprKind::Call { callee, args } => {
            collect_expr_bindings(callee, checked, tokens, out);
            for arg in args {
                collect_expr_bindings(arg, checked, tokens, out);
            }
        }
        ExprKind::ExternCall { args, .. } => {
            for arg in args {
                collect_expr_bindings(arg, checked, tokens, out);
            }
        }
        ExprKind::Index { target, index } => {
            collect_expr_bindings(target, checked, tokens, out);
            collect_expr_bindings(index, checked, tokens, out);
        }
        ExprKind::Slice { target, start, end } => {
            collect_expr_bindings(target, checked, tokens, out);
            if let Some(start) = start {
                collect_expr_bindings(start, checked, tokens, out);
            }
            if let Some(end) = end {
                collect_expr_bindings(end, checked, tokens, out);
            }
        }
        ExprKind::NamedFields(fields) => {
            for (_, value) in fields {
                collect_expr_bindings(value, checked, tokens, out);
            }
        }
        ExprKind::List(values) => {
            for value in values {
                collect_expr_bindings(value, checked, tokens, out);
            }
        }
        ExprKind::Or { value, fallback } => {
            collect_expr_bindings(value, checked, tokens, out);
            collect_expr_bindings(fallback, checked, tokens, out);
        }
        ExprKind::If {
            branches,
            otherwise,
        } => {
            for branch in branches {
                collect_expr_bindings(&branch.cond, checked, tokens, out);
                collect_block_bindings(&branch.body, checked, tokens, out);
            }
            if let Some(otherwise) = otherwise {
                collect_block_bindings(otherwise, checked, tokens, out);
            }
        }
        ExprKind::While { cond, body } => {
            collect_expr_bindings(cond, checked, tokens, out);
            collect_block_bindings(body, checked, tokens, out);
        }
        ExprKind::Match { value, arms } => {
            collect_expr_bindings(value, checked, tokens, out);
            for arm in arms {
                collect_pattern_bindings(&arm.pattern, arm.body.span, checked, out);
                collect_block_bindings(&arm.body, checked, tokens, out);
            }
        }
        ExprKind::Region { body, .. } | ExprKind::Subregion { body, .. } => {
            collect_block_bindings(body, checked, tokens, out);
        }
        ExprKind::Using { target, body } => {
            collect_expr_bindings(target, checked, tokens, out);
            collect_block_bindings(body, checked, tokens, out);
        }
        ExprKind::Fn { params, body } => {
            let param_types = match checked.expr_types.get(&expr.span) {
                Some(Ty::Closure(params, _)) | Some(Ty::Fn(params, _)) => {
                    let types: Vec<ParamTy> = params
                        .iter()
                        .map(|ty| ParamTy::Value(ty.clone()))
                        .collect();
                    Some(types)
                }
                _ => None,
            };
            add_params(
                params,
                body.span,
                param_types.as_deref(),
                tokens,
                out,
            );
            collect_block_bindings(body, checked, tokens, out);
        }
        _ => {}
    }
}

fn collect_pattern_bindings(
    pattern: &Pattern,
    scope: Span,
    checked: &Checked,
    out: &mut Vec<Binding>,
) {
    match &pattern.kind {
        PatternKind::Bind(name) => {
            let ty = checked
                .binding_types
                .get(&pattern.span)
                .or_else(|| checked.pattern_types.get(&pattern.span))
                .map(ToString::to_string);
            out.push(Binding {
                name: name.clone(),
                decl: pattern.span,
                scope_start: pattern.span.end,
                scope_end: scope.end,
                ty,
            });
        }
        PatternKind::Variant { fields, .. } => {
            for field in fields {
                collect_pattern_bindings(field, scope, checked, out);
            }
        }
        PatternKind::Wildcard => {}
    }
}

fn resolve_local<'a>(bindings: &'a [Binding], name: &str, offset: usize) -> Option<&'a Binding> {
    bindings
        .iter()
        .filter(|b| {
            b.name == name
                && b.decl.end <= offset
                && offset >= b.scope_start
                && offset <= b.scope_end
        })
        .max_by_key(|b| b.scope_start)
}

fn smallest_expr<'a>(items: &'a [Item], offset: usize) -> Option<&'a Expr> {
    let mut best: Option<&'a Expr> = None;
    for item in items {
        walk_item_nodes(
            item,
            &mut |expr: &'a Expr| {
                if !contains(expr.span, offset) {
                    return;
                }
                if best.map_or(true, |cur| span_len(expr.span) < span_len(cur.span)) {
                    best = Some(expr);
                }
            },
            &mut |_| {},
        );
    }
    best
}

fn smallest_type<'a>(items: &'a [Item], offset: usize) -> Option<&'a TypeExpr> {
    let mut best: Option<&'a TypeExpr> = None;
    for item in items {
        walk_item_nodes(
            item,
            &mut |_| {},
            &mut |ty: &'a TypeExpr| {
                if !contains(ty.span, offset) {
                    return;
                }
                if best.map_or(true, |cur| span_len(ty.span) < span_len(cur.span)) {
                    best = Some(ty);
                }
            },
        );
    }
    best
}

pub(crate) fn walk_item_nodes<'a>(
    item: &'a Item,
    on_expr: &mut dyn FnMut(&'a Expr),
    on_type: &mut dyn FnMut(&'a TypeExpr),
) {
    for annotation in &item.annotations {
        walk_type_nodes(annotation, on_expr, on_type);
    }
    match &item.kind {
        ItemKind::Import { .. } | ItemKind::Extern { .. } => {}
        ItemKind::Let { value, .. } => walk_expr_nodes(value, on_expr, on_type),
        ItemKind::Fn { body, .. } | ItemKind::Test { body, .. } => {
            walk_block_nodes(body, on_expr, on_type)
        }
        ItemKind::Type { body, .. } => match body {
            TypeBody::Fields(fields) => {
                for field in fields {
                    walk_type_nodes(&field.ty, on_expr, on_type);
                }
            }
            TypeBody::Fn { params, ret } => {
                for param in params {
                    walk_type_nodes(param, on_expr, on_type);
                }
                walk_type_nodes(ret, on_expr, on_type);
            }
        },
        ItemKind::Union { variants, .. } => {
            for variant in variants {
                if let Some(payload) = &variant.payload {
                    walk_type_nodes(payload, on_expr, on_type);
                }
            }
        }
        ItemKind::Enum { .. } => {}
    }
}

fn walk_block_nodes<'a>(
    block: &'a Block,
    on_expr: &mut dyn FnMut(&'a Expr),
    on_type: &mut dyn FnMut(&'a TypeExpr),
) {
    for stmt in &block.stmts {
        for annotation in &stmt.annotations {
            walk_type_nodes(annotation, on_expr, on_type);
        }
        match &stmt.kind {
            StmtKind::Let { value, .. } => walk_expr_nodes(value, on_expr, on_type),
            StmtKind::Assign { target, value } => {
                walk_expr_nodes(target, on_expr, on_type);
                walk_expr_nodes(value, on_expr, on_type);
            }
            StmtKind::Expr(expr) => walk_expr_nodes(expr, on_expr, on_type),
        }
    }
}

fn walk_type_nodes<'a>(
    ty: &'a TypeExpr,
    on_expr: &mut dyn FnMut(&'a Expr),
    on_type: &mut dyn FnMut(&'a TypeExpr),
) {
    on_type(ty);
    match &ty.kind {
        TypeExprKind::Name(_) => {}
        TypeExprKind::Slice(inner) | TypeExprKind::Growable(inner) => {
            walk_type_nodes(inner, on_expr, on_type);
        }
        TypeExprKind::Fixed { elem, .. } => walk_type_nodes(elem, on_expr, on_type),
        TypeExprKind::Apply { args, .. } => {
            for arg in args {
                walk_type_nodes(arg, on_expr, on_type);
            }
        }
    }
}

fn walk_expr_nodes<'a>(
    expr: &'a Expr,
    on_expr: &mut dyn FnMut(&'a Expr),
    on_type: &mut dyn FnMut(&'a TypeExpr),
) {
    on_expr(expr);
    match &expr.kind {
        ExprKind::Field { target, .. } => walk_expr_nodes(target, on_expr, on_type),
        ExprKind::Variant { payload, .. } => {
            for arg in payload {
                walk_expr_nodes(arg, on_expr, on_type);
            }
        }
        ExprKind::Call { callee, args } => {
            walk_expr_nodes(callee, on_expr, on_type);
            for arg in args {
                walk_expr_nodes(arg, on_expr, on_type);
            }
        }
        ExprKind::ExternCall { args, .. } => {
            for arg in args {
                walk_expr_nodes(arg, on_expr, on_type);
            }
        }
        ExprKind::Index { target, index } => {
            walk_expr_nodes(target, on_expr, on_type);
            walk_expr_nodes(index, on_expr, on_type);
        }
        ExprKind::Slice { target, start, end } => {
            walk_expr_nodes(target, on_expr, on_type);
            if let Some(start) = start {
                walk_expr_nodes(start, on_expr, on_type);
            }
            if let Some(end) = end {
                walk_expr_nodes(end, on_expr, on_type);
            }
        }
        ExprKind::Type(ty) => walk_type_nodes(ty, on_expr, on_type),
        ExprKind::NamedFields(fields) => {
            for (_, value) in fields {
                walk_expr_nodes(value, on_expr, on_type);
            }
        }
        ExprKind::List(values) => {
            for value in values {
                walk_expr_nodes(value, on_expr, on_type);
            }
        }
        ExprKind::Or { value, fallback } => {
            walk_expr_nodes(value, on_expr, on_type);
            walk_expr_nodes(fallback, on_expr, on_type);
        }
        ExprKind::If {
            branches,
            otherwise,
        } => {
            for branch in branches {
                walk_expr_nodes(&branch.cond, on_expr, on_type);
                walk_block_nodes(&branch.body, on_expr, on_type);
            }
            if let Some(otherwise) = otherwise {
                walk_block_nodes(otherwise, on_expr, on_type);
            }
        }
        ExprKind::While { cond, body } => {
            walk_expr_nodes(cond, on_expr, on_type);
            walk_block_nodes(body, on_expr, on_type);
        }
        ExprKind::Match { value, arms } => {
            walk_expr_nodes(value, on_expr, on_type);
            for arm in arms {
                walk_block_nodes(&arm.body, on_expr, on_type);
            }
        }
        ExprKind::Region { body, .. } | ExprKind::Subregion { body, .. } => {
            walk_block_nodes(body, on_expr, on_type);
        }
        ExprKind::Using { target, body } => {
            walk_expr_nodes(target, on_expr, on_type);
            walk_block_nodes(body, on_expr, on_type);
        }
        ExprKind::Fn { body, .. } => walk_block_nodes(body, on_expr, on_type),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Char(_)
        | ExprKind::Bool(_)
        | ExprKind::Null
        | ExprKind::Name(_)
        | ExprKind::Fail => {}
    }
}

fn raw_item_kind_name(item: &Item) -> Option<(&'static str, &str)> {
    match &item.kind {
        ItemKind::Import { alias, .. } => Some(("module", alias)),
        ItemKind::Let { name, .. } => Some(("const", name)),
        ItemKind::Fn { name, .. } => Some(("fn", name)),
        ItemKind::Type { head, .. } => Some(("type", &head.name)),
        ItemKind::Union { head, .. } => Some(("union", &head.name)),
        ItemKind::Enum { head, .. } => Some(("enum", &head.name)),
        ItemKind::Extern { name, .. } => Some(("extern", name)),
        ItemKind::Test { .. } => None,
    }
}

fn format_binding(binding: &Binding) -> String {
    match &binding.ty {
        Some(ty) => format!("{}: {ty}", binding.name),
        None => binding.name.clone(),
    }
}

fn format_sig(name: &str, def: &ValueDef) -> String {
    match &def.sig {
        Some(sig) => format_fn_sig(name, sig),
        None => format!("{name}: {}", def.ty),
    }
}

fn format_fn_sig(name: &str, sig: &FnSig) -> String {
    let params: Vec<String> = sig
        .params
        .iter()
        .enumerate()
        .map(|(index, param)| {
            let pname = sig
                .param_names
                .get(index)
                .map(String::as_str)
                .unwrap_or("_");
            let ty = match param {
                ParamTy::Value(ty) => ty.to_string(),
                ParamTy::Type(_) => "type".to_string(),
            };
            let consume = if sig.consumes.get(index).copied().unwrap_or(false) {
                "consume "
            } else {
                ""
            };
            format!("({consume}{pname} {ty})")
        })
        .collect();
    format!("{name}: ({}) -> {}", params.join(" "), sig.ret)
}

fn format_type_def(name: &str, def: &TypeDef) -> String {
    let mut lines = Vec::new();
    match &def.shape {
        TypeShape::Product(fields) => {
            lines.push(format!("type {name}"));
            for (field, ty) in fields {
                lines.push(format!("  {field}: {ty}"));
            }
        }
        TypeShape::Union(variants) => {
            lines.push(format!("union {name}"));
            for (variant, payload) in variants {
                match payload {
                    Some(ty) => lines.push(format!("  {variant} {ty}")),
                    None => lines.push(format!("  {variant}")),
                }
            }
        }
        TypeShape::Enum(variants) => {
            lines.push(format!("enum {name}"));
            for variant in variants {
                lines.push(format!("  {variant}"));
            }
        }
        TypeShape::Fn(params, ret) => {
            let params: Vec<String> = params.iter().map(ToString::to_string).collect();
            lines.push(format!(
                "type {name} = (fn {} -> {ret})",
                params.join(" ")
            ));
        }
    }
    lines.join("\n")
}

fn format_extern(name: &str, def: &ExternDef) -> String {
    let params: Vec<String> = def.params.iter().map(ToString::to_string).collect();
    format!(
        "extern {name}: ({}) -> {}\n// C symbol `{}`",
        params.join(" "),
        def.ret,
        def.symbol
    )
}

fn wrap_code(text: &str) -> String {
    format!("```monk\n{text}\n```")
}

fn find_extern_key(checked: &Checked, short: &str) -> Option<String> {
    let entry_key = format!("extern#$entry#{short}");
    if checked.externs.contains_key(&entry_key) {
        return Some(entry_key);
    }
    let suffix = format!("#{short}");
    checked
        .externs
        .keys()
        .find(|key| key.ends_with(&suffix))
        .cloned()
}

fn short_name(name: &str) -> &str {
    if name.contains('#') {
        name.rsplit('#').next().unwrap_or(name)
    } else {
        name.rsplit('.').next().unwrap_or(name)
    }
}

fn name_span_in(tokens: &[Token], range: Span, name: &str) -> Span {
    let short = short_name(name);
    tokens
        .iter()
        .find(|token| {
            matches!(&token.kind, TokenKind::Ident(text) if text == short)
                && token.span.start >= range.start
                && token.span.end <= range.end
        })
        .map(|token| token.span)
        .unwrap_or(range)
}

fn binding_name_span(tokens: &[Token], range: Span, name: &str) -> Span {
    for (index, token) in tokens.iter().enumerate() {
        if token.span.start < range.start || token.span.end > range.end {
            continue;
        }
        if !matches!(&token.kind, TokenKind::Ident(text) if text == name) {
            continue;
        }
        if matches!(
            tokens.get(index + 1).map(|token| &token.kind),
            Some(TokenKind::ColonEq) | Some(TokenKind::Eq)
        ) {
            return token.span;
        }
    }
    range
}

fn locate_error(files: &[LoadedFile], span: Span) -> Option<(usize, Span)> {
    let index = files
        .iter()
        .position(|file| span.start >= file.start && span.start <= file.end())?;
    let file = &files[index];
    let start = span.start.saturating_sub(file.start).min(file.source.len());
    let end = span
        .end
        .saturating_sub(file.start)
        .min(file.source.len())
        .max(start);
    Some((index, Span::new(start, end, span.line, span.column)))
}

fn find_file(files: &[LoadedFile], offset: usize) -> Option<usize> {
    files
        .iter()
        .position(|file| offset >= file.start && offset <= file.end())
}

fn location_from_span(file: &LoadedFile, global_span: Span) -> Location {
    let start = global_span
        .start
        .saturating_sub(file.start)
        .min(file.source.len());
    let end = global_span
        .end
        .saturating_sub(file.start)
        .min(file.source.len())
        .max(start);
    let (line, col) = line_col_from_offset(&file.source, start);
    let (end_line, end_col) = line_col_from_offset(&file.source, end);
    Location {
        path: file.path.to_string_lossy().into_owned(),
        line,
        col,
        end_line,
        end_col,
    }
}

fn shift_span_down(span: Span, base: usize) -> Span {
    Span::new(
        span.start.saturating_sub(base),
        span.end.saturating_sub(base),
        span.line,
        span.column,
    )
}

fn shift_span_up(span: Span, base: usize) -> Span {
    Span::new(span.start + base, span.end + base, span.line, span.column)
}

fn contains(span: Span, offset: usize) -> bool {
    span.start <= offset && offset < span.end
}

fn span_len(span: Span) -> usize {
    span.end.saturating_sub(span.start)
}

fn clean_message(message: &str) -> String {
    message
        .chars()
        .map(|ch| if matches!(ch, '\t' | '\r' | '\n') { ' ' } else { ch })
        .collect()
}

fn offset_from_line_col(source: &str, line: usize, col: usize) -> usize {
    let mut line_start = 0;
    if line > 1 {
        let mut current = 1;
        let mut found = false;
        for (index, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                current += 1;
                if current == line {
                    line_start = index + 1;
                    found = true;
                    break;
                }
            }
        }
        if !found {
            return source.len();
        }
    }
    let rest = &source[line_start..];
    let line_len = rest.find('\n').unwrap_or(rest.len());
    let mut offset = line_start + col.max(1).saturating_sub(1).min(line_len);
    offset = offset.min(source.len());
    while offset > line_start && !source.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn line_col_from_offset(source: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(source.len());
    let mut line = 1;
    let mut line_start = 0;
    for (index, byte) in source.bytes().enumerate().take(offset) {
        if byte == b'\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    (line, offset - line_start + 1)
}

pub struct CompletionItem {
    pub kind: &'static str,
    pub name: String,
    pub detail: String,
}

struct Candidate {
    kind: &'static str,
    name: String,
    detail: String,
    rank: u8,
}

const COMPLETE_MARKER: &str = "__monk_complete__";

struct CursorScan {
    prefix: String,
    replace_start: usize,
    replace_end: usize,
    tokens: Vec<Token>,
    dot: bool,
    named_init: bool,
}

struct Repaired {
    source: String,
    raw: Program,
    checked: Checked,
    marker_start: usize,
}

pub fn complete(
    path: &Path,
    source: Option<String>,
    line: usize,
    col: usize,
) -> Vec<CompletionItem> {
    let source = match source {
        Some(source) => source,
        None => match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(_) => return Vec::new(),
        },
    };
    let offset = offset_from_line_col(&source, line, col);
    let Some(scan) = scan_cursor(&source, offset) else {
        return Vec::new();
    };
    let Some(repaired) = repair_source(path, &source, &scan) else {
        return Vec::new();
    };
    let mut candidates = complete_candidates(&repaired, &scan);
    candidates.retain(|candidate| candidate.name.starts_with(&scan.prefix));
    finish_candidates(candidates)
}

fn finish_candidates(mut candidates: Vec<Candidate>) -> Vec<CompletionItem> {
    candidates.sort_by(|a, b| {
        (a.rank, a.name.to_ascii_lowercase(), &a.name).cmp(&(
            b.rank,
            b.name.to_ascii_lowercase(),
            &b.name,
        ))
    });
    let mut out: Vec<CompletionItem> = Vec::new();
    for candidate in candidates {
        if out.iter().any(|item| item.name == candidate.name) {
            continue;
        }
        out.push(CompletionItem {
            kind: candidate.kind,
            name: candidate.name,
            detail: clean_detail(&candidate.detail),
        });
        if out.len() >= 500 {
            break;
        }
    }
    out
}

fn clean_detail(detail: &str) -> String {
    detail
        .chars()
        .map(|ch| if matches!(ch, '\t' | '\r' | '\n') { ' ' } else { ch })
        .collect()
}

fn scan_cursor(source: &str, offset: usize) -> Option<CursorScan> {
    if in_line_comment(source, offset) {
        return None;
    }
    let mut tokens = lex(&source[..offset]).ok()?;
    if matches!(tokens.last().map(|token| &token.kind), Some(TokenKind::Eof)) {
        tokens.pop();
    }
    let mut prefix = String::new();
    let mut replace_start = offset;
    let is_prefix_ident = matches!(
        tokens.last(),
        Some(Token {
            kind: TokenKind::Ident(_),
            span,
            ..
        }) if span.end == offset
    );
    if is_prefix_ident {
        if let Some(Token {
            kind: TokenKind::Ident(text),
            span,
            ..
        }) = tokens.pop()
        {
            prefix = text;
            replace_start = span.start;
        }
    }
    let replace_end = scan_ident_end(source, offset);
    let dot = matches!(tokens.last().map(|token| &token.kind), Some(TokenKind::Dot));
    let postfix = is_postfix_dot(&tokens);
    let named_init = dot && !postfix && in_new_initializer(&tokens);
    Some(CursorScan {
        prefix,
        replace_start,
        replace_end,
        tokens,
        dot,
        named_init,
    })
}

fn in_line_comment(source: &str, offset: usize) -> bool {
    let bytes = source.as_bytes();
    let line_start = source[..offset].rfind('\n').map_or(0, |index| index + 1);
    let mut index = line_start;
    let mut quote = 0u8;
    while index < offset {
        let byte = bytes[index];
        if quote != 0 {
            if byte == b'\\' {
                index += 2;
                continue;
            }
            if byte == quote {
                quote = 0;
            }
            index += 1;
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            quote = byte;
        } else if byte == b'/' && bytes.get(index + 1) == Some(&b'/') {
            return true;
        }
        index += 1;
    }
    false
}

fn is_ident_byte(byte: u8) -> bool {
    !byte.is_ascii_whitespace()
        && !matches!(
            byte,
            b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b':' | b'=' | b'.' | b'"' | b'\''
        )
}

fn scan_ident_end(source: &str, mut offset: usize) -> usize {
    let bytes = source.as_bytes();
    while offset < bytes.len() && is_ident_byte(bytes[offset]) {
        offset += 1;
    }
    offset
}

fn token_can_end_expr(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Ident(_)
            | TokenKind::Int(_)
            | TokenKind::Float(_)
            | TokenKind::Str(_)
            | TokenKind::Char(_)
            | TokenKind::RParen
            | TokenKind::RBracket
    )
}

fn is_postfix_dot(tokens: &[Token]) -> bool {
    let Some(dot) = tokens.last() else {
        return false;
    };
    if dot.kind != TokenKind::Dot || dot.starts_line {
        return false;
    }
    let Some(prev) = tokens.get(tokens.len().saturating_sub(2)) else {
        return false;
    };
    prev.span.end == dot.span.start && token_can_end_expr(&prev.kind)
}

fn in_new_initializer(tokens: &[Token]) -> bool {
    let mut stack = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            TokenKind::LParen => stack.push(index),
            TokenKind::RParen => {
                stack.pop();
            }
            _ => {}
        }
    }
    if stack.len() < 2 {
        return false;
    }
    let field_index = stack[stack.len() - 1];
    let first = stack[stack.len() - 2];
    let starts_named = matches!(
        tokens.get(field_index + 1).map(|token| &token.kind),
        Some(TokenKind::Dot)
    );
    let is_new = matches!(
        tokens.get(first + 1).map(|token| &token.kind),
        Some(TokenKind::Ident(name)) if name == "new"
    );
    starts_named && is_new
}

fn unmatched_closers(tokens: &[Token]) -> String {
    let mut stack = Vec::new();
    for token in tokens {
        match token.kind {
            TokenKind::LParen => stack.push(')'),
            TokenKind::LBracket => stack.push(']'),
            TokenKind::RParen => {
                if stack.last() == Some(&')') {
                    stack.pop();
                }
            }
            TokenKind::RBracket => {
                if stack.last() == Some(&']') {
                    stack.pop();
                }
            }
            _ => {}
        }
    }
    stack.into_iter().rev().collect()
}

fn repaired_candidate(source: &str, scan: &CursorScan, closers: &str, ends: usize) -> String {
    let mut out = String::with_capacity(source.len() + 64 + ends * 4);
    out.push_str(&source[..scan.replace_start]);
    out.push_str(COMPLETE_MARKER);
    if scan.named_init {
        out.push_str(" 0");
    }
    out.push_str(closers);
    out.push_str(&source[scan.replace_end..]);
    for _ in 0..ends {
        out.push_str("\nend");
    }
    out
}

fn repair_source(path: &Path, source: &str, scan: &CursorScan) -> Option<Repaired> {
    let closers = unmatched_closers(&scan.tokens);
    let mut options = vec![String::new()];
    if !closers.is_empty() {
        options.insert(0, closers);
    }
    for close in &options {
        for ends in 0..=12 {
            let candidate = repaired_candidate(source, scan, close, ends);
            if parse(&candidate).is_err() {
                continue;
            }
            let loaded =
                load_file_with_sources(path, Some(candidate.clone()), &HashMap::new());
            let (_, checked) = check_all(&loaded.program);
            let raw = parse(&candidate).ok()?;
            return Some(Repaired {
                source: candidate,
                raw,
                checked,
                marker_start: scan.replace_start,
            });
        }
    }
    None
}

fn import_aliases(program: &Program) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for item in &program.items {
        if let ItemKind::Import { path, alias } = &item.kind {
            out.insert(alias.clone(), module_stem(path));
        }
    }
    out
}

fn module_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.to_string())
}

fn smallest_type_at(program: &Program, offset: usize) -> Option<TypeExpr> {
    let mut best: Option<TypeExpr> = None;
    for item in &program.items {
        walk_item_nodes(
            item,
            &mut |_| {},
            &mut |ty: &TypeExpr| {
                if !contains(ty.span, offset) {
                    return;
                }
                if best
                    .as_ref()
                    .map_or(true, |cur| span_len(ty.span) < span_len(cur.span))
                {
                    best = Some(ty.clone());
                }
            },
        );
    }
    best
}

fn smallest_expr_at(program: &Program, offset: usize) -> Option<Expr> {
    let mut best: Option<Expr> = None;
    for item in &program.items {
        walk_item_nodes(
            item,
            &mut |expr: &Expr| {
                if !contains(expr.span, offset) {
                    return;
                }
                if best
                    .as_ref()
                    .map_or(true, |cur| span_len(expr.span) < span_len(cur.span))
                {
                    best = Some(expr.clone());
                }
            },
            &mut |_| {},
        );
    }
    best
}

fn smallest_pattern_at(program: &Program, offset: usize) -> Option<Pattern> {
    let mut best: Option<Pattern> = None;
    for item in &program.items {
        walk_item_nodes(
            item,
            &mut |expr: &Expr| {
                if let ExprKind::Match { arms, .. } = &expr.kind {
                    for arm in arms {
                        find_pattern_best(&arm.pattern, offset, &mut best);
                    }
                }
            },
            &mut |_| {},
        );
    }
    best
}

fn find_pattern_best(pattern: &Pattern, offset: usize, best: &mut Option<Pattern>) {
    if contains(pattern.span, offset)
        && best
            .as_ref()
            .map_or(true, |cur| span_len(pattern.span) < span_len(cur.span))
    {
        *best = Some(pattern.clone());
    }
    if let PatternKind::Variant { fields, .. } = &pattern.kind {
        for field in fields {
            find_pattern_best(field, offset, best);
        }
    }
}

fn complete_candidates(repaired: &Repaired, scan: &CursorScan) -> Vec<Candidate> {
    let marker = repaired.marker_start;
    let imports = import_aliases(&repaired.raw);
    if let Some(candidates) = named_initializer_candidates(repaired, &imports) {
        return candidates;
    }
    if let Some(ty) = smallest_type_at(&repaired.raw, marker) {
        let qualifier = type_marker_qualifier(&ty, marker);
        return type_candidates(
            &repaired.raw,
            &repaired.checked,
            &imports,
            qualifier.as_deref(),
            marker,
        );
    }
    if let Some(pattern) = smallest_pattern_at(&repaired.raw, marker) {
        if let PatternKind::Variant { name, .. } = &pattern.kind {
            if name.contains(COMPLETE_MARKER) {
                let ty = match_scrutinee_type(&repaired.raw, &repaired.checked, marker)
                    .or_else(|| enclosing_fn_return_ty(&repaired.raw, &repaired.checked, marker));
                return variant_candidates(ty.as_ref(), &repaired.checked);
            }
        }
    }
    if let Some(expr) = smallest_expr_at(&repaired.raw, marker) {
        if is_new_or_as_type_arg(&repaired.raw, marker) {
            let qualifier = expr_marker_qualifier(&expr, marker, &imports);
            return type_candidates(
                &repaired.raw,
                &repaired.checked,
                &imports,
                qualifier.as_deref(),
                marker,
            );
        }
        match &expr.kind {
            ExprKind::Field { target, name } if name.contains(COMPLETE_MARKER) => {
                if let ExprKind::Name(root) = &target.kind {
                    if let Some(canonical) = imports.get(root) {
                        return module_member_candidates(canonical, &repaired.checked, false);
                    }
                }
                let ty = repaired.checked.expr_types.get(&target.span);
                return field_candidates(ty, &repaired.checked);
            }
            ExprKind::Variant { name, .. } if name.contains(COMPLETE_MARKER) => {
                let ty = enclosing_fn_return_ty(&repaired.raw, &repaired.checked, marker);
                return variant_candidates(ty.as_ref(), &repaired.checked);
            }
            ExprKind::Name(name) if name.contains(COMPLETE_MARKER) => {
                return identifier_candidates(repaired, scan);
            }
            _ => {}
        }
    }
    if !scan.dot {
        return identifier_candidates(repaired, scan);
    }
    Vec::new()
}

fn marker_path_root(path: &str) -> Option<String> {
    let (before, _) = path.split_once(COMPLETE_MARKER)?;
    let before = before.strip_suffix('.')?;
    Some(before.split('.').next().unwrap_or(before).to_string())
}

fn type_marker_qualifier(ty: &TypeExpr, _marker: usize) -> Option<String> {
    let name = match &ty.kind {
        TypeExprKind::Name(name) | TypeExprKind::Apply { name, .. } => name,
        _ => return None,
    };
    marker_path_root(name)
}

fn expr_marker_qualifier(
    expr: &Expr,
    _marker: usize,
    imports: &HashMap<String, String>,
) -> Option<String> {
    let ExprKind::Field { target, name } = &expr.kind else {
        return None;
    };
    if !name.contains(COMPLETE_MARKER) {
        return None;
    }
    let ExprKind::Name(root) = &target.kind else {
        return None;
    };
    if imports.contains_key(root) {
        Some(root.clone())
    } else {
        None
    }
}

fn is_new_or_as_type_arg(program: &Program, marker: usize) -> bool {
    let mut found = false;
    for item in &program.items {
        walk_item_nodes(
            item,
            &mut |expr: &Expr| {
                if found {
                    return;
                }
                let ExprKind::Call { callee, args } = &expr.kind else {
                    return;
                };
                let ExprKind::Name(name) = &callee.kind else {
                    return;
                };
                if name != "new" && name != "as" {
                    return;
                }
                if args.first().map_or(false, |arg| contains(arg.span, marker)) {
                    found = true;
                }
            },
            &mut |_| {},
        );
    }
    found
}

fn format_type_summary(name: &str, def: &TypeDef) -> String {
    match &def.shape {
        TypeShape::Product(fields) => {
            let fields: Vec<String> = fields
                .iter()
                .map(|(field, ty)| format!("{field}: {ty}"))
                .collect();
            format!("type {name} {{ {} }}", fields.join(", "))
        }
        TypeShape::Union(variants) => {
            let variants: Vec<String> = variants
                .iter()
                .map(|(variant, payload)| match payload {
                    Some(ty) => format!("{variant} {ty}"),
                    None => variant.clone(),
                })
                .collect();
            format!("union {name} {{ {} }}", variants.join(" | "))
        }
        TypeShape::Enum(variants) => {
            format!("enum {name} {{ {} }}", variants.join(" | "))
        }
        TypeShape::Fn(params, ret) => {
            let params: Vec<String> = params.iter().map(ToString::to_string).collect();
            format!("type {name} = fn({}) -> {ret}", params.join(", "))
        }
    }
}

fn type_shape_kind(shape: &TypeShape) -> &'static str {
    match shape {
        TypeShape::Product(_) => "type",
        TypeShape::Union(_) => "union",
        TypeShape::Enum(_) => "enum",
        TypeShape::Fn(_, _) => "type",
    }
}

fn unqualify_detail(detail: String, canonical: &str) -> String {
    detail.replace(&format!("{canonical}."), "")
}

fn module_member_candidates(
    canonical: &str,
    checked: &Checked,
    types_only: bool,
) -> Vec<Candidate> {
    let mut out = Vec::new();
    let type_prefix = format!("{canonical}.");
    for (key, def) in &checked.types {
        let Some(name) = key.strip_prefix(&type_prefix) else {
            continue;
        };
        if name.contains('.') {
            continue;
        }
        out.push(Candidate {
            kind: type_shape_kind(&def.shape),
            name: name.to_string(),
            detail: unqualify_detail(format_type_summary(name, def), canonical),
            rank: 0,
        });
    }
    if !types_only {
        for (key, def) in &checked.values {
            let Some(name) = key.strip_prefix(&type_prefix) else {
                continue;
            };
            if name.contains('.') {
                continue;
            }
            out.push(Candidate {
                kind: if def.sig.is_some() { "fn" } else { "const" },
                name: name.to_string(),
                detail: unqualify_detail(format_sig(name, def), canonical),
                rank: 0,
            });
        }
        let extern_prefix = format!("extern#{canonical}#");
        for (key, def) in &checked.externs {
            let Some(name) = key.strip_prefix(&extern_prefix) else {
                continue;
            };
            out.push(Candidate {
                kind: "extern",
                name: name.to_string(),
                detail: unqualify_detail(format_extern(name, def), canonical),
                rank: 0,
            });
        }
    }
    out
}

fn type_params_in_scope(program: &Program, marker: usize) -> Vec<String> {
    let mut out = Vec::new();
    for item in &program.items {
        if !contains(item.span, marker) {
            continue;
        }
        match &item.kind {
            ItemKind::Type { head, .. }
            | ItemKind::Union { head, .. }
            | ItemKind::Enum { head, .. } => {
                for param in &head.params {
                    if !out.contains(param) {
                        out.push(param.clone());
                    }
                }
            }
            ItemKind::Fn { params, .. } => {
                for annotation in &item.annotations {
                    let TypeExprKind::Apply { name, args } = &annotation.kind else {
                        continue;
                    };
                    if args.len() != 1 {
                        continue;
                    }
                    if !matches!(&args[0].kind, TypeExprKind::Name(word) if word == "type") {
                        continue;
                    }
                    if params.iter().any(|param| &param.name == name) && !out.contains(name) {
                        out.push(name.clone());
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn type_candidates(
    program: &Program,
    checked: &Checked,
    imports: &HashMap<String, String>,
    qualifier: Option<&str>,
    marker: usize,
) -> Vec<Candidate> {
    if let Some(alias) = qualifier {
        return imports
            .get(alias)
            .map(|canonical| module_member_candidates(canonical, checked, true))
            .unwrap_or_default();
    }
    let mut out = Vec::new();
    for (name, detail) in [
        ("void", "primitive type"),
        ("bool", "primitive type"),
        ("i8", "primitive type"),
        ("i16", "primitive type"),
        ("i32", "primitive type"),
        ("i64", "primitive type"),
        ("u8", "primitive type"),
        ("u16", "primitive type"),
        ("u32", "primitive type"),
        ("u64", "primitive type"),
        ("f32", "primitive type"),
        ("f64", "primitive type"),
        ("ptr", "pointer type"),
        ("option", "(option t)"),
        ("result", "(result ok err)"),
        ("table", "(table k v)"),
        ("table-entry", "table entry"),
    ] {
        out.push(Candidate {
            kind: "builtin",
            name: name.to_string(),
            detail: detail.to_string(),
            rank: 1,
        });
    }
    for item in &program.items {
        let (kind, name) = match &item.kind {
            ItemKind::Type { head, .. } => ("type", &head.name),
            ItemKind::Union { head, .. } => ("union", &head.name),
            ItemKind::Enum { head, .. } => ("enum", &head.name),
            _ => continue,
        };
        let detail = checked
            .types
            .get(name)
            .map(|def| format_type_summary(name, def))
            .unwrap_or_else(|| kind.to_string());
        out.push(Candidate {
            kind,
            name: name.clone(),
            detail,
            rank: 0,
        });
    }
    for name in type_params_in_scope(program, marker) {
        out.push(Candidate {
            kind: "param",
            name,
            detail: "type parameter".to_string(),
            rank: 0,
        });
    }
    for (alias, canonical) in imports {
        out.push(Candidate {
            kind: "module",
            name: alias.clone(),
            detail: format!("module {canonical}"),
            rank: 2,
        });
    }
    out
}

fn substitute_ty(ty: &Ty, params: &[String], args: &[Ty]) -> Ty {
    match ty {
        Ty::Param(name) => params
            .iter()
            .position(|param| param == name)
            .and_then(|index| args.get(index))
            .cloned()
            .unwrap_or_else(|| ty.clone()),
        Ty::Slice(inner) => Ty::Slice(Box::new(substitute_ty(inner, params, args))),
        Ty::Growable(inner) => Ty::Growable(Box::new(substitute_ty(inner, params, args))),
        Ty::Array(len, inner) => {
            Ty::Array(*len, Box::new(substitute_ty(inner, params, args)))
        }
        Ty::Option(inner) => Ty::Option(Box::new(substitute_ty(inner, params, args))),
        Ty::Result(ok, err) => Ty::Result(
            Box::new(substitute_ty(ok, params, args)),
            Box::new(substitute_ty(err, params, args)),
        ),
        Ty::Named(name, items) => Ty::Named(
            name.clone(),
            items
                .iter()
                .map(|item| substitute_ty(item, params, args))
                .collect(),
        ),
        Ty::Fn(items, ret) => Ty::Fn(
            items
                .iter()
                .map(|item| substitute_ty(item, params, args))
                .collect(),
            Box::new(substitute_ty(ret, params, args)),
        ),
        Ty::Closure(items, ret) => Ty::Closure(
            items
                .iter()
                .map(|item| substitute_ty(item, params, args))
                .collect(),
            Box::new(substitute_ty(ret, params, args)),
        ),
        _ => ty.clone(),
    }
}

fn field_candidates(ty: Option<&Ty>, checked: &Checked) -> Vec<Candidate> {
    let Some(Ty::Named(name, args)) = ty else {
        return Vec::new();
    };
    let Some(def) = checked.types.get(name) else {
        return Vec::new();
    };
    let TypeShape::Product(fields) = &def.shape else {
        return Vec::new();
    };
    fields
        .iter()
        .map(|(field, field_ty)| Candidate {
            kind: "field",
            name: field.clone(),
            detail: substitute_ty(field_ty, &def.params, args).to_string(),
            rank: 0,
        })
        .collect()
}

fn variants_for_ty(ty: &Ty, checked: &Checked) -> Option<Vec<(String, Option<Ty>, String)>> {
    match ty {
        Ty::Option(inner) => Some(vec![
            ("none".to_string(), None, "option".to_string()),
            ("some".to_string(), Some((**inner).clone()), "option".to_string()),
        ]),
        Ty::Result(ok, err) => Some(vec![
            ("ok".to_string(), Some((**ok).clone()), "result".to_string()),
            ("err".to_string(), Some((**err).clone()), "result".to_string()),
        ]),
        Ty::Named(name, args) => {
            let def = checked.types.get(name)?;
            match &def.shape {
                TypeShape::Union(variants) => Some(
                    variants
                        .iter()
                        .map(|(variant, payload)| {
                            (
                                variant.clone(),
                                payload
                                    .as_ref()
                                    .map(|ty| substitute_ty(ty, &def.params, args)),
                                short_name(name).to_string(),
                            )
                        })
                        .collect(),
                ),
                TypeShape::Enum(variants) => Some(
                    variants
                        .iter()
                        .map(|variant| {
                            (variant.clone(), None, short_name(name).to_string())
                        })
                        .collect(),
                ),
                _ => None,
            }
        }
        _ => None,
    }
}

fn all_variants(checked: &Checked) -> Vec<(String, Option<Ty>, String)> {
    let mut out = vec![
        ("none".to_string(), None, "option".to_string()),
        (
            "some".to_string(),
            Some(Ty::Unknown),
            "option".to_string(),
        ),
        ("ok".to_string(), Some(Ty::Unknown), "result".to_string()),
        ("err".to_string(), Some(Ty::Unknown), "result".to_string()),
    ];
    let mut names: Vec<&String> = checked.types.keys().collect();
    names.sort();
    for name in names {
        let Some(def) = checked.types.get(name) else {
            continue;
        };
        let owner = short_name(name).to_string();
        match &def.shape {
            TypeShape::Union(variants) => {
                for (variant, payload) in variants {
                    out.push((variant.clone(), payload.clone(), owner.clone()));
                }
            }
            TypeShape::Enum(variants) => {
                for variant in variants {
                    out.push((variant.clone(), None, owner.clone()));
                }
            }
            _ => {}
        }
    }
    out
}

fn variant_candidates(ty: Option<&Ty>, checked: &Checked) -> Vec<Candidate> {
    let variants = ty
        .and_then(|ty| variants_for_ty(ty, checked))
        .unwrap_or_else(|| all_variants(checked));
    variants
        .into_iter()
        .map(|(name, payload, owner)| {
            let detail = match payload {
                Some(Ty::Unknown) | None => owner,
                Some(ty) => ty.to_string(),
            };
            Candidate {
                kind: "variant",
                name,
                detail,
                rank: 0,
            }
        })
        .collect()
}

fn match_scrutinee_type(program: &Program, checked: &Checked, marker: usize) -> Option<Ty> {
    let mut best: Option<(usize, Ty)> = None;
    for item in &program.items {
        walk_item_nodes(
            item,
            &mut |expr: &Expr| {
                let ExprKind::Match { value, arms } = &expr.kind else {
                    return;
                };
                let has_marker = arms
                    .iter()
                    .any(|arm| contains(arm.pattern.span, marker));
                if !has_marker {
                    return;
                }
                let Some(ty) = checked.expr_types.get(&value.span).cloned() else {
                    return;
                };
                let len = span_len(expr.span);
                if best.as_ref().map_or(true, |(best_len, _)| len < *best_len) {
                    best = Some((len, ty));
                }
            },
            &mut |_| {},
        );
    }
    best.map(|(_, ty)| ty)
}

fn enclosing_fn_return_ty(program: &Program, checked: &Checked, marker: usize) -> Option<Ty> {
    let mut out = None;
    for item in &program.items {
        if !contains(item.span, marker) {
            continue;
        }
        match &item.kind {
            ItemKind::Fn { name, .. } => {
                if let Some(sig) = checked.values.get(name).and_then(|def| def.sig.as_ref()) {
                    out = Some(sig.ret.clone());
                }
            }
            ItemKind::Let { name, .. } => {
                if let Some(def) = checked.values.get(name) {
                    out = Some(def.ty.clone());
                }
            }
            _ => {}
        }
    }
    out
}

fn expr_path_parts(expr: &Expr) -> Option<Vec<String>> {
    match &expr.kind {
        ExprKind::Name(name) => Some(vec![name.clone()]),
        ExprKind::Field { target, name } => {
            let mut parts = expr_path_parts(target)?;
            parts.push(name.clone());
            Some(parts)
        }
        _ => None,
    }
}

fn type_key_from_path(parts: &[String], imports: &HashMap<String, String>) -> String {
    if parts.len() >= 2 {
        if let Some(canonical) = imports.get(&parts[0]) {
            return format!("{canonical}.{}", parts[1..].join("."));
        }
    }
    parts.join(".")
}

fn type_expr_path(expr: &Expr) -> Option<Vec<String>> {
    match &expr.kind {
        ExprKind::Call { callee, .. } => expr_path_parts(callee),
        _ => expr_path_parts(expr),
    }
}

fn type_ty_from_expr(expr: &Expr, imports: &HashMap<String, String>) -> Option<Ty> {
    let (path, args) = match &expr.kind {
        ExprKind::Call { callee, args } => (expr_path_parts(callee)?, args.as_slice()),
        _ => (expr_path_parts(expr)?, &[][..]),
    };
    let key = type_key_from_path(&path, imports);
    let args = args
        .iter()
        .filter_map(|arg| type_ty_from_expr(arg, imports))
        .collect();
    Some(Ty::Named(key, args))
}

fn named_initializer_candidates(
    repaired: &Repaired,
    imports: &HashMap<String, String>,
) -> Option<Vec<Candidate>> {
    let mut found: Option<(String, Vec<String>, Vec<Ty>)> = None;
    for item in &repaired.raw.items {
        walk_item_nodes(
            item,
            &mut |expr: &Expr| {
                if found.is_some() {
                    return;
                }
                let ExprKind::Call { callee, args } = &expr.kind else {
                    return;
                };
                if !matches!(&callee.kind, ExprKind::Name(name) if name == "new") {
                    return;
                }
                let Some(ExprKind::NamedFields(fields)) = args.get(1).map(|arg| &arg.kind) else {
                    return;
                };
                if !fields
                    .iter()
                    .any(|(name, _)| name.contains(COMPLETE_MARKER))
                {
                    return;
                }
                let Some(first) = args.first() else {
                    return;
                };
                let Some(path) = type_expr_path(first) else {
                    return;
                };
                let ty_args = match &first.kind {
                    ExprKind::Call { args, .. } => args
                        .iter()
                        .filter_map(|arg| type_ty_from_expr(arg, imports))
                        .collect(),
                    _ => Vec::new(),
                };
                let provided: Vec<String> = fields
                    .iter()
                    .filter(|(name, _)| !name.contains(COMPLETE_MARKER))
                    .map(|(name, _)| name.clone())
                    .collect();
                found = Some((type_key_from_path(&path, imports), provided, ty_args));
            },
            &mut |_| {},
        );
    }
    let (key, provided, ty_args) = found?;
    let def = repaired.checked.types.get(&key)?;
    let TypeShape::Product(fields) = &def.shape else {
        return Some(Vec::new());
    };
    Some(
        fields
            .iter()
            .filter(|(field, _)| !provided.contains(field))
            .map(|(field, ty)| Candidate {
                kind: "field",
                name: field.clone(),
                detail: substitute_ty(ty, &def.params, &ty_args).to_string(),
                rank: 0,
            })
            .collect(),
    )
}

fn identifier_candidates(repaired: &Repaired, _scan: &CursorScan) -> Vec<Candidate> {
    const BUILTINS: &[(&str, &str)] = &[
        ("print", "builtin function"),
        ("println", "builtin function"),
        ("format", "builtin function"),
        ("assert", "builtin function"),
        ("abs", "builtin function"),
        ("min", "builtin function"),
        ("max", "builtin function"),
        ("clamp", "builtin function"),
        ("mod", "builtin function"),
        ("len", "builtin function"),
        ("table-entries", "builtin function"),
        ("new", "special form"),
        ("copy", "special form"),
        ("clone", "special form"),
        ("transmute", "special form"),
        ("transmute/deep", "special form"),
        ("append", "special form"),
        ("map", "special form"),
        ("invalidate", "special form"),
        ("escape", "special form"),
        ("escape/deep", "special form"),
        ("as", "special form"),
        ("cstr", "special form"),
        ("ffi-copy", "special form"),
        ("+", "operator"),
        ("-", "operator"),
        ("*", "operator"),
        ("/", "operator"),
        ("%", "operator"),
        ("<", "operator"),
        ("<=", "operator"),
        (">", "operator"),
        (">=", "operator"),
        ("=", "operator"),
        ("not=", "operator"),
    ];
    const KEYWORDS: &[&str] = &[
        "if", "else", "while", "match", "end", "fn", "region", "subregion", "using",
        "owning", "consume", "mut", "type", "union", "enum", "extern", "import",
        "test", "true", "false", "null", "fail", "and", "or", "not",
    ];
    let mut out = Vec::new();
    let offset = repaired.marker_start;
    let tokens = lex(&repaired.source).unwrap_or_default();
    let bindings = collect_bindings(&repaired.raw, &repaired.checked, &tokens);
    let mut seen_locals: HashMap<&str, usize> = HashMap::new();
    for (index, binding) in bindings.iter().enumerate() {
        if binding.decl.end > offset
            || offset < binding.scope_start
            || offset > binding.scope_end
        {
            continue;
        }
        let replace = seen_locals.get(binding.name.as_str()).map_or(true, |&current| {
            let current = &bindings[current];
            binding.scope_start > current.scope_start
                || (binding.scope_start == current.scope_start
                    && binding.decl.start > current.decl.start)
        });
        if replace {
            seen_locals.insert(binding.name.as_str(), index);
        }
    }
    for index in seen_locals.values() {
        let binding = &bindings[*index];
        out.push(Candidate {
            kind: "variable",
            name: binding.name.clone(),
            detail: binding
                .ty
                .clone()
                .unwrap_or_else(|| "variable".to_string()),
            rank: 0,
        });
    }
    for item in &repaired.raw.items {
        match &item.kind {
            ItemKind::Import { path, alias } => out.push(Candidate {
                kind: "module",
                name: alias.clone(),
                detail: format!("import \"{path}\""),
                rank: 1,
            }),
            ItemKind::Let { name, .. } => {
                if name.contains(COMPLETE_MARKER) {
                    continue;
                }
                let detail = repaired
                    .checked
                    .values
                    .get(name)
                    .map(|def| format_sig(name, def))
                    .unwrap_or_else(|| "const".to_string());
                out.push(Candidate {
                    kind: "const",
                    name: name.clone(),
                    detail,
                    rank: 1,
                });
            }
            ItemKind::Fn { name, .. } => {
                if name.contains(COMPLETE_MARKER) {
                    continue;
                }
                let detail = repaired
                    .checked
                    .values
                    .get(name)
                    .map(|def| format_sig(name, def))
                    .unwrap_or_else(|| "fn".to_string());
                out.push(Candidate {
                    kind: "fn",
                    name: name.clone(),
                    detail,
                    rank: 1,
                });
            }
            ItemKind::Extern { name, .. } => {
                if name.contains(COMPLETE_MARKER) {
                    continue;
                }
                let detail = find_extern_key(&repaired.checked, name)
                    .and_then(|key| repaired.checked.externs.get(&key))
                    .map(|def| format_extern(name, def))
                    .unwrap_or_else(|| "extern".to_string());
                out.push(Candidate {
                    kind: "extern",
                    name: name.clone(),
                    detail,
                    rank: 1,
                });
            }
            ItemKind::Type { head, .. }
            | ItemKind::Union { head, .. }
            | ItemKind::Enum { head, .. } => {
                if head.name.contains(COMPLETE_MARKER) {
                    continue;
                }
                let kind = match &item.kind {
                    ItemKind::Type { .. } => "type",
                    ItemKind::Union { .. } => "union",
                    _ => "enum",
                };
                let detail = repaired
                    .checked
                    .types
                    .get(&head.name)
                    .map(|def| format_type_summary(&head.name, def))
                    .unwrap_or_else(|| kind.to_string());
                out.push(Candidate {
                    kind,
                    name: head.name.clone(),
                    detail,
                    rank: 2,
                });
            }
            ItemKind::Test { .. } => {}
        }
    }
    for (name, detail) in BUILTINS {
        let kind = match *detail {
            "operator" => "operator",
            "special form" => "special",
            _ => "builtin",
        };
        out.push(Candidate {
            kind,
            name: (*name).to_string(),
            detail: (*detail).to_string(),
            rank: 3,
        });
    }
    for name in KEYWORDS {
        out.push(Candidate {
            kind: "keyword",
            name: (*name).to_string(),
            detail: "keyword".to_string(),
            rank: 4,
        });
    }
    out
}
