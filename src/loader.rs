use crate::ast::*;
use crate::parser::parse;
use crate::span::{Error, Span};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct LoadedFile {
    pub path: PathBuf,
    pub start: usize,
    pub source: String,
    pub entry: bool,
}

impl LoadedFile {
    pub fn end(&self) -> usize {
        self.start + self.source.len()
    }
}

#[derive(Clone, Debug)]
pub struct Loaded {
    pub program: Program,
    pub files: Vec<LoadedFile>,
    pub errors: Vec<Error>,
}

pub fn load_file(path: &Path) -> Result<Program, Vec<Error>> {
    let loaded = load_file_with_sources(path, None, &HashMap::new());
    if loaded.errors.is_empty() {
        Ok(loaded.program)
    } else {
        Err(loaded.errors)
    }
}

pub fn load_file_with_sources(
    path: &Path,
    entry_source: Option<String>,
    overlays: &HashMap<PathBuf, String>,
) -> Loaded {
    let source = match entry_source {
        Some(source) => source,
        None => match fs::read_to_string(path) {
            Ok(source) => source,
            Err(error) => {
                return Loaded {
                    program: Program { items: Vec::new() },
                    files: Vec::new(),
                    errors: vec![Error::new(
                        format!("{}: {error}", path.display()),
                        Span::new(0, 0, 1, 1),
                    )],
                };
            }
        },
    };
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let root = canonical
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut loader = Loader {
        root,
        states: HashMap::new(),
        aliases: HashMap::new(),
        modules: Vec::new(),
        order: Vec::new(),
        files: Vec::new(),
        errors: Vec::new(),
        next_offset: 0,
        overlays,
    };
    loader.visit(&canonical, true, Some(source), Span::new(0, 0, 1, 1));
    let mut items = Vec::new();
    for index in loader.order {
        let module = loader.modules[index].take().expect("module slot");
        let mut items_out = qualify_program(
            module.canonical.as_deref(),
            module.imports,
            module.program,
            &mut loader.errors,
        );
        items.append(&mut items_out);
    }
    loader.files.sort_by_key(|file| file.start);
    Loaded {
        program: Program { items },
        files: loader.files,
        errors: loader.errors,
    }
}

enum VisitState {
    Loading,
    Done(usize),
}

struct Module {
    canonical: Option<String>,
    imports: HashMap<String, String>,
    program: Program,
}

struct Loader<'a> {
    root: PathBuf,
    states: HashMap<PathBuf, VisitState>,
    aliases: HashMap<String, PathBuf>,
    modules: Vec<Option<Module>>,
    order: Vec<usize>,
    files: Vec<LoadedFile>,
    errors: Vec<Error>,
    next_offset: usize,
    overlays: &'a HashMap<PathBuf, String>,
}

impl Loader<'_> {
    fn visit(
        &mut self,
        path: &Path,
        is_entry: bool,
        source: Option<String>,
        span: Span,
    ) -> Option<usize> {
        if let Some(state) = self.states.get(path) {
            return match state {
                VisitState::Loading => {
                    self.errors
                        .push(Error::new("module import cycle", span));
                    None
                }
                VisitState::Done(index) => Some(*index),
            };
        }
        let canonical = if is_entry {
            None
        } else {
            Some(module_canonical(path))
        };
        if let Some(name) = &canonical {
            if let Some(existing) = self.aliases.get(name) {
                if existing != path {
                    self.errors.push(Error::new(
                        format!(
                            "module `{name}` is already imported from {}",
                            existing.display()
                        ),
                        span,
                    ));
                    return None;
                }
            }
        }
        let source = match source {
            Some(source) => source,
            None => match self.read_source(path) {
                Ok(source) => source,
                Err(error) => {
                    self.errors.push(Error::new(
                        format!("{}: {error}", path.display()),
                        span,
                    ));
                    return None;
                }
            },
        };
        let base = self.next_offset;
        self.next_offset += source.len() + 1;
        self.files.push(LoadedFile {
            path: path.to_path_buf(),
            start: base,
            source: source.clone(),
            entry: is_entry,
        });
        let mut program = match parse(&source) {
            Ok(program) => program,
            Err(mut error) => {
                error.span.start += base;
                error.span.end += base;
                self.errors.push(error);
                return None;
            }
        };
        shift_program(&mut program, base);
        validate_reserved_program(&program, &mut self.errors);
        if let Some(name) = &canonical {
            self.aliases.insert(name.clone(), path.to_path_buf());
        }
        self.states.insert(path.to_path_buf(), VisitState::Loading);

        let imports: Vec<(String, String, Span)> = program
            .items
            .iter()
            .filter_map(|item| match &item.kind {
                ItemKind::Import { path, alias } => {
                    Some((path.clone(), alias.clone(), item.span))
                }
                _ => None,
            })
            .collect();
        let mut seen_imports = HashSet::new();
        let mut import_map = HashMap::new();
        for (import, local_alias, import_span) in imports {
            if !seen_imports.insert(local_alias.clone()) {
                self.errors.push(Error::new(
                    format!("module `{local_alias}` is already imported"),
                    import_span,
                ));
                continue;
            }
            let Some(resolved) = self.resolve_import(path, &import) else {
                self.errors.push(Error::new(
                    format!("module `{import}` not found"),
                    import_span,
                ));
                continue;
            };
            let target = module_canonical(&resolved);
            import_map.insert(local_alias, target);
            self.visit(&resolved, false, None, import_span);
        }

        let index = self.modules.len();
        self.modules.push(Some(Module {
            canonical,
            imports: import_map,
            program,
        }));
        self.states
            .insert(path.to_path_buf(), VisitState::Done(index));
        self.order.push(index);
        Some(index)
    }

    fn read_source(&self, path: &Path) -> std::io::Result<String> {
        match self.overlays.get(path) {
            Some(source) => Ok(source.clone()),
            None => fs::read_to_string(path),
        }
    }

    fn resolve_import(&self, from: &Path, import: &str) -> Option<PathBuf> {
        let raw = Path::new(import);
        let relative = if raw.extension().and_then(|ext| ext.to_str()) == Some("mk") {
            raw.to_path_buf()
        } else {
            PathBuf::from(format!("{import}.mk"))
        };
        let from_dir = from.parent().unwrap_or_else(|| Path::new("."));
        let mut candidates = Vec::new();
        candidates.push(from_dir.join(&relative));
        for ancestor in from_dir.ancestors().skip(1) {
            candidates.push(ancestor.join(&relative));
        }
        candidates.push(self.root.join(&relative));
        if let Ok(cwd) = env::current_dir() {
            candidates.push(cwd.join(&relative));
        }
        candidates.push(crate::runtime_root().join(&relative));
        for candidate in candidates {
            if candidate.is_file() {
                return Some(fs::canonicalize(&candidate).unwrap_or(candidate));
            }
        }
        None
    }
}

fn validate_reserved_name(name: &str, span: Span, errors: &mut Vec<Error>) {
    if crate::check::is_reserved_name(name) {
        errors.push(Error::new(
            format!("`{name}` is reserved and cannot be defined or bound"),
            span,
        ));
    }
}

fn validate_reserved_program(program: &Program, errors: &mut Vec<Error>) {
    for item in &program.items {
        match &item.kind {
            ItemKind::Import { alias, .. } => {
                validate_reserved_name(alias, item.span, errors);
            }
            ItemKind::Let { name, value } => {
                validate_reserved_name(name, item.span, errors);
                validate_reserved_expr(value, errors);
            }
            ItemKind::Fn { name, params, body } => {
                validate_reserved_name(name, item.span, errors);
                validate_reserved_params(params, errors);
                validate_reserved_block(body, errors);
            }
            ItemKind::Type { head, body } => {
                validate_reserved_name(&head.name, item.span, errors);
                for param in &head.params {
                    validate_reserved_name(param, item.span, errors);
                }
                let _ = body;
            }
            ItemKind::Union { head, variants } => {
                validate_reserved_name(&head.name, item.span, errors);
                for param in &head.params {
                    validate_reserved_name(param, item.span, errors);
                }
                let _ = variants;
            }
            ItemKind::Enum { head, variants } => {
                validate_reserved_name(&head.name, item.span, errors);
                for param in &head.params {
                    validate_reserved_name(param, item.span, errors);
                }
                let _ = variants;
            }
            ItemKind::Extern { name, params, .. } => {
                validate_reserved_name(name, item.span, errors);
                validate_reserved_params(params, errors);
            }
            ItemKind::Test { body, .. } => {
                validate_reserved_block(body, errors);
            }
        }
    }
}

fn validate_reserved_params(params: &[Param], errors: &mut Vec<Error>) {
    for param in params {
        validate_reserved_name(&param.name, param.span, errors);
    }
}

fn validate_reserved_block(block: &Block, errors: &mut Vec<Error>) {
    for stmt in &block.stmts {
        validate_reserved_stmt(stmt, errors);
    }
}

fn validate_reserved_stmt(stmt: &Stmt, errors: &mut Vec<Error>) {
    match &stmt.kind {
        StmtKind::Let { name, value, .. } => {
            validate_reserved_name(name, stmt.span, errors);
            validate_reserved_expr(value, errors);
        }
        StmtKind::Assign { target, value } => {
            validate_reserved_expr(target, errors);
            validate_reserved_expr(value, errors);
        }
        StmtKind::Expr(expr) => validate_reserved_expr(expr, errors),
    }
}

fn validate_reserved_pattern(pattern: &Pattern, errors: &mut Vec<Error>) {
    match &pattern.kind {
        PatternKind::Bind(name) => validate_reserved_name(name, pattern.span, errors),
        PatternKind::Variant { fields, .. } => {
            for field in fields {
                validate_reserved_pattern(field, errors);
            }
        }
        PatternKind::Wildcard => {}
    }
}

fn validate_reserved_expr(expr: &Expr, errors: &mut Vec<Error>) {
    match &expr.kind {
        ExprKind::Field { target, .. } => {
            validate_reserved_expr(target, errors);
        }
        ExprKind::Variant { payload, .. } => {
            for arg in payload {
                validate_reserved_expr(arg, errors);
            }
        }
        ExprKind::Call { callee, args } => {
            validate_reserved_expr(callee, errors);
            for arg in args {
                validate_reserved_expr(arg, errors);
            }
        }
        ExprKind::ExternCall { args, .. } => {
            for arg in args {
                validate_reserved_expr(arg, errors);
            }
        }
        ExprKind::Index { target, index } => {
            validate_reserved_expr(target, errors);
            validate_reserved_expr(index, errors);
        }
        ExprKind::Slice { target, start, end } => {
            validate_reserved_expr(target, errors);
            if let Some(start) = start {
                validate_reserved_expr(start, errors);
            }
            if let Some(end) = end {
                validate_reserved_expr(end, errors);
            }
        }
        ExprKind::NamedFields(fields) => {
            for (_, value) in fields {
                validate_reserved_expr(value, errors);
            }
        }
        ExprKind::List(values) => {
            for value in values {
                validate_reserved_expr(value, errors);
            }
        }
        ExprKind::Or { value, fallback } => {
            validate_reserved_expr(value, errors);
            validate_reserved_expr(fallback, errors);
        }
        ExprKind::If { branches, otherwise } => {
            for branch in branches {
                validate_reserved_expr(&branch.cond, errors);
                validate_reserved_block(&branch.body, errors);
            }
            if let Some(otherwise) = otherwise {
                validate_reserved_block(otherwise, errors);
            }
        }
        ExprKind::While { cond, body } => {
            validate_reserved_expr(cond, errors);
            validate_reserved_block(body, errors);
        }
        ExprKind::Match { value, arms } => {
            validate_reserved_expr(value, errors);
            for arm in arms {
                validate_reserved_pattern(&arm.pattern, errors);
                validate_reserved_block(&arm.body, errors);
            }
        }
        ExprKind::Region { body, .. } | ExprKind::Subregion { body, .. } => {
            validate_reserved_block(body, errors);
        }
        ExprKind::Using { target, body } => {
            validate_reserved_expr(target, errors);
            validate_reserved_block(body, errors);
        }
        ExprKind::Fn { params, body } => {
            validate_reserved_params(params, errors);
            validate_reserved_block(body, errors);
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Char(_)
        | ExprKind::Bool(_)
        | ExprKind::Null
        | ExprKind::Name(_)
        | ExprKind::Type(_)
        | ExprKind::Fail => {}
    }
}

fn module_alias(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn module_canonical(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| module_alias(&path.display().to_string()))
}

struct Qualifier {
    alias: Option<String>,
    module_key: String,
    own_types: HashSet<String>,
    own_values: HashSet<String>,
    own_externs: HashMap<String, String>,
    imports: HashMap<String, String>,
    scopes: Vec<HashSet<String>>,
    type_params: HashSet<String>,
}

fn qualify_program(
    alias: Option<&str>,
    imports: HashMap<String, String>,
    program: Program,
    errors: &mut Vec<Error>,
) -> Vec<Item> {
    let mut own_types = HashSet::new();
    let mut own_values = HashSet::new();
    let mut own_externs = HashMap::new();
    let module_key = alias.unwrap_or("$entry").to_string();
    for item in &program.items {
        match &item.kind {
            ItemKind::Import { .. } => {}
            ItemKind::Let { name, .. } | ItemKind::Fn { name, .. } => {
                own_values.insert(name.clone());
            }
            ItemKind::Type { head, .. }
            | ItemKind::Union { head, .. }
            | ItemKind::Enum { head, .. } => {
                own_types.insert(head.name.clone());
            }
            ItemKind::Extern { name, .. } => {
                own_externs
                    .entry(name.clone())
                    .or_insert_with(|| format!("extern#{module_key}#{name}"));
            }
            ItemKind::Test { .. } => {}
        }
    }
    let mut seen_externs = HashSet::new();
    for item in &program.items {
        let ItemKind::Extern { name, .. } = &item.kind else {
            continue;
        };
        if !seen_externs.insert(name.clone()) {
            errors.push(Error::new(format!("duplicate extern `{name}`"), item.span));
        }
        if own_values.contains(name) || own_types.contains(name) {
            errors.push(Error::new(
                format!("`{name}` is already declared as an ordinary definition, not an extern"),
                item.span,
            ));
        }
    }
    let mut qualifier = Qualifier {
        alias: alias.map(str::to_string),
        module_key: module_key.clone(),
        own_types,
        own_values,
        own_externs,
        imports,
        scopes: Vec::new(),
        type_params: HashSet::new(),
    };
    let mut out = Vec::new();
    for item in program.items {
        let Item {
            annotations,
            module: _,
            kind,
            span,
        } = item;
        if matches!(kind, ItemKind::Import { .. }) {
            continue;
        }
        let module = Some(module_key.clone());
        match kind {
            ItemKind::Import { .. } => unreachable!(),
            ItemKind::Extern {
                name,
                symbol,
                params,
            } => {
                qualifier.scopes.clear();
                qualifier.type_params.clear();
                let annotations = annotations
                    .into_iter()
                    .map(|ty| qualifier.rewrite_type(ty))
                    .collect();
                let name = format!("extern#{}#{}", qualifier.module_key, name);
                out.push(Item {
                    annotations,
                    module,
                    kind: ItemKind::Extern {
                        name,
                        symbol,
                        params,
                    },
                    span,
                });
            }
            ItemKind::Let { name, value } => {
                qualifier.scopes.clear();
                qualifier.type_params.clear();
                let annotations = annotations
                    .into_iter()
                    .map(|ty| qualifier.rewrite_type(ty))
                    .collect();
                let value = qualifier.rewrite_expr(value);
                let name = qualifier.qualify_value(&name);
                out.push(Item {
                    annotations,
                    module,
                    kind: ItemKind::Let { name, value },
                    span,
                });
            }
            ItemKind::Fn { name, params, body } => {
                let type_params = function_type_params(&annotations, &params);
                qualifier.scopes.clear();
                qualifier.type_params = type_params;
                qualifier.scopes.push(params.iter().map(|p| p.name.clone()).collect());
                let annotations = annotations
                    .into_iter()
                    .map(|ty| qualifier.rewrite_type(ty))
                    .collect();
                let body = qualifier.rewrite_block(body);
                let name = qualifier.qualify_value(&name);
                qualifier.scopes.clear();
                qualifier.type_params.clear();
                out.push(Item {
                    annotations,
                    module,
                    kind: ItemKind::Fn { name, params, body },
                    span,
                });
            }
            ItemKind::Type { head, body } => {
                qualifier.scopes.clear();
                qualifier.type_params = head.params.iter().cloned().collect();
                let body = match body {
                    TypeBody::Fields(fields) => TypeBody::Fields(
                        fields
                            .into_iter()
                            .map(|Field { name, ty }| Field {
                                name,
                                ty: qualifier.rewrite_type(ty),
                            })
                            .collect(),
                    ),
                    TypeBody::Fn { params, ret } => TypeBody::Fn {
                        params: params
                            .into_iter()
                            .map(|ty| qualifier.rewrite_type(ty))
                            .collect(),
                        ret: Box::new(qualifier.rewrite_type(*ret)),
                    },
                };
                let name = qualifier.qualify_type(&head.name);
                qualifier.type_params.clear();
                out.push(Item {
                    annotations,
                    module,
                    kind: ItemKind::Type {
                        head: TypeHead {
                            name,
                            params: head.params,
                            owning: head.owning,
                        },
                        body,
                    },
                    span,
                });
            }
            ItemKind::Union { head, variants } => {
                qualifier.scopes.clear();
                qualifier.type_params = head.params.iter().cloned().collect();
                let variants = variants
                    .into_iter()
                    .map(|Variant { name, payload }| Variant {
                        name,
                        payload: payload.map(|ty| qualifier.rewrite_type(ty)),
                    })
                    .collect();
                let name = qualifier.qualify_type(&head.name);
                qualifier.type_params.clear();
                out.push(Item {
                    annotations,
                    module,
                    kind: ItemKind::Union {
                        head: TypeHead {
                            name,
                            params: head.params,
                            owning: head.owning,
                        },
                        variants,
                    },
                    span,
                });
            }
            ItemKind::Enum { head, variants } => {
                let name = qualifier.qualify_type(&head.name);
                out.push(Item {
                    annotations,
                    module,
                    kind: ItemKind::Enum {
                        head: TypeHead {
                            name,
                            params: head.params,
                            owning: head.owning,
                        },
                        variants,
                    },
                    span,
                });
            }
            ItemKind::Test { name, body } => {
                qualifier.scopes.clear();
                qualifier.type_params.clear();
                let body = qualifier.rewrite_block(body);
                out.push(Item {
                    annotations,
                    module,
                    kind: ItemKind::Test { name, body },
                    span,
                });
            }
        }
    }
    out
}

fn function_type_params(annotations: &[TypeExpr], params: &[Param]) -> HashSet<String> {
    let mut out = HashSet::new();
    for annotation in annotations {
        let TypeExprKind::Apply { name, args } = &annotation.kind else {
            continue;
        };
        if args.len() != 1 {
            continue;
        }
        if matches!(&args[0].kind, TypeExprKind::Name(word) if word == "type")
            && params.iter().any(|param| &param.name == name)
        {
            out.insert(name.clone());
        }
    }
    out
}

impl Qualifier {
    fn qualify_type(&self, name: &str) -> String {
        if let Some((root, rest)) = name.split_once('.') {
            if let Some(canonical) = self.imports.get(root) {
                return format!("{canonical}.{rest}");
            }
        }
        if let Some(alias) = &self.alias {
            if !name.contains('.')
                && self.own_types.contains(name)
                && !self.type_params.contains(name)
            {
                return format!("{alias}.{name}");
            }
        }
        name.to_string()
    }

    fn qualify_value(&self, name: &str) -> String {
        if let Some(alias) = &self.alias {
            if !name.contains('.') && self.own_values.contains(name) {
                return format!("{alias}.{name}");
            }
        }
        name.to_string()
    }

    fn qualify_expr_name(&self, name: &str) -> String {
        if self.own_values.contains(name) {
            self.qualify_value(name)
        } else if self.own_types.contains(name) && !self.type_params.contains(name) {
            self.qualify_type(name)
        } else {
            name.to_string()
        }
    }

    fn is_local(&self, name: &str) -> bool {
        self.scopes.iter().rev().any(|scope| scope.contains(name))
    }

    fn rewrite_type(&mut self, ty: TypeExpr) -> TypeExpr {
        let span = ty.span;
        let kind = match ty.kind {
            TypeExprKind::Name(name) => TypeExprKind::Name(self.qualify_type(&name)),
            TypeExprKind::Slice(inner) => {
                TypeExprKind::Slice(Box::new(self.rewrite_type(*inner)))
            }
            TypeExprKind::Growable(inner) => {
                TypeExprKind::Growable(Box::new(self.rewrite_type(*inner)))
            }
            TypeExprKind::Fixed { len, elem } => TypeExprKind::Fixed {
                len,
                elem: Box::new(self.rewrite_type(*elem)),
            },
            TypeExprKind::Apply { name, args } => TypeExprKind::Apply {
                name: self.qualify_type(&name),
                args: args
                    .into_iter()
                    .map(|arg| self.rewrite_type(arg))
                    .collect(),
            },
        };
        TypeExpr { kind, span }
    }

    fn rewrite_expr(&mut self, expr: Expr) -> Expr {
        let span = expr.span;
        let kind = match expr.kind {
            ExprKind::Int(value) => ExprKind::Int(value),
            ExprKind::Float(value) => ExprKind::Float(value),
            ExprKind::Str(value) => ExprKind::Str(value),
            ExprKind::Char(value) => ExprKind::Char(value),
            ExprKind::Bool(value) => ExprKind::Bool(value),
            ExprKind::Null => ExprKind::Null,
            ExprKind::Name(name) => {
                if self.is_local(&name) {
                    ExprKind::Name(name)
                } else {
                    ExprKind::Name(self.qualify_expr_name(&name))
                }
            }
            ExprKind::Field { target, name } => {
                if let ExprKind::Name(root) = &target.kind {
                    if !self.is_local(root) {
                        if let Some(canonical) = self.imports.get(root) {
                            return Expr {
                                kind: ExprKind::Name(format!("{canonical}.{name}")),
                                span,
                            };
                        }
                    }
                }
                ExprKind::Field {
                    target: Box::new(self.rewrite_expr(*target)),
                    name,
                }
            }
            ExprKind::Variant { name, payload } => ExprKind::Variant {
                name,
                payload: payload
                    .into_iter()
                    .map(|arg| self.rewrite_expr(arg))
                    .collect(),
            },
            ExprKind::Call { callee, args } => {
                if let ExprKind::Name(name) = &callee.kind {
                    if !self.is_local(name) {
                        if let Some(qualified) = self.own_externs.get(name).cloned() {
                            return Expr {
                                kind: ExprKind::ExternCall {
                                    name: qualified,
                                    args: args
                                        .into_iter()
                                        .map(|arg| self.rewrite_expr(arg))
                                        .collect(),
                                },
                                span,
                            };
                        }
                    }
                }
                ExprKind::Call {
                    callee: Box::new(self.rewrite_expr(*callee)),
                    args: args
                        .into_iter()
                        .map(|arg| self.rewrite_expr(arg))
                        .collect(),
                }
            }
            ExprKind::ExternCall { name, args } => ExprKind::ExternCall {
                name,
                args: args
                    .into_iter()
                    .map(|arg| self.rewrite_expr(arg))
                    .collect(),
            },
            ExprKind::Index { target, index } => ExprKind::Index {
                target: Box::new(self.rewrite_expr(*target)),
                index: Box::new(self.rewrite_expr(*index)),
            },
            ExprKind::Slice { target, start, end } => ExprKind::Slice {
                target: Box::new(self.rewrite_expr(*target)),
                start: start.map(|expr| Box::new(self.rewrite_expr(*expr))),
                end: end.map(|expr| Box::new(self.rewrite_expr(*expr))),
            },
            ExprKind::Type(ty) => ExprKind::Type(self.rewrite_type(ty)),
            ExprKind::NamedFields(fields) => ExprKind::NamedFields(
                fields
                    .into_iter()
                    .map(|(name, value)| (name, self.rewrite_expr(value)))
                    .collect(),
            ),
            ExprKind::List(values) => ExprKind::List(
                values
                    .into_iter()
                    .map(|value| self.rewrite_expr(value))
                    .collect(),
            ),
            ExprKind::Or { value, fallback } => ExprKind::Or {
                value: Box::new(self.rewrite_expr(*value)),
                fallback: Box::new(self.rewrite_expr(*fallback)),
            },
            ExprKind::Fail => ExprKind::Fail,
            ExprKind::If {
                branches,
                otherwise,
            } => {
                let mut out = Vec::with_capacity(branches.len());
                for IfBranch { cond, body } in branches {
                    out.push(IfBranch {
                        cond: self.rewrite_expr(cond),
                        body: self.rewrite_block(body),
                    });
                }
                ExprKind::If {
                    branches: out,
                    otherwise: otherwise.map(|block| self.rewrite_block(block)),
                }
            }
            ExprKind::While { cond, body } => ExprKind::While {
                cond: Box::new(self.rewrite_expr(*cond)),
                body: self.rewrite_block(body),
            },
            ExprKind::Match { value, arms } => {
                let value = Box::new(self.rewrite_expr(*value));
                let mut out = Vec::with_capacity(arms.len());
                for MatchArm { pattern, body } in arms {
                    let scope = HashSet::new();
                    self.scopes.push(scope);
                    self.bind_pattern(&pattern);
                    let body = self.rewrite_block(body);
                    self.scopes.pop();
                    out.push(MatchArm { pattern, body });
                }
                ExprKind::Match {
                    value,
                    arms: out,
                }
            }
            ExprKind::Region { name, body } => ExprKind::Region {
                name,
                body: self.rewrite_block(body),
            },
            ExprKind::Subregion { name, body } => ExprKind::Subregion {
                name,
                body: self.rewrite_block(body),
            },
            ExprKind::Using { target, body } => ExprKind::Using {
                target: Box::new(self.rewrite_expr(*target)),
                body: self.rewrite_block_in_place(body),
            },
            ExprKind::Fn { params, body } => {
                let scope = params.iter().map(|p| p.name.clone()).collect();
                self.scopes.push(scope);
                let body = self.rewrite_block(body);
                self.scopes.pop();
                ExprKind::Fn { params, body }
            }
        };
        Expr { kind, span }
    }

    fn bind_pattern(&mut self, pattern: &Pattern) {
        match &pattern.kind {
            PatternKind::Wildcard => {}
            PatternKind::Bind(name) => {
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(name.clone());
                }
            }
            PatternKind::Variant { fields, .. } => {
                for field in fields {
                    self.bind_pattern(field);
                }
            }
        }
    }

    fn rewrite_block(&mut self, block: Block) -> Block {
        self.scopes.push(HashSet::new());
        let block = self.rewrite_block_in_place(block);
        self.scopes.pop();
        block
    }

    fn rewrite_block_in_place(&mut self, block: Block) -> Block {
        let span = block.span;
        let stmts = block
            .stmts
            .into_iter()
            .map(|stmt| self.rewrite_stmt(stmt))
            .collect();
        Block { stmts, span }
    }

    fn rewrite_stmt(&mut self, stmt: Stmt) -> Stmt {
        let Stmt {
            annotations,
            kind,
            span,
        } = stmt;
        let annotations = annotations
            .into_iter()
            .map(|ty| self.rewrite_type(ty))
            .collect();
        let kind = match kind {
            StmtKind::Let {
                name,
                mutable,
                value,
            } => {
                let value = self.rewrite_expr(value);
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(name.clone());
                }
                StmtKind::Let {
                    name,
                    mutable,
                    value,
                }
            }
            StmtKind::Assign { target, value } => StmtKind::Assign {
                target: self.rewrite_expr(target),
                value: self.rewrite_expr(value),
            },
            StmtKind::Expr(expr) => StmtKind::Expr(self.rewrite_expr(expr)),
        };
        Stmt {
            annotations,
            kind,
            span,
        }
    }
}

fn shift_span(span: &mut Span, base: usize) {
    span.start += base;
    span.end += base;
}

fn shift_type(ty: &mut TypeExpr, base: usize) {
    shift_span(&mut ty.span, base);
    match &mut ty.kind {
        TypeExprKind::Name(_) => {}
        TypeExprKind::Slice(inner) => shift_type(inner, base),
        TypeExprKind::Growable(inner) => shift_type(inner, base),
        TypeExprKind::Fixed { elem, .. } => shift_type(elem, base),
        TypeExprKind::Apply { args, .. } => {
            for arg in args {
                shift_type(arg, base);
            }
        }
    }
}

fn shift_expr(expr: &mut Expr, base: usize) {
    shift_span(&mut expr.span, base);
    match &mut expr.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Char(_)
        | ExprKind::Bool(_)
        | ExprKind::Null
        | ExprKind::Name(_)
        | ExprKind::Fail => {}
        ExprKind::Field { target, .. } => shift_expr(target, base),
        ExprKind::Variant { payload, .. } => {
            for arg in payload {
                shift_expr(arg, base);
            }
        }
        ExprKind::Call { callee, args } => {
            shift_expr(callee, base);
            for arg in args {
                shift_expr(arg, base);
            }
        }
        ExprKind::ExternCall { args, .. } => {
            for arg in args {
                shift_expr(arg, base);
            }
        }
        ExprKind::Index { target, index } => {
            shift_expr(target, base);
            shift_expr(index, base);
        }
        ExprKind::Slice { target, start, end } => {
            shift_expr(target, base);
            if let Some(start) = start {
                shift_expr(start, base);
            }
            if let Some(end) = end {
                shift_expr(end, base);
            }
        }
        ExprKind::Type(ty) => shift_type(ty, base),
        ExprKind::NamedFields(fields) => {
            for (_, value) in fields {
                shift_expr(value, base);
            }
        }
        ExprKind::List(values) => {
            for value in values {
                shift_expr(value, base);
            }
        }
        ExprKind::Or { value, fallback } => {
            shift_expr(value, base);
            shift_expr(fallback, base);
        }
        ExprKind::If {
            branches,
            otherwise,
        } => {
            for branch in branches {
                shift_expr(&mut branch.cond, base);
                shift_block(&mut branch.body, base);
            }
            if let Some(block) = otherwise {
                shift_block(block, base);
            }
        }
        ExprKind::While { cond, body } => {
            shift_expr(cond, base);
            shift_block(body, base);
        }
        ExprKind::Match { value, arms } => {
            shift_expr(value, base);
            for arm in arms {
                shift_pattern(&mut arm.pattern, base);
                shift_block(&mut arm.body, base);
            }
        }
        ExprKind::Region { body, .. } | ExprKind::Subregion { body, .. } => {
            shift_block(body, base);
        }
        ExprKind::Using { target, body } => {
            shift_expr(target, base);
            shift_block(body, base);
        }
        ExprKind::Fn { params, body } => {
            for param in params {
                shift_span(&mut param.span, base);
            }
            shift_block(body, base);
        }
    }
}

fn shift_pattern(pattern: &mut Pattern, base: usize) {
    shift_span(&mut pattern.span, base);
    if let PatternKind::Variant { fields, .. } = &mut pattern.kind {
        for field in fields {
            shift_pattern(field, base);
        }
    }
}

fn shift_block(block: &mut Block, base: usize) {
    shift_span(&mut block.span, base);
    for stmt in &mut block.stmts {
        shift_span(&mut stmt.span, base);
        for annotation in &mut stmt.annotations {
            shift_type(annotation, base);
        }
        match &mut stmt.kind {
            StmtKind::Let { value, .. } => shift_expr(value, base),
            StmtKind::Assign { target, value } => {
                shift_expr(target, base);
                shift_expr(value, base);
            }
            StmtKind::Expr(expr) => shift_expr(expr, base),
        }
    }
}

fn shift_program(program: &mut Program, base: usize) {
    for item in &mut program.items {
        shift_span(&mut item.span, base);
        for annotation in &mut item.annotations {
            shift_type(annotation, base);
        }
        match &mut item.kind {
            ItemKind::Import { .. } => {}
            ItemKind::Extern { params, .. } => {
                for param in params {
                    shift_span(&mut param.span, base);
                }
            }
            ItemKind::Let { value, .. } => shift_expr(value, base),
            ItemKind::Fn { params, body, .. } => {
                for param in params {
                    shift_span(&mut param.span, base);
                }
                shift_block(body, base);
            }
            ItemKind::Type { body, .. } => match body {
                TypeBody::Fields(fields) => {
                    for field in fields {
                        shift_type(&mut field.ty, base);
                    }
                }
                TypeBody::Fn { params, ret } => {
                    for param in params {
                        shift_type(param, base);
                    }
                    shift_type(ret, base);
                }
            },
            ItemKind::Union { variants, .. } => {
                for variant in variants {
                    if let Some(payload) = &mut variant.payload {
                        shift_type(payload, base);
                    }
                }
            }
            ItemKind::Enum { .. } => {}
            ItemKind::Test { body, .. } => shift_block(body, base),
        }
    }
}
