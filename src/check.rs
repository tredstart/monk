use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

use crate::ast::*;
use crate::span::{Error, Span};
use crate::summary::{Origin, Summary};
use crate::template::{parse_template, TemplatePart};

pub fn check(program: &Program) -> Vec<Error> {
    Checker::new(program).run().0
}

pub fn check_typed(program: &Program) -> Result<Checked, Vec<Error>> {
    let (errors, checked) = Checker::new(program).run();
    if errors.is_empty() {
        Ok(checked)
    } else {
        Err(errors)
    }
}

pub fn check_all(program: &Program) -> (Vec<Error>, Checked) {
    Checker::new(program).run()
}

#[derive(Clone, Debug, Default)]
pub struct Checked {
    pub types: HashMap<String, TypeDef>,
    pub values: HashMap<String, ValueDef>,
    pub externs: HashMap<String, ExternDef>,
    pub expr_types: HashMap<Span, Ty>,
    pub binding_types: HashMap<Span, Ty>,
    pub pattern_types: HashMap<Span, Ty>,
    pub calls: HashMap<Span, CallInfo>,
}

#[derive(Clone, Debug)]
pub struct ExternDef {
    pub symbol: String,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub module: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Unknown,
    Void,
    Bool,
    Int(Int),
    IntLit,
    Float(Float),
    Ptr,
    Slice(Box<Ty>),
    Growable(Box<Ty>),
    Array(u64, Box<Ty>),
    Option(Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    Named(String, Vec<Ty>),
    Fn(Vec<Ty>, Box<Ty>),
    Closure(Vec<Ty>, Box<Ty>),
    Param(String),
    Generic(u32),
    Infer(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Int {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Float {
    F32,
    F64,
}

impl Int {
    pub(crate) fn bits(self) -> u32 {
        match self {
            Int::I8 | Int::U8 => 8,
            Int::I16 | Int::U16 => 16,
            Int::I32 | Int::U32 => 32,
            Int::I64 | Int::U64 => 64,
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Unknown => write!(f, "unknown"),
            Ty::Void => write!(f, "void"),
            Ty::Bool => write!(f, "bool"),
            Ty::Int(Int::I8) => write!(f, "i8"),
            Ty::Int(Int::I16) => write!(f, "i16"),
            Ty::Int(Int::I32) => write!(f, "i32"),
            Ty::Int(Int::I64) => write!(f, "i64"),
            Ty::Int(Int::U8) => write!(f, "u8"),
            Ty::Int(Int::U16) => write!(f, "u16"),
            Ty::Int(Int::U32) => write!(f, "u32"),
            Ty::Int(Int::U64) => write!(f, "u64"),
            Ty::IntLit => write!(f, "integer literal"),
            Ty::Float(Float::F32) => write!(f, "f32"),
            Ty::Float(Float::F64) => write!(f, "f64"),
            Ty::Ptr => write!(f, "ptr"),
            Ty::Slice(item) => write!(f, "[]{item}"),
            Ty::Growable(item) => write!(f, "[..]{item}"),
            Ty::Array(len, item) => write!(f, "[{len}]{item}"),
            Ty::Option(item) => write!(f, "(option {item})"),
            Ty::Result(ok, err) => write!(f, "(result {ok} {err})"),
            Ty::Named(name, args) if args.is_empty() => write!(f, "{name}"),
            Ty::Named(name, args) => {
                write!(f, "({name}")?;
                for arg in args {
                    write!(f, " {arg}")?;
                }
                write!(f, ")")
            }
            Ty::Fn(params, ret) => {
                write!(f, "(fn")?;
                for param in params {
                    write!(f, " {param}")?;
                }
                write!(f, " {ret})")
            }
            Ty::Closure(params, ret) => {
                write!(f, "(closure")?;
                for param in params {
                    write!(f, " {param}")?;
                }
                write!(f, " {ret})")
            }
            Ty::Param(name) => write!(f, "{name}"),
            Ty::Generic(id) => write!(f, "t{id}"),
            Ty::Infer(_) => write!(f, "_"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TypeDef {
    pub params: Vec<String>,
    pub owning: bool,
    pub shape: TypeShape,
}

#[derive(Clone, Debug)]
pub enum TypeShape {
    Product(Vec<(String, Ty)>),
    Union(Vec<(String, Option<Ty>)>),
    Enum(Vec<String>),
    Fn(Vec<Ty>, Ty),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum VariantOwner {
    Option,
    Result,
    Named(String),
}

#[derive(Clone, Debug)]
pub struct ValueDef {
    pub ty: Ty,
    pub sig: Option<FnSig>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReturnRegion {
    Main,
    Caller,
    Stack,
    Required(String),
}

#[derive(Clone, Debug)]
pub struct CallInfo {
    pub callee: Ty,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub type_args: Vec<(String, Ty)>,
    pub generic_args: Vec<(u32, Ty)>,
}

#[derive(Clone, Default)]
struct Infer {
    vars: Vec<Option<Ty>>,
    trail: Vec<(usize, Option<Ty>)>,
}

impl Infer {
    fn fresh(&mut self) -> Ty {
        let id = self.vars.len();
        self.vars.push(None);
        Ty::Infer(id as u32)
    }

    fn checkpoint(&self) -> usize {
        self.trail.len()
    }

    fn whnf(&self, ty: &Ty) -> Ty {
        let mut ty = ty.clone();
        let mut steps = 0;
        while let Ty::Infer(id) = ty {
            let Some(Some(bound)) = self.vars.get(id as usize) else {
                break;
            };
            ty = bound.clone();
            steps += 1;
            if steps > self.vars.len() {
                break;
            }
        }
        ty
    }

    fn occurs(&self, id: u32, ty: &Ty) -> bool {
        match self.whnf(ty) {
            Ty::Infer(other) => other == id,
            Ty::Slice(item) | Ty::Growable(item) | Ty::Option(item) => self.occurs(id, &item),
            Ty::Array(_, item) => self.occurs(id, &item),
            Ty::Result(ok, err) => self.occurs(id, &ok) || self.occurs(id, &err),
            Ty::Named(_, args) => args.iter().any(|arg| self.occurs(id, arg)),
            Ty::Fn(params, ret) | Ty::Closure(params, ret) => {
                params.iter().any(|param| self.occurs(id, param)) || self.occurs(id, &ret)
            }
            _ => false,
        }
    }

    fn bind(&mut self, id: u32, ty: &Ty) -> bool {
        let ty = self.resolve(ty);
        if self.occurs(id, &ty) {
            return false;
        }
        let slot = &mut self.vars[id as usize];
        self.trail.push((id as usize, slot.clone()));
        *slot = Some(ty);
        true
    }

    fn rollback(&mut self, mark: usize) {
        while self.trail.len() > mark {
            let (id, old) = self.trail.pop().unwrap();
            self.vars[id] = old;
        }
    }

    fn resolve(&self, ty: &Ty) -> Ty {
        let ty = self.whnf(ty);
        match &ty {
            Ty::Slice(item) => Ty::Slice(Box::new(self.resolve(item))),
            Ty::Growable(item) => Ty::Growable(Box::new(self.resolve(item))),
            Ty::Array(len, item) => Ty::Array(*len, Box::new(self.resolve(item))),
            Ty::Option(item) => Ty::Option(Box::new(self.resolve(item))),
            Ty::Result(ok, err) => {
                Ty::Result(Box::new(self.resolve(ok)), Box::new(self.resolve(err)))
            }
            Ty::Named(name, args) => Ty::Named(
                name.clone(),
                args.iter().map(|arg| self.resolve(arg)).collect(),
            ),
            Ty::Fn(params, ret) => Ty::Fn(
                params.iter().map(|param| self.resolve(param)).collect(),
                Box::new(self.resolve(ret)),
            ),
            Ty::Closure(params, ret) => Ty::Closure(
                params.iter().map(|param| self.resolve(param)).collect(),
                Box::new(self.resolve(ret)),
            ),
            _ => ty,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FnSig {
    pub params: Vec<ParamTy>,
    pub consumes: Vec<bool>,
    pub ret: Ty,
    pub type_params: Vec<String>,
    pub ret_region: ReturnRegion,
    pub consume_marks: Vec<bool>,
    pub required_regions: BTreeSet<String>,
    pub param_names: Vec<String>,
    pub summary: crate::summary::Summary,
    pub ret_stack_taint: bool,
    pub ret_stack_copy: bool,
    pub ret_stack_fresh: bool,
}

#[derive(Clone, Debug)]
pub enum ParamTy {
    Value(Ty),
    Type(String),
}

type RegionId = usize;
const MAIN_REGION: RegionId = 0;
const CALL_REGION: RegionId = 1;
const STACK_REGION: RegionId = 2;
const CLOSURE_PARAM_ORIGIN: &str = "\0closure-param:";

#[derive(Clone)]
struct Var {
    ty: Ty,
    decl_span: Option<Span>,
    mutable: bool,
    consume: bool,
    creator: bool,
    alive: bool,
    dead: bool,
    unique: bool,
    home: RegionId,
    regions: Vec<RegionId>,
    storage: Option<RegionId>,
    refs: Vec<RegionId>,
    places: Vec<RegionId>,
    stored: Vec<RegionId>,
    field_places: HashMap<String, Vec<RegionId>>,
    field_sources: HashMap<String, Vec<String>>,
    elem_places: Vec<RegionId>,
    sources: Vec<String>,
    handle_param: bool,
    handle_origin: Option<String>,
    handle_loaded: bool,
    callee_alloc: bool,
    origins: Vec<String>,
    origin_exact: bool,
    summary_origins: BTreeSet<Origin>,
    invalidated: bool,
    self_ref: bool,
    stack_taint: bool,
    stack_copy: bool,
    stack_fresh: bool,
    local_owner: bool,
}

#[derive(Clone)]
struct LvalueInfo {
    ty: Ty,
    mutable: bool,
    table: Option<(Ty, Ty)>,
}

#[derive(Clone)]
struct RegionDeps {
    owns: Vec<RegionId>,
    refs: Vec<RegionId>,
    places: Vec<RegionId>,
    stored: Vec<RegionId>,
    field_places: HashMap<String, Vec<RegionId>>,
    elem_places: Vec<RegionId>,
    sources: Vec<String>,
    origins: Vec<String>,
    origin_exact: bool,
    summary_origins: BTreeSet<Origin>,
    stack_taint: bool,
    stack_copy: bool,
    stack_fresh: bool,
}

struct RegionDepsSeed {
    refs: Vec<RegionId>,
    places: Vec<RegionId>,
    stored: Vec<RegionId>,
    field_places: HashMap<String, Vec<RegionId>>,
    elem_places: Vec<RegionId>,
    sources: Vec<String>,
    origins: Vec<String>,
    origin_exact: bool,
    explicit_places: bool,
}

struct PatternBinding {
    name: String,
    ty: Ty,
    span: Span,
    refs: Vec<RegionId>,
    places: Vec<RegionId>,
    stored: Vec<RegionId>,
    field_places: HashMap<String, Vec<RegionId>>,
    elem_places: Vec<RegionId>,
    sources: Vec<String>,
    stack_taint: bool,
    stack_copy: bool,
    local_owner: bool,
}

#[derive(Clone, Default)]
struct MappedStoreValue {
    deps: Vec<RegionId>,
    source_storage: Option<RegionId>,
    places: Vec<RegionId>,
    stored: Vec<RegionId>,
    refs: Vec<RegionId>,
    sources: Vec<String>,
    alias_arg: Option<usize>,
    reference_arg: Option<usize>,
}

struct MappedStoreDest {
    regions: Vec<RegionId>,
    owner_storage: Option<RegionId>,
    root: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RegionKind {
    Root,
    Caller,
    Stack,
    Region,
    Subregion,
    Required,
    Storage,
}

#[derive(Clone)]
struct RegionNode {
    parent: Option<RegionId>,
    depth: usize,
    name: Option<String>,
    kind: RegionKind,
}

#[derive(Clone)]
struct SubregionFrame {
    id: RegionId,
    parent: RegionId,
    escaped: bool,
}

struct ClosureFrame {
    base: usize,
    captured: bool,
}

struct PendingType {
    head: TypeHead,
    shape: PendingShape,
    span: Span,
}

enum PendingShape {
    Body(TypeBody),
    Union(Vec<Variant>),
    Enum(Vec<String>),
}

struct Checker<'a> {
    program: &'a Program,
    infer: Infer,
    types: HashMap<String, TypeDef>,
    values: HashMap<String, ValueDef>,
    externs: HashMap<String, ExternDef>,
    ffi_modules: HashSet<String>,
    current_module: String,
    allow_ptr: bool,
    allow_fixed_array: bool,
    at_top_level: bool,
    modules: HashMap<String, String>,
    scopes: Vec<HashMap<String, Var>>,
    loop_frames: Vec<usize>,
    errors: Vec<Error>,
    type_params: Vec<String>,
    ret: Ty,
    error_ty: Option<Ty>,
    regions: Vec<RegionNode>,
    region_stack: Vec<RegionId>,
    region_names: Vec<(String, RegionId)>,
    subregions: Vec<SubregionFrame>,
    closure_frames: Vec<ClosureFrame>,
    early_returns: Vec<Vec<HashMap<String, Var>>>,
    declared_regions: HashSet<String>,
    item_declared: Vec<HashSet<String>>,
    required_nodes: HashMap<String, RegionId>,
    current_fn: Option<String>,
    current_fn_params: HashSet<String>,
    fn_requirements: BTreeSet<String>,
    local_types: Vec<(Span, String, Ty)>,
    generalized: Vec<u32>,
    last_regions: Vec<RegionId>,
    last_origins: Vec<String>,
    last_origins_exact: bool,
    last_summary_origins: BTreeSet<Origin>,
    last_stack_taint: bool,
    last_stack_copy: bool,
    summary_using: Vec<Option<usize>>,
    current_summary: Option<Summary>,
    report: bool,
    typed_exprs: HashMap<Span, Ty>,
    typed_bindings: HashMap<Span, Ty>,
    typed_patterns: HashMap<Span, Ty>,
    typed_calls: HashMap<Span, CallInfo>,
    value_regions: HashMap<Span, RegionDeps>,
    checked: Checked,
}

impl<'a> Checker<'a> {
    fn new(program: &'a Program) -> Self {
        let mut types = HashMap::new();
        types.insert(
            "table".to_string(),
            TypeDef {
                params: vec!["k".to_string(), "v".to_string()],
                owning: true,
                shape: TypeShape::Product(vec![
                    (
                        "keys".to_string(),
                        Ty::Slice(Box::new(Ty::Param("k".to_string()))),
                    ),
                    (
                        "values".to_string(),
                        Ty::Slice(Box::new(Ty::Param("v".to_string()))),
                    ),
                ]),
            },
        );
        types.insert(
            "table-entry".to_string(),
            TypeDef {
                params: vec!["k".to_string(), "v".to_string()],
                owning: false,
                shape: TypeShape::Product(vec![
                    ("key".to_string(), Ty::Param("k".to_string())),
                    ("value".to_string(), Ty::Param("v".to_string())),
                ]),
            },
        );
        Self {
            program,
            infer: Infer::default(),
            types,
            values: HashMap::new(),
            externs: HashMap::new(),
            ffi_modules: HashSet::new(),
            current_module: "$entry".to_string(),
            allow_ptr: false,
            allow_fixed_array: false,
            at_top_level: false,
            modules: HashMap::new(),
            scopes: Vec::new(),
            loop_frames: Vec::new(),
            errors: Vec::new(),
            type_params: Vec::new(),
            ret: Ty::Void,
            error_ty: None,
            regions: vec![
                RegionNode {
                    parent: None,
                    depth: 0,
                    name: Some("main".to_string()),
                    kind: RegionKind::Root,
                },
                RegionNode {
                    parent: Some(MAIN_REGION),
                    depth: 1,
                    name: None,
                    kind: RegionKind::Caller,
                },
                RegionNode {
                    parent: Some(CALL_REGION),
                    depth: 2,
                    name: None,
                    kind: RegionKind::Stack,
                },
            ],
            region_stack: vec![MAIN_REGION],
            region_names: vec![("main".to_string(), MAIN_REGION)],
            subregions: Vec::new(),
            closure_frames: Vec::new(),
            early_returns: Vec::new(),
            declared_regions: HashSet::new(),
            item_declared: Vec::new(),
            required_nodes: HashMap::new(),
            current_fn: None,
            current_fn_params: HashSet::new(),
            fn_requirements: BTreeSet::new(),
            local_types: Vec::new(),
            generalized: Vec::new(),
            last_regions: vec![MAIN_REGION],
            last_origins: Vec::new(),
            last_origins_exact: false,
            last_summary_origins: BTreeSet::new(),
            last_stack_taint: false,
            last_stack_copy: false,
            summary_using: Vec::new(),
            current_summary: None,
            report: true,
            typed_exprs: HashMap::new(),
            typed_bindings: HashMap::new(),
            typed_patterns: HashMap::new(),
            typed_calls: HashMap::new(),
            value_regions: HashMap::new(),
            checked: Checked::default(),
        }
    }

    fn resolved(&self, ty: &Ty) -> Ty {
        self.infer.resolve(ty)
    }

    fn whnf(&self, ty: &Ty) -> Ty {
        self.infer.whnf(ty)
    }

    fn fresh(&mut self) -> Ty {
        self.infer.fresh()
    }

    fn unify_types(&mut self, a: &Ty, b: &Ty) -> bool {
        let a = self.whnf(a);
        let b = self.whnf(b);
        if a == b {
            return true;
        }
        match (&a, &b) {
            (Ty::Infer(id), _) if !has_unknown(&b) => return self.infer.bind(*id, &b),
            (_, Ty::Infer(id)) if !has_unknown(&a) => return self.infer.bind(*id, &a),
            _ => {}
        }
        if matches!(a, Ty::Named(..)) || matches!(b, Ty::Named(..)) {
            if let (Some(left), Some(right)) = (self.fn_ty(&a), self.fn_ty(&b)) {
                if matches!(left, Ty::Fn(..)) && matches!(right, Ty::Fn(..)) {
                    return self.unify_types(&left, &right);
                }
            }
        }
        match (&a, &b) {
            (Ty::Void, Ty::Void) | (Ty::Bool, Ty::Bool) | (Ty::Ptr, Ty::Ptr) => true,
            (Ty::Int(left), Ty::Int(right)) => left == right,
            (Ty::IntLit, Ty::Int(_)) | (Ty::Int(_), Ty::IntLit) => true,
            (Ty::IntLit, Ty::Float(_)) | (Ty::Float(_), Ty::IntLit) => true,
            (Ty::Float(left), Ty::Float(right)) => left == right,
            (Ty::Slice(left), Ty::Slice(right)) => self.unify_types(left, right),
            (Ty::Growable(left), Ty::Growable(right)) => self.unify_types(left, right),
            (Ty::Array(left_len, left), Ty::Array(right_len, right)) => {
                left_len == right_len && self.unify_types(left, right)
            }
            (Ty::Option(left), Ty::Option(right)) => self.unify_types(left, right),
            (Ty::Result(ok, err), Ty::Result(ok2, err2)) => {
                self.unify_types(ok, ok2) && self.unify_types(err, err2)
            }
            (Ty::Named(left, args), Ty::Named(right, args2)) => {
                left == right
                    && args.len() == args2.len()
                    && args.iter().zip(args2).all(|(x, y)| self.unify_types(x, y))
            }
            (Ty::Fn(params, ret), Ty::Fn(params2, ret2))
            | (Ty::Closure(params, ret), Ty::Closure(params2, ret2)) => {
                params.len() == params2.len()
                    && params
                        .iter()
                        .zip(params2)
                        .all(|(x, y)| self.unify_types(x, y))
                    && self.unify_types(ret, ret2)
            }
            (Ty::Generic(left), Ty::Generic(right)) => left == right,
            _ => false,
        }
    }

    fn instantiate_generic(&mut self, ty: &Ty, map: &mut HashMap<u32, Ty>) -> Ty {
        let ty = self.whnf(ty);
        match ty {
            Ty::Generic(id) => {
                if let Some(found) = map.get(&id) {
                    return found.clone();
                }
                let fresh = self.fresh();
                map.insert(id, fresh.clone());
                fresh
            }
            Ty::Slice(item) => Ty::Slice(Box::new(self.instantiate_generic(&item, map))),
            Ty::Growable(item) => Ty::Growable(Box::new(self.instantiate_generic(&item, map))),
            Ty::Array(len, item) => {
                Ty::Array(len, Box::new(self.instantiate_generic(&item, map)))
            }
            Ty::Option(item) => Ty::Option(Box::new(self.instantiate_generic(&item, map))),
            Ty::Result(ok, err) => Ty::Result(
                Box::new(self.instantiate_generic(&ok, map)),
                Box::new(self.instantiate_generic(&err, map)),
            ),
            Ty::Named(name, args) => Ty::Named(
                name,
                args.iter()
                    .map(|arg| self.instantiate_generic(arg, map))
                    .collect(),
            ),
            Ty::Fn(params, ret) => Ty::Fn(
                params
                    .iter()
                    .map(|param| self.instantiate_generic(param, map))
                    .collect(),
                Box::new(self.instantiate_generic(&ret, map)),
            ),
            Ty::Closure(params, ret) => Ty::Closure(
                params
                    .iter()
                    .map(|param| self.instantiate_generic(param, map))
                    .collect(),
                Box::new(self.instantiate_generic(&ret, map)),
            ),
            other => other,
        }
    }

    fn instantiate(&mut self, ty: &Ty) -> Ty {
        let resolved = self.resolved(ty);
        if !has_generic(&resolved) {
            return resolved;
        }
        let mut map = HashMap::new();
        self.instantiate_generic(&resolved, &mut map)
    }

    fn generalize_with_vars(&self, tys: &[Ty]) -> (Vec<Ty>, Vec<u32>) {
        let resolved: Vec<Ty> = tys.iter().map(|ty| self.resolved(ty)).collect();
        let mut vars = Vec::new();
        for ty in &resolved {
            collect_free_infer(ty, &mut vars);
        }
        let out = resolved.iter().map(|ty| replace_infer(ty, &vars)).collect();
        (out, vars)
    }

    fn env_free_infer(&self) -> Vec<u32> {
        let mut vars = Vec::new();
        for scope in &self.scopes {
            for var in scope.values() {
                let ty = self.resolved(&var.ty);
                collect_free_infer(&ty, &mut vars);
            }
        }
        vars
    }

    fn generalize_except(&self, ty: &Ty, env: &[u32]) -> (Ty, Vec<u32>) {
        let resolved = self.resolved(ty);
        let mut vars = Vec::new();
        collect_free_infer(&resolved, &mut vars);
        vars.retain(|id| !env.contains(id));
        let generalized = replace_infer(&resolved, &vars);
        (generalized, vars)
    }

    fn run(mut self) -> (Vec<Error>, Checked) {
        let pending = self.collect_types();
        self.resolve_types(pending);
        self.collect_externs();
        self.collect_values();
        self.scan_regions();
        self.report = false;
        let mut converged = false;
        for _ in 0..=self.program.items.len() {
            let before = self.signature_snapshot();
            self.check_top_level_lets();
            self.check_bodies();
            if self.signature_snapshot() == before {
                converged = true;
                break;
            }
        }
        self.report = true;
        if !converged {
            let span = self
                .program
                .items
                .first()
                .map(|item| item.span)
                .unwrap_or(Span::new(0, 0, 0, 0));
            self.error(span, "function summaries did not converge");
        }
        self.clear_typed();
        self.check_top_level_lets();
        self.check_bodies();
        self.validate_final_types();
        let mut errors = self.errors;
        errors.sort_by(|a, b| {
            a.span
                .start
                .cmp(&b.span.start)
                .then_with(|| a.message.cmp(&b.message))
        });
        errors.dedup_by(|a, b| a.span == b.span && a.message == b.message);
        let mut checked = self.checked;
        checked.types = self.types;
        checked.values = self.values;
        checked.externs = self.externs;
        (errors, checked)
    }

    fn clear_typed(&mut self) {
        self.typed_exprs.clear();
        self.typed_bindings.clear();
        self.typed_patterns.clear();
        self.typed_calls.clear();
        self.value_regions.clear();
    }

    fn normalize_ty(&self, ty: &Ty, vars: &[u32]) -> Ty {
        let ty = self.resolved(ty);
        replace_infer(&ty, vars)
    }

    fn normalize_call(&self, info: &CallInfo, vars: &[u32]) -> CallInfo {
        CallInfo {
            callee: self.normalize_ty(&info.callee, vars),
            params: info
                .params
                .iter()
                .map(|ty| self.normalize_ty(ty, vars))
                .collect(),
            ret: self.normalize_ty(&info.ret, vars),
            type_args: info
                .type_args
                .iter()
                .map(|(name, ty)| (name.clone(), self.normalize_ty(ty, vars)))
                .collect(),
            generic_args: info
                .generic_args
                .iter()
                .map(|(id, ty)| (*id, self.normalize_ty(ty, vars)))
                .collect(),
        }
    }

    fn finish_typed(&mut self, vars: &[u32]) {
        if !self.report {
            return;
        }
        for (span, ty) in std::mem::take(&mut self.typed_exprs) {
            let ty = self.normalize_ty(&ty, vars);
            self.checked.expr_types.insert(span, ty);
        }
        for (span, ty) in std::mem::take(&mut self.typed_bindings) {
            let ty = self.normalize_ty(&ty, vars);
            self.checked.binding_types.insert(span, ty);
        }
        for (span, ty) in std::mem::take(&mut self.typed_patterns) {
            let ty = self.normalize_ty(&ty, vars);
            self.checked.pattern_types.insert(span, ty);
        }
        for (span, info) in std::mem::take(&mut self.typed_calls) {
            let info = self.normalize_call(&info, vars);
            self.checked.calls.insert(span, info);
        }
    }

    fn signature_snapshot(
        &self,
    ) -> Vec<(
        String,
        Ty,
        Option<ReturnRegion>,
        Vec<String>,
        Vec<Ty>,
        Option<Ty>,
        crate::summary::Summary,
    )> {
        let mut names: Vec<_> = self.values.keys().cloned().collect();
        names.sort();
        names
            .into_iter()
            .map(|name| {
                let def = &self.values[&name];
                let reqs = def.sig.as_ref().map_or_else(Vec::new, |sig| {
                    sig.required_regions.iter().cloned().collect()
                });
                let params = def.sig.as_ref().map_or_else(Vec::new, |sig| {
                    sig.params
                        .iter()
                        .filter_map(|param| match param {
                            ParamTy::Value(ty) => Some(ty.clone()),
                            ParamTy::Type(_) => None,
                        })
                        .collect()
                });
                let ret = def.sig.as_ref().map(|sig| sig.ret.clone());
                let summary = def
                    .sig
                    .as_ref()
                    .map_or_else(crate::summary::Summary::default, |sig| sig.summary.clone());
                (
                    name,
                    def.ty.clone(),
                    def.sig.as_ref().map(|sig| sig.ret_region.clone()),
                    reqs,
                    params,
                    ret,
                    summary,
                )
            })
            .collect()
    }

    fn collect_types(&mut self) -> Vec<PendingType> {
        let mut pending = Vec::new();
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            match item.kind {
                ItemKind::Import { path, alias } => {
                    self.add_module(&path, &alias, item.span)
                }
                ItemKind::Type { head, body } => {
                    self.declare_type(&head, item.span);
                    pending.push(PendingType {
                        head,
                        shape: PendingShape::Body(body),
                        span: item.span,
                    });
                }
                ItemKind::Union { head, variants } => {
                    self.declare_type(&head, item.span);
                    pending.push(PendingType {
                        head,
                        shape: PendingShape::Union(variants),
                        span: item.span,
                    });
                }
                ItemKind::Enum { head, variants } => {
                    self.declare_type(&head, item.span);
                    pending.push(PendingType {
                        head,
                        shape: PendingShape::Enum(variants),
                        span: item.span,
                    });
                }
                _ => {}
            }
        }
        pending
    }

    fn add_module(&mut self, path: &str, alias: &str, span: Span) {
        let name = alias.to_string();
        self.reject_reserved(&name, span);
        if self.modules.contains_key(&name) {
            self.error(span, format!("module `{name}` is already imported"));
        }
        self.modules.insert(name, path.to_string());
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        if self.report {
            self.errors.push(Error::new(message, span));
        }
    }

    fn reject_reserved(&mut self, name: &str, span: Span) -> bool {
        if is_reserved_name(name) {
            self.error(
                span,
                format!("`{name}` is reserved and cannot be defined or bound"),
            );
            true
        } else {
            false
        }
    }

    fn declare_type(&mut self, head: &TypeHead, span: Span) {
        if head.name == "ptr" {
            self.error(span, "`ptr` is reserved and cannot be declared as a type");
            return;
        }
        if is_reserved_name(&head.name) {
            self.error(
                span,
                format!("`{}` is reserved and cannot be defined or bound", head.name),
            );
            return;
        }
        for param in &head.params {
            self.reject_reserved(param, span);
        }
        if builtin_type_name(&head.name) {
            self.error(
                span,
                format!(
                    "`{}` is a built-in type and cannot be redeclared",
                    head.name
                ),
            );
            return;
        }
        if self.types.contains_key(&head.name) {
            self.error(span, format!("type `{}` is already declared", head.name));
            return;
        }
        self.types.insert(
            head.name.clone(),
            TypeDef {
                params: head.params.clone(),
                owning: head.owning,
                shape: TypeShape::Enum(Vec::new()),
            },
        );
    }

    fn resolve_types(&mut self, pending: Vec<PendingType>) {
        let mut declared = Vec::new();
        for pending in pending {
            let PendingType {
                head,
                shape: pending_shape,
                span,
            } = pending;
            declared.push((head.name.clone(), span));
            let mut params = Vec::new();
            for param in &head.params {
                if params.contains(param) {
                    self.error(span, format!("duplicate type parameter `{param}`"));
                } else {
                    params.push(param.clone());
                }
            }
            let shape = match pending_shape {
                PendingShape::Body(TypeBody::Fields(fields)) => {
                    let mut out = Vec::new();
                    for field in fields {
                        if out.iter().any(|(name, _)| name == &field.name) {
                            self.error(span, format!("duplicate field `{}`", field.name));
                        }
                        let ty = self.resolve_type(&field.ty, &params);
                        out.push((field.name, ty));
                    }
                    TypeShape::Product(out)
                }
                PendingShape::Body(TypeBody::Fn {
                    params: fn_params,
                    ret,
                }) => {
                    let mut out = Vec::new();
                    for ty in fn_params {
                        out.push(self.resolve_type(&ty, &params));
                    }
                    TypeShape::Fn(out, self.resolve_type(&ret, &params))
                }
                PendingShape::Union(variants) => {
                    let mut out = Vec::new();
                    for variant in variants {
                        if out.iter().any(|(name, _)| name == &variant.name) {
                            self.error(span, format!("duplicate variant `{}`", variant.name));
                        }
                        let payload = variant
                            .payload
                            .as_ref()
                            .map(|ty| self.resolve_type(ty, &params));
                        out.push((variant.name, payload));
                    }
                    TypeShape::Union(out)
                }
                PendingShape::Enum(variants) => {
                    let mut out = Vec::new();
                    for variant in variants {
                        if out.contains(&variant) {
                            self.error(span, format!("duplicate variant `{variant}`"));
                        }
                        out.push(variant);
                    }
                    TypeShape::Enum(out)
                }
            };
            if let Some(def) = self.types.get_mut(&head.name) {
                def.shape = shape;
            }
        }
        for (name, span) in declared {
            let args = self
                .types
                .get(&name)
                .map(|def| {
                    def.params
                        .iter()
                        .map(|param| Ty::Param(param.clone()))
                        .collect()
                })
                .unwrap_or_default();
            let mut active = Vec::new();
            if self.zero_value_cycles(&Ty::Named(name.clone(), args), &mut active) {
                self.error(span, format!("type `{name}` has no finite zero value"));
            }
        }
    }

    fn zero_value_cycles(&self, ty: &Ty, active: &mut Vec<String>) -> bool {
        match ty {
            Ty::Named(name, args) => {
                if active.iter().any(|active| active == name) {
                    return true;
                }
                let Some(def) = self.types.get(name) else {
                    return false;
                };
                let subst = subst_for(&def.params, args);
                match &def.shape {
                    TypeShape::Product(fields) => {
                        active.push(name.clone());
                        let cycle = fields.iter().any(|(_, field)| {
                            let field = substitute(field, &subst);
                            self.zero_value_cycles(&field, active)
                        });
                        active.pop();
                        cycle
                    }
                    TypeShape::Union(variants) => {
                        let Some((_, Some(payload))) = variants.first() else {
                            return false;
                        };
                        active.push(name.clone());
                        let payload = substitute(payload, &subst);
                        let cycle = self.zero_value_cycles(&payload, active);
                        active.pop();
                        cycle
                    }
                    TypeShape::Enum(_) | TypeShape::Fn(..) => false,
                }
            }
            Ty::Result(ok, _) => self.zero_value_cycles(ok, active),
            Ty::Option(_) | Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) => false,
            _ => false,
        }
    }

    fn resolve_type(&mut self, te: &TypeExpr, params: &[String]) -> Ty {
        match &te.kind {
            TypeExprKind::Name(name) => self.resolve_named_type(name, te.span, params),
            TypeExprKind::Slice(inner) => {
                let saved = self.allow_fixed_array;
                self.allow_fixed_array = false;
                let inner = self.resolve_type(inner, params);
                self.allow_fixed_array = saved;
                Ty::Slice(Box::new(inner))
            }
            TypeExprKind::Growable(inner) => {
                let saved = self.allow_fixed_array;
                self.allow_fixed_array = false;
                let inner = self.resolve_type(inner, params);
                self.allow_fixed_array = saved;
                Ty::Growable(Box::new(inner))
            }
            TypeExprKind::Fixed { len, elem } => {
                let elem = self.resolve_type(elem, params);
                if matches!(self.resolved(&elem), Ty::Void) {
                    self.error(te.span, "fixed array element type cannot be void");
                }
                Ty::Array(*len, Box::new(elem))
            }
            TypeExprKind::Apply { name, args } => {
                let saved = self.allow_fixed_array;
                self.allow_fixed_array = false;
                let mut out = Vec::new();
                for arg in args {
                    out.push(self.resolve_type(arg, params));
                }
                self.allow_fixed_array = saved;
                self.resolve_apply(name, out, te.span, params)
            }
        }
    }

    fn resolve_named_type(&mut self, name: &str, span: Span, params: &[String]) -> Ty {
        if params.iter().any(|param| param == name) {
            return Ty::Param(name.to_string());
        }
        if name == "ptr" {
            if self.allow_ptr {
                return Ty::Ptr;
            }
            self.error(span, "`ptr` is only allowed in extern function signatures");
            return Ty::Unknown;
        }
        if let Some(ty) = primitive_type(name) {
            return ty;
        }
        if let Some(def) = self.types.get(name).cloned() {
            if def.params.is_empty() {
                return Ty::Named(name.to_string(), Vec::new());
            }
            self.error(
                span,
                format!("type `{name}` needs {} arguments", def.params.len()),
            );
            return Ty::Unknown;
        }
        if let Some((module, _)) = name.split_once('.') {
            if self.modules.contains_key(module) {
                self.error(
                    span,
                    format!("cannot resolve `{name}`: module loading is not implemented"),
                );
                return Ty::Unknown;
            }
        }
        self.error(span, format!("unknown type `{name}`"));
        Ty::Unknown
    }

    fn resolve_apply(&mut self, name: &str, args: Vec<Ty>, span: Span, params: &[String]) -> Ty {
        if params.iter().any(|param| param == name) {
            self.error(span, format!("type parameter `{name}` cannot be applied"));
            return Ty::Unknown;
        }
        match name {
            "option" => {
                if args.len() != 1 {
                    self.error(span, "`option` takes one type argument");
                    return Ty::Unknown;
                }
                return Ty::Option(Box::new(args.into_iter().next().unwrap()));
            }
            "result" => {
                if args.len() != 2 {
                    self.error(span, "`result` takes two type arguments");
                    return Ty::Unknown;
                }
                let mut args = args.into_iter();
                let ok = args.next().unwrap();
                let err = args.next().unwrap();
                return Ty::Result(Box::new(ok), Box::new(err));
            }
            "table" => {
                if args.len() != 2 {
                    self.error(span, "`table` takes two type arguments");
                    return Ty::Unknown;
                }
                let key = self.resolved(&args[0]);
                if !self.valid_table_key(&key) {
                    self.error(
                        span,
                        format!(
                            "table key type must be a scalar or `[]u8`, found {key}"
                        ),
                    );
                }
                return Ty::Named("table".to_string(), args);
            }
            _ => {}
        }
        if let Some(def) = self.types.get(name).cloned() {
            if def.params.len() == args.len() {
                return Ty::Named(name.to_string(), args);
            }
            self.error(
                span,
                format!(
                    "type `{name}` takes {} arguments, not {}",
                    def.params.len(),
                    args.len()
                ),
            );
            return Ty::Unknown;
        }
        if builtin_type_name(name) {
            self.error(span, format!("`{name}` does not take type arguments"));
            return Ty::Unknown;
        }
        if let Some((module, _)) = name.split_once('.') {
            if self.modules.contains_key(module) {
                self.error(
                    span,
                    format!("cannot resolve `{name}`: module loading is not implemented"),
                );
                return Ty::Unknown;
            }
        }
        self.error(span, format!("unknown type `{name}`"));
        Ty::Unknown
    }

    fn collect_externs(&mut self) {
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            let ItemKind::Extern {
                name,
                symbol,
                params,
            } = item.kind
            else {
                continue;
            };
            if symbol.is_empty() {
                self.error(item.span, "extern symbol cannot be empty");
            }
            if self.reject_reserved(&name, item.span) {
                continue;
            }
            if self.externs.contains_key(&name) {
                self.error(item.span, format!("duplicate extern `{name}`"));
                continue;
            }
            if self.types.contains_key(&name) {
                self.error(
                    item.span,
                    format!("`{name}` is already declared as a type, not an extern function"),
                );
                continue;
            }
            let mut seen_params = HashSet::new();
            for param in &params {
                if !seen_params.insert(param.name.as_str()) {
                    self.error(param.span, format!("duplicate parameter `{}`", param.name));
                }
                self.reject_reserved(&param.name, param.span);
                if param.consume {
                    self.error(
                        param.span,
                        format!("extern parameter `{}` cannot be consumed", param.name),
                    );
                }
            }
            let mut param_tys = vec![Ty::Unknown; params.len()];
            let mut ret_ty = Ty::Unknown;
            if item.annotations.len() == params.len() + 1 {
                self.allow_ptr = true;
                for (index, annotation) in item.annotations[..params.len()].iter().enumerate() {
                    param_tys[index] = self.resolve_type(annotation, &[]);
                }
                ret_ty = self.resolve_type(&item.annotations[params.len()], &[]);
                self.allow_ptr = false;
            } else {
                self.error(
                    item.span,
                    format!(
                        "extern `{name}` expects {} parameter types and a return type, found {} annotations",
                        params.len(),
                        item.annotations.len()
                    ),
                );
            }
            for index in 0..param_tys.len() {
                let ty = param_tys[index].clone();
                let mut stack = Vec::new();
                if !self.extern_abi_type(&ty, false, item.span, &mut stack) {
                    self.error(
                        item.span,
                        format!(
                            "extern `{name}` parameter {} type {ty} is not C ABI compatible",
                            index + 1
                        ),
                    );
                }
                if matches!(self.resolved(&ty), Ty::Void) {
                    self.error(
                        item.span,
                        format!("extern `{name}` parameter {} cannot be void", index + 1),
                    );
                }
            }
            let mut stack = Vec::new();
            if !self.extern_abi_type(&ret_ty, true, item.span, &mut stack) {
                self.error(
                    item.span,
                    format!("extern `{name}` return type {ret_ty} is not C ABI compatible"),
                );
            }
            let module = item.module.clone().unwrap_or_else(|| "$entry".to_string());
            self.ffi_modules.insert(module.clone());
            self.externs.insert(
                name,
                ExternDef {
                    symbol,
                    params: param_tys,
                    ret: ret_ty,
                    module,
                },
            );
        }
    }

    fn extern_abi_type(
        &self,
        ty: &Ty,
        allow_void: bool,
        _span: Span,
        stack: &mut Vec<String>,
    ) -> bool {
        match ty {
            Ty::Bool | Ty::Int(_) | Ty::IntLit | Ty::Float(_) | Ty::Ptr => true,
            Ty::Void => allow_void,
            Ty::Named(name, args) => {
                let Some(def) = self.types.get(name) else {
                    return false;
                };
                if def.owning {
                    return false;
                }
                let TypeShape::Product(fields) = &def.shape else {
                    return false;
                };
                if fields.is_empty() {
                    return false;
                }
                let key = format!("{name}:{ty}");
                if stack.contains(&key) {
                    return false;
                }
                stack.push(key);
                let subst = subst_for(&def.params, args);
                let ok = fields.iter().all(|(_, field_ty)| {
                    let field_ty = substitute(field_ty, &subst);
                    if matches!(field_ty, Ty::Ptr) {
                        return false;
                    }
                    self.extern_abi_type(&field_ty, false, _span, stack)
                });
                stack.pop();
                ok
            }
            Ty::Unknown
            | Ty::Param(_)
            | Ty::Generic(_)
            | Ty::Infer(_)
            | Ty::Slice(_)
            | Ty::Growable(_)
            | Ty::Array(..)
            | Ty::Option(_)
            | Ty::Result(..)
            | Ty::Fn(..)
            | Ty::Closure(..) => false,
        }
    }

    fn collect_values(&mut self) {
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            match item.kind {
                ItemKind::Let { name, .. } => {
                    if self.reject_reserved(&name, item.span) {
                        continue;
                    }
                    if self.externs.contains_key(&name) {
                        self.error(
                            item.span,
                            format!("`{name}` is already declared as an extern function"),
                        );
                        continue;
                    }
                    if self.values.contains_key(&name) {
                        self.error(item.span, format!("`{name}` is already defined"));
                        continue;
                    }
                    self.values.insert(
                        name,
                        ValueDef {
                            ty: Ty::Unknown,
                            sig: None,
                        },
                    );
                }
                ItemKind::Fn { name, params, .. } => {
                    if self.reject_reserved(&name, item.span) {
                        continue;
                    }
                    if self.externs.contains_key(&name) {
                        self.error(
                            item.span,
                            format!("`{name}` is already declared as an extern function"),
                        );
                        continue;
                    }
                    if self.values.contains_key(&name) {
                        self.error(item.span, format!("`{name}` is already defined"));
                        continue;
                    }
                    let sig = self.parse_sig(&item.annotations, &params, item.span);
                    let ty = sig_value_ty(&sig);
                    self.values.insert(name, ValueDef { ty, sig: Some(sig) });
                }
                _ => {}
            }
        }
    }

    fn check_top_level_lets(&mut self) {
        self.scopes.clear();
        self.type_params.clear();
        self.ret = Ty::Void;
        self.error_ty = None;
        self.current_fn = None;
        self.current_fn_params.clear();
        self.fn_requirements.clear();
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            let ItemKind::Let { name, value } = item.kind else {
                continue;
            };
            self.infer = Infer::default();
            self.value_regions.clear();
            self.current_module = item.module.clone().unwrap_or_else(|| "$entry".to_string());
            if self.report {
                self.clear_typed();
            }
            self.declared_regions = self.item_declared.get(index).cloned().unwrap_or_default();
            self.allow_fixed_array = true;
            let expected = if item.annotations.is_empty() {
                Ty::Unknown
            } else if item.annotations.len() == 1 {
                self.resolve_type(&item.annotations[0], &[])
            } else {
                self.error(
                    item.span,
                    "a top-level value takes one type annotation at most",
                );
                Ty::Unknown
            };
            self.scopes.push(HashMap::new());
            self.reset_regions(MAIN_REGION);
            self.early_returns.clear();
            self.at_top_level = true;
            let ty = self.expr(&value, &expected);
            self.at_top_level = false;
            self.typed_handle_value(&value, &expected);
            self.allow_fixed_array = false;
            let ty = if matches!(self.whnf(&expected), Ty::Unknown) {
                ty
            } else {
                self.resolved(&expected)
            };
            if has_ptr(&self.resolved(&ty)) {
                self.error(
                    item.span,
                    format!("`ptr` cannot be stored in top-level value `{name}`"),
                );
            }
            let (mut generalized, vars) = self.generalize_with_vars(&[ty]);
            let ty = generalized.remove(0);
            self.finish_typed(&vars);
            self.scopes.pop();
            if let Some(def) = self.values.get_mut(&name) {
                def.ty = ty;
            }
        }
    }

    fn parse_sig(&mut self, annotations: &[TypeExpr], params: &[Param], span: Span) -> FnSig {
        let mut seen_params = HashSet::new();
        for param in params {
            if !seen_params.insert(param.name.as_str()) {
                self.error(param.span, format!("duplicate parameter `{}`", param.name));
            }
            self.reject_reserved(&param.name, param.span);
        }
        let mut types = vec![ParamTy::Value(Ty::Unknown); params.len()];
        let mut ret = Ty::Unknown;
        let partial = !annotations.is_empty()
            && annotations.iter().all(|annotation| {
                matches!(&annotation.kind, TypeExprKind::Apply { name, args }
                    if args.len() == 1 && params.iter().any(|param| &param.name == name))
            });
        if partial {
            let mut type_params = Vec::new();
            for annotation in annotations {
                let TypeExprKind::Apply { name, args } = &annotation.kind else {
                    continue;
                };
                if matches!(&args[0].kind, TypeExprKind::Name(word) if word == "type") {
                    if !type_params.contains(name) {
                        type_params.push(name.clone());
                    }
                }
            }
            let mut seen = Vec::new();
            for annotation in annotations {
                let TypeExprKind::Apply { name, args } = &annotation.kind else {
                    continue;
                };
                let Some(index) = params.iter().position(|param| &param.name == name) else {
                    continue;
                };
                if seen.contains(&index) {
                    self.error(
                        annotation.span,
                        format!("parameter `{name}` is annotated twice"),
                    );
                    continue;
                }
                seen.push(index);
                if matches!(&args[0].kind, TypeExprKind::Name(word) if word == "type") {
                    types[index] = ParamTy::Type(name.clone());
                } else {
                    let ty = self.resolve_type(&args[0], &type_params);
                    types[index] = ParamTy::Value(ty);
                }
            }
        } else if annotations.len() == params.len() + 1 {
            for (index, annotation) in annotations[..params.len()].iter().enumerate() {
                types[index] = ParamTy::Value(self.resolve_type(annotation, &[]));
            }
            ret = self.resolve_type(&annotations[params.len()], &[]);
        } else if !annotations.is_empty() {
            self.error(
                span,
                format!(
                    "expected {} parameter types and a return type",
                    params.len()
                ),
            );
        }
        for (index, param) in params.iter().enumerate() {
            if !param.consume {
                continue;
            }
            if matches!(&types[index], ParamTy::Type(_)) {
                self.error(
                    param.span,
                    format!("type parameter `{}` cannot be consumed", param.name),
                );
            }
        }
        let type_params = params
            .iter()
            .zip(&types)
            .filter_map(|(_, ty)| match ty {
                ParamTy::Type(name) => Some(name.clone()),
                ParamTy::Value(_) => None,
            })
            .collect();
        let consumes: Vec<bool> = params.iter().map(|param| param.consume).collect();
        FnSig {
            params: types,
            consumes: consumes.clone(),
            ret,
            type_params,
            ret_region: ReturnRegion::Caller,
            consume_marks: consumes,
            required_regions: BTreeSet::new(),
            param_names: params.iter().map(|param| param.name.clone()).collect(),
            summary: crate::summary::Summary::default(),
            ret_stack_taint: false,
            ret_stack_copy: false,
            ret_stack_fresh: false,
        }
    }

    fn instantiate_sig_for_body(&mut self, sig: &mut FnSig) {
        let mut map = HashMap::new();
        for param in &mut sig.params {
            if let ParamTy::Value(ty) = param {
                *ty = if matches!(self.whnf(ty), Ty::Unknown) {
                    self.fresh()
                } else {
                    self.instantiate_generic(ty, &mut map)
                };
            }
        }
        sig.ret = if matches!(self.whnf(&sig.ret), Ty::Unknown) {
            self.fresh()
        } else {
            self.instantiate_generic(&sig.ret, &mut map)
        };
    }

    fn generalize_sig_with_vars(&self, sig: &FnSig) -> (FnSig, Vec<u32>) {
        let mut tys = Vec::new();
        for param in &sig.params {
            if let ParamTy::Value(ty) = param {
                tys.push(ty.clone());
            }
        }
        tys.push(sig.ret.clone());
        let (generalized, vars) = self.generalize_with_vars(&tys);
        let mut generalized = generalized.into_iter();
        let mut next = sig.clone();
        for param in &mut next.params {
            if let ParamTy::Value(ty) = param {
                *ty = generalized.next().unwrap();
            }
        }
        next.ret = generalized.next().unwrap();
        (next, vars)
    }

    fn check_bodies(&mut self) {
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            let ItemKind::Fn { name, params, body } = item.kind else {
                continue;
            };
            let Some(mut sig) = self.values.get(&name).and_then(|def| def.sig.clone()) else {
                continue;
            };
            self.infer = Infer::default();
            self.local_types.clear();
            self.generalized.clear();
            self.value_regions.clear();
            self.current_module = item.module.clone().unwrap_or_else(|| "$entry".to_string());
            if self.report {
                self.clear_typed();
            }
            self.instantiate_sig_for_body(&mut sig);
            self.declared_regions = self.item_declared.get(index).cloned().unwrap_or_default();
            let (
                ret,
                ret_region,
                required,
                summary,
                ret_stack_taint,
                ret_stack_copy,
                ret_stack_fresh,
            ) = self.check_fn(&name, &params, &body, &sig);
            let mut merged_summary = sig.summary.clone();
            merged_summary.union(&summary);
            let mark = self.infer.checkpoint();
            if !self.compatible_directional(&sig.ret, &ret) {
                self.infer.rollback(mark);
                let option_inner = match self.whnf(&sig.ret) {
                    Ty::Option(inner) => Some(self.resolved(&inner)),
                    _ => None,
                };
                let wrapped = option_inner.map_or(false, |inner| {
                    !matches!(self.whnf(&ret), Ty::Option(_))
                        && self.compatible_directional(&inner, &ret)
                });
                if !wrapped {
                    if has_unknown(&self.resolved(&ret)) {
                        self.error(
                            body.span,
                            format!(
                                "unknown return type for `{name}` ({}); add an annotation",
                                self.resolved(&ret)
                            ),
                        );
                    } else {
                        self.error(body.span, format!("expected {}, found {ret}", sig.ret));
                    }
                }
            }
            let resolved_ret = self.resolved(&sig.ret);
            if has_ptr(&resolved_ret) {
                self.error(
                    body.span,
                    format!("function `{name}` cannot use `ptr` in its signature"),
                );
            }
            for (index, param_ty) in sig.params.iter().enumerate() {
                if let ParamTy::Value(ty) = param_ty {
                    let resolved = self.resolved(ty);
                    if has_ptr(&resolved) {
                        let span = params.get(index).map_or(body.span, |param| param.span);
                        self.error(
                            span,
                            format!("function `{name}` cannot use `ptr` in its signature"),
                        );
                    }
                }
            }
            self.validate_local_types(&sig);
            let (mut sig, mut vars) = self.generalize_sig_with_vars(&sig);
            for id in &self.generalized {
                if !vars.contains(id) {
                    vars.push(*id);
                }
            }
            self.finish_typed(&vars);
            sig.ret_region = ret_region;
            sig.required_regions = required;
            sig.summary = merged_summary;
            sig.ret_stack_taint = ret_stack_taint;
            sig.ret_stack_copy = ret_stack_copy;
            sig.ret_stack_fresh = ret_stack_fresh;
            let ty = sig_value_ty(&sig);
            if let Some(def) = self.values.get_mut(&name) {
                def.ty = ty;
                def.sig = Some(sig);
            }
        }
    }

    fn report_unresolved_type(&mut self, span: Span, what: &str, ty: &Ty) {
        if self.report && has_unresolved(ty) {
            self.error(
                span,
                format!("unknown type for {what} ({ty}); add an annotation"),
            );
        }
    }

    fn validate_local_types(&mut self, sig: &FnSig) {
        let pending = std::mem::take(&mut self.local_types);
        if !self.report {
            return;
        }
        let mut sig_vars = Vec::new();
        for param in &sig.params {
            if let ParamTy::Value(ty) = param {
                let ty = self.resolved(ty);
                collect_free_infer(&ty, &mut sig_vars);
            }
        }
        let ret = self.resolved(&sig.ret);
        collect_free_infer(&ret, &mut sig_vars);
        for (span, what, ty) in pending {
            let ty = self.resolved(&ty);
            let mut vars = Vec::new();
            collect_free_infer(&ty, &mut vars);
            if has_unknown(&ty)
                || vars
                    .iter()
                    .any(|id| !sig_vars.contains(id) && !self.generalized.contains(id))
            {
                self.report_unresolved_type(span, &what, &ty);
            }
        }
    }

    fn validate_final_types(&mut self) {
        if !self.report {
            return;
        }
        self.infer = Infer::default();
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            match item.kind {
                ItemKind::Let { name, .. } => {
                    let Some(def) = self.values.get(&name).cloned() else {
                        continue;
                    };
                    let ty = self.resolved(&def.ty);
                    self.report_unresolved_type(item.span, &format!("value `{name}`"), &ty);
                }
                ItemKind::Fn { name, params, .. } => {
                    let Some(def) = self.values.get(&name).cloned() else {
                        continue;
                    };
                    let Some(sig) = def.sig else {
                        continue;
                    };
                    for (param, param_ty) in params.iter().zip(&sig.params) {
                        let ParamTy::Value(ty) = param_ty else {
                            continue;
                        };
                        let ty = self.resolved(ty);
                        self.report_unresolved_type(
                            param.span,
                            &format!("parameter `{}` of `{name}`", param.name),
                            &ty,
                        );
                    }
                    let ret = self.resolved(&sig.ret);
                    self.report_unresolved_type(
                        item.span,
                        &format!("return type of `{name}`"),
                        &ret,
                    );
                }
                _ => {}
            }
        }
    }

    fn check_fn(
        &mut self,
        name: &str,
        params: &[Param],
        body: &Block,
        sig: &FnSig,
    ) -> (Ty, ReturnRegion, BTreeSet<String>, Summary, bool, bool, bool) {
        self.reset_regions(CALL_REGION);
        let saved_summary = self.current_summary.replace(Summary::default());
        let saved_using = std::mem::take(&mut self.summary_using);
        let saved_early = std::mem::take(&mut self.early_returns);
        let saved_fn = self.current_fn.replace(name.to_string());
        let saved_params = std::mem::replace(
            &mut self.current_fn_params,
            params.iter().map(|param| param.name.clone()).collect(),
        );
        let saved_reqs = std::mem::replace(&mut self.fn_requirements, sig.required_regions.clone());
        let mut scope = HashMap::new();
        for (index, param) in params.iter().enumerate() {
            let ParamTy::Value(ty) = &sig.params[index] else {
                continue;
            };
            let handle_param = self.has_handle(ty);
            let handle_origin = handle_param.then(|| param.name.clone());
            scope.insert(
                param.name.clone(),
                Var {
                    ty: ty.clone(),
                    decl_span: None,
                    mutable: true,
                    consume: param.consume,
                    creator: param.consume,
                    alive: true,
                    dead: false,
                    unique: param.consume,
                    home: CALL_REGION,
                    regions: vec![CALL_REGION],
                    storage: None,
                    refs: Vec::new(),
                    places: if handle_param { vec![CALL_REGION] } else { Vec::new() },
                    stored: Vec::new(),
                    field_places: HashMap::new(),
                    field_sources: HashMap::new(),
                    elem_places: Vec::new(),
                    sources: Vec::new(),
                    handle_param,
                    handle_origin,
                    handle_loaded: false,
                    callee_alloc: false,
                    origins: vec![param.name.clone()],
                    origin_exact: true,
                    summary_origins: if handle_param {
                        BTreeSet::from([Origin::Param(index)])
                    } else {
                        BTreeSet::new()
                    },
                    invalidated: false,
                    self_ref: false,
                    stack_taint: false,
                    stack_copy: !self.has_handle(ty) && !self.has_owning(ty),
                    stack_fresh: false,
                    local_owner: false,
                },
            );
        }
        let saved_type_params = std::mem::replace(&mut self.type_params, sig.type_params.clone());
        let saved_ret = std::mem::replace(&mut self.ret, sig.ret.clone());
        let saved_error = self.error_ty.clone();
        let saved_fixed = self.allow_fixed_array;
        self.allow_fixed_array = false;
        self.error_ty = match &sig.ret {
            Ty::Result(_, err) => Some((**err).clone()),
            _ => None,
        };
        let saved_scope_len = self.scopes.len();
        let infer_base = self.infer.clone();
        let mut seed = sig.summary.clone();
        let (mut ty, mut result_regions, mut result_summary_origins);
        let mut result_stack_flags;
        loop {
            self.infer = infer_base.clone();
            self.reset_regions(CALL_REGION);
            for required in &sig.required_regions {
                self.ensure_required_region(required);
            }
            self.scopes.truncate(saved_scope_len);
            self.scopes.push(scope.clone());
            self.current_summary = Some(seed.clone());
            self.summary_using.clear();
            self.early_returns.clear();
            self.fn_requirements = sig.required_regions.clone();
            self.value_regions.clear();
            let block_ty = self.block(body, &sig.ret);
            let block_ty = self.resolved(&block_ty);
            result_regions = self.last_regions.clone();
            result_summary_origins = self.last_summary_origins.clone();
            result_stack_flags = self.last_stack_flags();
            let mut next = self.current_summary.clone().unwrap_or_default();
            if !is_void(&block_ty) && self.has_handle(&block_ty) {
                next.returns.extend(result_summary_origins.iter().copied());
            }
            ty = block_ty;
            if self.report || next == seed {
                break;
            }
            seed = next;
        }
        self.allow_fixed_array = saved_fixed;
        let ty = self.resolved(&ty);
        if matches!(&ty, Ty::Closure(..)) && self.fn_ty(&sig.ret).is_none() {
            self.error(
                body.span,
                "capturing closure cannot outlive the scope that created it",
            );
        }
        let (result_stack_taint, result_stack_copy) =
            if !is_void(&ty) && self.region_value_ty(&ty) {
                result_stack_flags
            } else {
                (false, false)
            };
        let placeable_return = self.block_placeable(body);
        let result_stack_fresh =
            result_stack_taint && !result_stack_copy && placeable_return;
        if result_stack_taint
            && !result_stack_copy
            && !placeable_return
            && result_regions
                .iter()
                .any(|region| *region != STACK_REGION && *region != MAIN_REGION)
        {
            self.error(
                body.span,
                "cannot return a value containing stack data that may outlive the current stack frame",
            );
        }
        let ret_region = if is_void(&ty) || is_void(&self.resolved(&sig.ret)) {
            ReturnRegion::Caller
        } else {
            let mut mapped: Vec<ReturnRegion> = Vec::new();
            for region in &result_regions {
                let mapped_region = if *region == MAIN_REGION {
                    ReturnRegion::Main
                } else if *region == CALL_REGION {
                    ReturnRegion::Caller
                } else if *region == STACK_REGION {
                    ReturnRegion::Stack
                } else if let Some(required) = self.required_region_name(*region) {
                    ReturnRegion::Required(required)
                } else {
                    let label = self.region_label(*region);
                    self.error(
                        body.span,
                        format!("cannot return a value created in region `{label}`"),
                    );
                    ReturnRegion::Caller
                };
                if !mapped.contains(&mapped_region) {
                    mapped.push(mapped_region);
                }
            }
            mapped.first().cloned().unwrap_or(ReturnRegion::Caller)
        };
        let early_returns = std::mem::replace(&mut self.early_returns, saved_early);
        let unconsumed: Vec<(Span, String)> = params
            .iter()
            .enumerate()
            .filter(|(index, _)| sig.consume_marks.get(*index).copied().unwrap_or(false))
            .filter_map(|(_, param)| {
                let dead = self
                    .scopes
                    .last()
                    .and_then(|scope| scope.get(&param.name))
                    .map_or(true, |var| var.dead);
                let early_dead = early_returns.iter().all(|state| {
                    state
                        .iter()
                        .rev()
                        .find_map(|scope| scope.get(&param.name))
                        .map_or(true, |var| var.dead)
                });
                (!dead || !early_dead).then(|| (param.span, param.name.clone()))
            })
            .collect();
        for (span, name) in unconsumed {
            self.error(
                span,
                format!(
                    "consume parameter `{name}` must be invalidated, transmuted, or escaped on every path"
                ),
            );
        }
        let requirements = std::mem::replace(&mut self.fn_requirements, saved_reqs);
        let mut summary = self.current_summary.take().unwrap_or_default();
        if !is_void(&ty) && self.has_handle(&ty) {
            summary.returns.extend(result_summary_origins);
        }
        self.current_summary = saved_summary;
        self.summary_using = saved_using;
        self.current_fn = saved_fn;
        self.current_fn_params = saved_params;
        self.type_params = saved_type_params;
        self.ret = saved_ret;
        self.error_ty = saved_error;
        self.scopes.pop();
        (
            ty,
            ret_region,
            requirements,
            summary,
            result_stack_taint,
            result_stack_taint && result_stack_copy,
            result_stack_fresh,
        )
    }

    fn block(&mut self, block: &Block, expected: &Ty) -> Ty {
        self.scopes.push(HashMap::new());
        let ty = self.block_contents(block, expected);
        self.scopes.pop();
        ty
    }

    fn block_in_place(&mut self, block: &Block, expected: &Ty) -> Ty {
        self.block_contents(block, expected)
    }

    fn block_contents(&mut self, block: &Block, expected: &Ty) -> Ty {
        self.set_last_region(self.current_region());
        self.last_origins.clear();
        self.last_origins_exact = false;
        self.last_summary_origins.clear();
        self.last_stack_taint = false;
        self.last_stack_copy = false;
        let expected = self.resolved(expected);
        let mut ty = Ty::Void;
        for (index, stmt) in block.stmts.iter().enumerate() {
            let last = index + 1 == block.stmts.len();
            ty = self.stmt(stmt, if last { &expected } else { &Ty::Unknown });
        }
        ty = self.resolved(&ty);
        let expected_now = self.resolved(&expected);
        let produces_value = block
            .stmts
            .last()
            .map_or(false, |last| matches!(last.kind, StmtKind::Expr(_)));
        if !produces_value {
            if matches!(self.whnf(&expected_now), Ty::Infer(_)) {
                self.unify_types(&expected_now, &Ty::Void);
            } else if !is_void(&expected_now) {
                if let Some(last) = block.stmts.last() {
                    self.error(
                        last.span,
                        format!("block must end with a value of type {expected_now}"),
                    );
                } else {
                    self.error(
                        block.span,
                        format!("block must produce {expected_now}, found void"),
                    );
                }
            }
        }
        self.resolved(&ty)
    }

    fn new_storage(&mut self, header_region: RegionId) -> RegionId {
        self.push_region_node(header_region, None, RegionKind::Storage)
    }

    fn binding_storage(
        &mut self,
        value: &Expr,
        ty: &Ty,
        region: RegionId,
    ) -> (Option<RegionId>, Vec<RegionId>) {
        let refs = self
            .value_regions
            .get(&value.span)
            .map(|info| info.refs.clone())
            .unwrap_or_default();
        if !self.owns(ty) {
            return (None, refs);
        }
        if let ExprKind::Name(source) = &value.kind {
            if let Some(var) = self.lookup_var(source).cloned() {
                if self.owns(&var.ty) {
                    return (var.storage, refs);
                }
            }
        }
        (Some(self.new_storage(region)), refs)
    }

    fn binding_annotation(&mut self, stmt: &Stmt) -> Ty {
        if stmt.annotations.is_empty() {
            return Ty::Unknown;
        }
        if stmt.annotations.len() > 1 {
            self.error(stmt.span, "a binding takes one type annotation at most");
            return Ty::Unknown;
        }
        let params = self.type_params.clone();
        let saved = self.allow_fixed_array;
        self.allow_fixed_array = false;
        let ty = self.resolve_type(&stmt.annotations[0], &params);
        self.allow_fixed_array = saved;
        ty
    }

    fn check_binding(
        &mut self,
        stmt_span: Span,
        name: &str,
        mutable: bool,
        value: &Expr,
        expected_ty: Ty,
    ) {
        self.reject_reserved(name, stmt_span);
        let value_ty = self.expr(value, &expected_ty);
        self.mark_aliased(value, &value_ty);
        let ty = if matches!(self.whnf(&expected_ty), Ty::Unknown) {
            value_ty
        } else {
            self.resolved(&expected_ty)
        };
        let ty = self.resolved(&ty);
        if has_ptr(&ty) {
            if ty != Ty::Ptr {
                self.error(
                    value.span,
                    "`ptr` cannot be stored inside a container, composite, or function type",
                );
            } else if !expr_fresh_ptr(value) {
                self.error(
                    value.span,
                    "`ptr` values cannot be aliased; bind directly from an extern call, `cstr`, or `null`",
                );
            }
        }
        let regions = self.last_regions.clone();
        let home = self.current_region();
        self.ensure_store_outlives(value, &ty, home, None, "binding");
        let creator = creates_value(value);
        let primary_region = regions.first().copied().unwrap_or(home);
        let (storage, refs) = self.binding_storage(value, &ty, primary_region);
        let (places, stored, field_places, elem_places, sources) = if self.region_value_ty(&ty) {
            match self.value_regions.get(&value.span).cloned() {
                Some(info) => (
                    info.places,
                    info.stored,
                    info.field_places,
                    info.elem_places,
                    info.sources,
                ),
                None => (regions.clone(), Vec::new(), HashMap::new(), Vec::new(), Vec::new()),
            }
        } else {
            (Vec::new(), Vec::new(), HashMap::new(), Vec::new(), Vec::new())
        };
        let (handle_origin, handle_loaded) = if self.has_handle(&ty) {
            match self.expr_handle_origin_info(value) {
                Some((origin, loaded)) => (Some(origin), loaded),
                None => (None, false),
            }
        } else {
            (None, false)
        };
        let (origins, origin_exact) = self.value_origins(value);
        let summary_origins = self.summary_origins_of(value, Some(&ty));
        let self_ref = self.expr_self_ref(value);
        let callee_alloc = self.callee_alloc_expr(value, &ty);
        let (value_stack_taint, value_stack_copy) = self
            .value_regions
            .get(&value.span)
            .map_or((false, false), |info| (info.stack_taint, info.stack_copy));
        let (ty, generalized) = if mutable {
            (ty, Vec::new())
        } else {
            let env = self.env_free_infer();
            self.generalize_except(&ty, &env)
        };
        if self.report {
            self.generalized.extend(generalized);
            self.local_types
                .push((value.span, format!("binding `{name}`"), ty.clone()));
            self.typed_bindings.insert(stmt_span, ty.clone());
        }
        let var = Var {
            ty,
            decl_span: Some(stmt_span),
            mutable,
            consume: false,
            creator,
            alive: true,
            dead: false,
            unique: creator && !self_ref,
            home,
            regions,
            storage,
            refs,
            places,
            stored,
            field_places,
            field_sources: HashMap::new(),
            elem_places,
            sources,
            handle_param: false,
            handle_origin,
            handle_loaded,
            callee_alloc,
            origins,
            origin_exact,
            summary_origins,
            invalidated: false,
            self_ref,
            stack_taint: value_stack_taint,
            stack_copy: value_stack_copy,
            stack_fresh: self
                .value_regions
                .get(&value.span)
                .map_or(false, |info| info.stack_fresh),
            local_owner: true,
        };
        self.bind(name, var, stmt_span);
        self.set_last_region(self.current_region());
    }

    fn stmt(&mut self, stmt: &Stmt, expected: &Ty) -> Ty {
        if !stmt.annotations.is_empty()
            && !matches!(
                stmt.kind,
                StmtKind::Let { .. }
                    | StmtKind::Assign {
                        target: Expr {
                            kind: ExprKind::Name(_),
                            ..
                        },
                        ..
                    }
            )
        {
            self.error(stmt.span, "annotations apply only to bindings");
        }
        match &stmt.kind {
            StmtKind::Let {
                name,
                mutable,
                value,
            } => {
                let expected_ty = self.binding_annotation(stmt);
                self.check_binding(stmt.span, name, *mutable, value, expected_ty);
                self.last_origins.clear();
                self.last_origins_exact = false;
                self.last_summary_origins.clear();
                Ty::Void
            }
            StmtKind::Assign { target, value } => {
                if let ExprKind::Name(name) = &target.kind {
                    if self.lookup_var(name).is_none()
                        && !self.values.contains_key(name)
                        && !self.types.contains_key(name)
                        && !builtin_type_name(name)
                    {
                        let expected_ty = self.binding_annotation(stmt);
                        self.check_binding(stmt.span, name, false, value, expected_ty);
                        self.last_origins.clear();
                        self.last_origins_exact = false;
                        self.last_summary_origins.clear();
                        return Ty::Void;
                    }
                }
                let target_info = self.lvalue_info(target);
                let ty = target_info.ty;
                let mutable = target_info.mutable;
                let table_target = target_info.table;
                let key_expr = if table_target.is_some() {
                    match &target.kind {
                        ExprKind::Index { index, .. } => Some(index.as_ref()),
                        _ => None,
                    }
                } else {
                    None
                };
                let table_key_ty = table_target.as_ref().map(|(key_ty, _)| key_ty.clone());
                if !mutable {
                    self.error(target.span, "cannot assign to an immutable binding");
                }
                if let ExprKind::Name(name) = &target.kind {
                    if mutable && self.region_value_ty(&ty) {
                        self.error(
                            target.span,
                            format!(
                                "handle binding `{name}` cannot be reassigned; mutate its fields or elements instead"
                            ),
                        );
                    }
                }
                let value_ty = self.expr(value, &ty);
                let value_ptr_ty = self.resolved(&value_ty);
                if has_ptr(&value_ptr_ty) {
                    if value_ptr_ty != Ty::Ptr {
                        self.error(
                            value.span,
                            "`ptr` cannot be stored inside a container, composite, or function type",
                        );
                    } else if !expr_fresh_ptr(value) {
                        self.error(
                            value.span,
                            "`ptr` values cannot be aliased; assign directly from an extern call, `cstr`, or `null`",
                        );
                    }
                }
                self.mark_aliased(value, &value_ty);
                let regions = self.last_regions.clone();
                let creator = creates_value(value);
                self.typed_handle_value(value, &ty);
                self.refine(target, &value_ty);
                let primary_region = regions.first().copied().unwrap_or_else(|| self.current_region());
                let (storage, refs) = self.binding_storage(value, &value_ty, primary_region);
                let (dest_regions, owner_storage) = match &target.kind {
                    ExprKind::Name(name) => (
                        self.lookup_var(name)
                            .map(|var| vec![var.home])
                            .unwrap_or_default(),
                        None,
                    ),
                    ExprKind::Field { target: base, .. } => {
                        let root = lvalue_root(target);
                        let var = root.as_deref().and_then(|root| self.lookup_var(root));
                        (
                            self.possible_places_at(base),
                            var.and_then(|var| var.storage),
                        )
                    }
                    ExprKind::Index { target: base, .. } => {
                        let root = lvalue_root(target);
                        let var = root.as_deref().and_then(|root| self.lookup_var(root));
                        let owner_storage = if table_target.is_some() {
                            var.and_then(|var| var.storage)
                        } else {
                            None
                        };
                        (self.possible_places_at(base), owner_storage)
                    }
                    _ => (Vec::new(), None),
                };
                if !dest_regions.is_empty() {
                    self.ensure_store_outlives_many(
                        value,
                        &value_ty,
                        &dest_regions,
                        owner_storage,
                        "assignment",
                    );
                }
                let (value_stack_taint, value_stack_copy, value_stack_fresh) = self
                    .value_regions
                    .get(&value.span)
                    .map_or((false, false, false), |info| {
                        (info.stack_taint, info.stack_copy, info.stack_fresh)
                    });
                if value_stack_taint && !value_stack_copy && self.region_value_ty(&value_ty) {
                    match &target.kind {
                        ExprKind::Name(name) => {
                            let rejected = self.lookup_var(name).map_or(true, |var| {
                                !var.local_owner
                                    && var.regions.iter().any(|region| *region != STACK_REGION)
                            });
                            if rejected {
                                self.error(
                                    target.span,
                                    "cannot store stack data in a binding that may outlive the current stack frame",
                                );
                            }
                        }
                        ExprKind::Field { .. } | ExprKind::Index { .. } => {
                            if let Some(root) = lvalue_root(target) {
                                let info = self.lookup_var(&root).map(|var| {
                                    (
                                        var.local_owner,
                                        var.regions
                                            .iter()
                                            .all(|region| *region == STACK_REGION),
                                    )
                                });
                                match info {
                                    Some((local_owner, on_stack))
                                        if local_owner || on_stack =>
                                    {
                                        if let Some(var) = self.var_mut(&root) {
                                            var.stack_taint = true;
                                            var.stack_copy = false;
                                        }
                                    }
                                    Some(_) => {
                                        self.error(
                                            target.span,
                                            format!(
                                                "cannot store stack data into `{root}` because it may outlive the current stack frame"
                                            ),
                                        );
                                    }
                                    None => {
                                        self.error(
                                            target.span,
                                            "cannot store stack data in a value that may outlive the current stack frame",
                                        );
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if let (Some(key_expr), Some(key_ty)) = (key_expr, table_key_ty.as_ref()) {
                    self.mark_aliased(key_expr, key_ty);
                    if !dest_regions.is_empty() {
                        self.ensure_store_outlives_many(
                            key_expr,
                            key_ty,
                            &dest_regions,
                            owner_storage,
                            "table key",
                        );
                    }
                }
                let (value_handle_origin, value_handle_loaded) =
                    if self.has_handle(&value_ty) {
                        match self.expr_handle_origin_info(value) {
                            Some((origin, loaded)) => (Some(origin), loaded),
                            None => (None, false),
                        }
                    } else {
                        (None, false)
                    };
                let value_callee_alloc = self.callee_alloc_expr(value, &value_ty);
                let key_handle_origin = match (key_expr, table_key_ty.as_ref()) {
                    (Some(key_expr), Some(key_ty)) if self.has_handle(key_ty) => {
                        self.expr_handle_origin(key_expr)
                    }
                    _ => None,
                };
                let target_origin = match &target.kind {
                    ExprKind::Field { target: base, .. }
                    | ExprKind::Index { target: base, .. } => self.expr_handle_origin(base),
                    _ => self.expr_handle_origin(target),
                };
                if self.has_handle(&value_ty) {
                    self.check_closure_handle_store(
                        target_origin.as_deref(),
                        value_handle_origin.as_deref(),
                        target.span,
                    );
                }
                if key_handle_origin.is_some() {
                    self.check_closure_handle_store(
                        target_origin.as_deref(),
                        key_handle_origin.as_deref(),
                        target.span,
                    );
                }
                let root = match &target.kind {
                    ExprKind::Field { .. } | ExprKind::Index { .. } => lvalue_root(target),
                    _ => None,
                };
                let field_root = if matches!(&target.kind, ExprKind::Field { .. }) {
                    root.clone()
                } else {
                    None
                };
                let record_field_ref = field_root.as_deref().map_or(false, |root| {
                    self.lookup_var(root)
                        .map_or(false, |var| self.region_value_ty(&var.ty))
                }) && self.region_value_ty(&value_ty);
                let stored_refs = if let Some(info) = self.value_regions.get(&value.span) {
                    let mut regions = Vec::new();
                    Self::push_regions(&mut regions, &info.owns);
                    for region in &info.refs {
                        Self::push_region(&mut regions, *region);
                    }
                    regions
                } else {
                    Vec::new()
                };
                let value_deps = self.value_regions.get(&value.span).cloned();
                let value_self_ref = self.expr_self_ref(value);
                if matches!(target.kind, ExprKind::Field { .. } | ExprKind::Index { .. }) {
                    if let Some(root) = lvalue_root(target) {
                        if expr_references_name(value, &root) {
                            self.mark_store_self_ref(&root);
                        }
                    }
                }
                if let ExprKind::Name(name) = &target.kind {
                    if let Some(var) = self.var_mut(name) {
                        var.regions = regions;
                        var.alive = true;
                        var.dead = false;
                        var.invalidated = false;
                        var.unique = creator;
                        var.storage = storage;
                        var.refs = refs;
                        if let Some(info) = &value_deps {
                            var.places = info.places.clone();
                            var.stored = info.stored.clone();
                            var.field_places = info.field_places.clone();
                            var.elem_places = info.elem_places.clone();
                            var.sources = info.sources.clone();
                            var.origins = info.origins.clone();
                            var.origin_exact = info.origin_exact;
                            var.summary_origins = info.summary_origins.clone();
                        } else {
                            var.places.clear();
                            var.stored.clear();
                            var.field_places.clear();
                            var.elem_places.clear();
                            var.sources.clear();
                            var.origins.clear();
                            var.origin_exact = false;
                            var.summary_origins.clear();
                        }
                        var.self_ref = value_self_ref;
                        var.stack_taint = value_stack_taint;
                        var.stack_copy = value_stack_copy;
                        var.stack_fresh = value_stack_fresh;
                        if !var.handle_param {
                            var.handle_origin = value_handle_origin;
                            var.handle_loaded = value_handle_loaded;
                        }
                        var.callee_alloc = value_callee_alloc;
                    }
                } else if matches!(target.kind, ExprKind::Field { .. } | ExprKind::Index { .. }) {
                    let stores_handle = self.region_value_ty(&value_ty);
                    let field_name = match &target.kind {
                        ExprKind::Field { name, .. } => Some(name.clone()),
                        _ => None,
                    };
                    let is_index = matches!(target.kind, ExprKind::Index { .. });
                    let mut places_to_store = Vec::new();
                    let mut value_places_to_store = Vec::new();
                    if stores_handle {
                        if let Some(info) = &value_deps {
                            for place in info.places.iter().chain(info.stored.iter()) {
                                Self::push_region(&mut places_to_store, *place);
                                Self::push_region(&mut value_places_to_store, *place);
                            }
                        }
                    }
                    if table_target.is_some() {
                        if let (Some(key_expr), Some(key_ty)) =
                            (key_expr, table_key_ty.as_ref())
                        {
                            if self.region_value_ty(key_ty) {
                                if let Some(info) = self.value_regions.get(&key_expr.span) {
                                    for place in info.places.iter().chain(info.stored.iter()) {
                                        Self::push_region(&mut places_to_store, *place);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(root) = root.as_deref() {
                        self.record_store_root(
                            root,
                            field_name.as_deref(),
                            is_index,
                            table_target.is_some(),
                            stores_handle,
                            &places_to_store,
                            &value_places_to_store,
                            value_deps
                                .as_ref()
                                .map(|info| info.sources.as_slice())
                                .unwrap_or(&[]),
                            &stored_refs,
                            record_field_ref,
                        );
                    }
                }
                let summary_dest = match &target.kind {
                    ExprKind::Field { target: base, .. }
                    | ExprKind::Index { target: base, .. } => {
                        Some(self.summary_origins_of(base, None))
                    }
                    _ => None,
                };
                if let Some(dest_origins) = summary_dest {
                    if self.has_handle(&value_ty) {
                        let value_origins = self.summary_origins_of(value, Some(&value_ty));
                        self.record_summary_store(&dest_origins, &value_origins);
                    }
                    if let (Some(key_expr), Some(key_ty)) = (key_expr, table_key_ty.as_ref()) {
                        if self.has_handle(key_ty) {
                            let key_origins = self.summary_origins_of(key_expr, Some(key_ty));
                            self.record_summary_store(&dest_origins, &key_origins);
                        }
                    }
                }
                self.set_last_region(self.current_region());
                self.last_origins.clear();
                self.last_origins_exact = false;
                self.last_summary_origins.clear();
                Ty::Void
            }
            StmtKind::Expr(expr) => {
                let ty = self.expr(expr, expected);
                let resolved = self.resolved(&ty);
                if has_unknown(&resolved) {
                    self.report_unresolved_type(expr.span, "expression", &resolved);
                }
                ty
            }
        }
    }

    fn bind(&mut self, name: &str, var: Var, span: Span) {
        let duplicate = self
            .scopes
            .last()
            .map(|scope| scope.contains_key(name))
            .unwrap_or(false);
        if duplicate {
            self.error(span, format!("`{name}` is already bound in this scope"));
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), var);
        }
    }

    fn refine(&mut self, target: &Expr, value: &Ty) {
        let ExprKind::Name(name) = &target.kind else {
            return;
        };
        let value = self.resolved(value);
        if !matches!(value, Ty::Int(_)) {
            return;
        }
        for scope in self.scopes.iter_mut().rev() {
            if let Some(var) = scope.get_mut(name) {
                if matches!(var.ty, Ty::IntLit) {
                    var.ty = value.clone();
                    if self.report {
                        if let Some(span) = var.decl_span {
                            self.typed_bindings.insert(span, value.clone());
                        }
                    }
                }
                return;
            }
        }
    }

    fn lookup_var(&self, name: &str) -> Option<&Var> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name))
    }

    fn lookup_var_at(&self, name: &str) -> Option<(usize, &Var)> {
        self.scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, scope)| scope.get(name).map(|var| (index, var)))
    }

    fn outside_loop(&self, scope: usize) -> bool {
        self.loop_frames.iter().any(|&base| scope < base)
    }

    fn note_capture(&mut self, scope: usize, name: &str) {
        let mut captured = false;
        for frame in &mut self.closure_frames {
            if scope < frame.base {
                frame.captured = true;
                captured = true;
            }
        }
        if captured {
            if let Some(var) = self.scopes.get_mut(scope).and_then(|scope| scope.get_mut(name)) {
                var.unique = false;
            }
        }
    }

    fn expr_handle_origin_info(&self, expr: &Expr) -> Option<(String, bool)> {
        match &expr.kind {
            ExprKind::Name(name) => self
                .lookup_var(name)
                .and_then(|var| var.handle_origin.clone().map(|origin| (origin, var.handle_loaded))),
            ExprKind::Field { target, .. }
            | ExprKind::Index { target, .. }
            | ExprKind::Slice { target, .. } => self
                .expr_handle_origin_info(target)
                .map(|(origin, _)| (origin, true)),
            ExprKind::Variant { payload, .. } => {
                payload.iter().find_map(|arg| self.expr_handle_origin_info(arg))
            }
            ExprKind::Call { callee, args } => self
                .expr_handle_origin_info(callee)
                .or_else(|| args.iter().find_map(|arg| self.expr_handle_origin_info(arg))),
            ExprKind::List(values) => values
                .iter()
                .find_map(|value| self.expr_handle_origin_info(value)),
            ExprKind::Or { value, fallback } => self
                .expr_handle_origin_info(value)
                .or_else(|| self.expr_handle_origin_info(fallback)),
            _ => None,
        }
    }

    fn expr_handle_origin(&self, expr: &Expr) -> Option<String> {
        self.expr_handle_origin_info(expr).map(|(origin, _)| origin)
    }

    fn mark_aliased(&mut self, expr: &Expr, ty: &Ty) {
        if !self.has_handle(ty) && !self.owns(ty) {
            return;
        }
        if matches!(expr.kind, ExprKind::Field { .. }) && !self.has_owning(ty) {
            return;
        }
        if let Some(root) = lvalue_root(expr) {
            if let Some(var) = self.var_mut(&root) {
                var.unique = false;
            }
        }
    }

    fn var_mut(&mut self, name: &str) -> Option<&mut Var> {
        self.scopes
            .iter_mut()
            .rev()
            .find_map(|scope| scope.get_mut(name))
    }

    fn expr_self_ref(&self, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Name(name) => self
                .lookup_var(name)
                .map_or(false, |var| var.self_ref),
            ExprKind::Field { target, .. }
            | ExprKind::Index { target, .. } => self.expr_self_ref(target),
            ExprKind::Slice { target, .. } => self.expr_self_ref(target),
            ExprKind::Variant { payload, .. } => payload.iter().any(|arg| self.expr_self_ref(arg)),
            ExprKind::Call { callee, args } => {
                let name = match &callee.kind {
                    ExprKind::Name(name) => name.as_str(),
                    _ => return false,
                };
                match name {
                    "clone" | "transmute/deep" => args
                        .first()
                        .map_or(false, |arg| self.expr_self_ref(arg)),
                    _ => false,
                }
            }
            ExprKind::List(values) => values.iter().any(|value| self.expr_self_ref(value)),
            ExprKind::Or { value, fallback } => {
                self.expr_self_ref(value) || self.expr_self_ref(fallback)
            }
            _ => false,
        }
    }

    fn moved_message(name: &str, var: &Var) -> String {
        if var.invalidated {
            format!(
                "binding `{name}` has already been moved: its storage was invalidated"
            )
        } else {
            format!("binding `{name}` has already been moved")
        }
    }

    fn lvalue(&mut self, expr: &Expr) -> (Ty, bool) {
        let info = self.lvalue_info(expr);
        (info.ty, info.mutable)
    }

    fn lvalue_info(&mut self, expr: &Expr) -> LvalueInfo {
        let info = self.lvalue_inner(expr);
        if self.report {
            let ty = self.resolved(&info.ty);
            self.typed_exprs.insert(expr.span, ty);
        }
        info
    }

    fn lvalue_inner(&mut self, expr: &Expr) -> LvalueInfo {
        match &expr.kind {
            ExprKind::Name(name) => {
                if let Some((index, var)) = self
                    .lookup_var_at(name)
                    .map(|(index, var)| (index, var.clone()))
                {
                    self.note_capture(index, name);
                    if !var.alive {
                        self.error(expr.span, Self::moved_message(name, &var));
                    }
                    return LvalueInfo {
                        ty: self.instantiate(&var.ty),
                        mutable: var.mutable,
                        table: None,
                    };
                }
                if self.values.contains_key(name) {
                    self.error(
                        expr.span,
                        format!("`{name}` is a top-level value and cannot be assigned"),
                    );
                } else {
                    self.error(expr.span, format!("unknown binding `{name}`"));
                }
                LvalueInfo {
                    ty: Ty::Unknown,
                    mutable: false,
                    table: None,
                }
            }
            ExprKind::Field { target, name } => {
                let base = self.lvalue_info(target);
                let ty = self.field_type(&base.ty, name, expr.span);
                LvalueInfo {
                    ty,
                    mutable: base.mutable,
                    table: None,
                }
            }
            ExprKind::Index { target, index } => {
                let base = self.lvalue_info(target);
                let base_ty = self.resolved(&base.ty);
                if let Some((key_ty, val_ty)) = self.table_types(&base_ty) {
                    let regions = self.last_regions.clone();
                    self.expr(index, &key_ty);
                    self.set_last_regions(&regions);
                    return LvalueInfo {
                        ty: val_ty.clone(),
                        mutable: base.mutable,
                        table: Some((key_ty, val_ty)),
                    };
                }
                self.size_expr(index);
                let ty = self.element_type(&base_ty, expr.span);
                LvalueInfo {
                    ty,
                    mutable: base.mutable,
                    table: None,
                }
            }
            _ => {
                self.error(expr.span, "this expression cannot be assigned");
                LvalueInfo {
                    ty: Ty::Unknown,
                    mutable: false,
                    table: None,
                }
            }
        }
    }

    fn expr(&mut self, expr: &Expr, expected: &Ty) -> Ty {
        let actual = self.expr_inner(expr, expected);
        let own_regions = self.last_regions.clone();
        let actual = self.resolved(&actual);
        self.expect(expr.span, expected, &actual);
        let mut ty = self.resolved(&actual);
        let expected_ty = self.resolved(expected);
        if matches!(ty, Ty::IntLit) {
            match expected_ty {
                Ty::Int(int) => ty = Ty::Int(int),
                Ty::Float(float) => ty = Ty::Float(float),
                _ => {}
            }
        }
        if self.report {
            self.typed_exprs.insert(expr.span, ty.clone());
            if matches!(expr.kind, ExprKind::Call { .. }) {
                if let Some(info) = self.typed_calls.get_mut(&expr.span) {
                    info.ret = ty.clone();
                }
            }
        }
        self.record_value_regions(expr, &ty, &own_regions);
        if let Some(info) = self.value_regions.get(&expr.span) {
            self.last_origins = info.origins.clone();
            self.last_origins_exact = info.origin_exact;
            self.last_summary_origins = info.summary_origins.clone();
            self.last_stack_taint = info.stack_taint;
            self.last_stack_copy = info.stack_copy;
        } else {
            self.last_origins.clear();
            self.last_origins_exact = false;
            self.last_summary_origins.clear();
            self.last_stack_taint = false;
            self.last_stack_copy = false;
        }
        ty
    }

    fn region_value_ty(&self, ty: &Ty) -> bool {
        match self.resolved(ty) {
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) | Ty::Option(_) | Ty::Result(..) => {
                true
            }
            Ty::Named(name, _) => matches!(
                self.types.get(&name).map(|def| &def.shape),
                Some(TypeShape::Product(_) | TypeShape::Union(_))
            ),
            _ => false,
        }
    }

    fn is_unboxed_option(&self, ty: &Ty) -> bool {
        let resolved = self.resolved(ty);
        let Ty::Option(item) = resolved else {
            return false;
        };
        match self.resolved(&item) {
            Ty::Result(..) => true,
            Ty::Named(name, _) => matches!(
                self.types.get(&name).map(|def| &def.shape),
                Some(TypeShape::Product(_) | TypeShape::Union(_) | TypeShape::Enum(_))
            ),
            _ => false,
        }
    }

    fn push_region(out: &mut Vec<RegionId>, region: RegionId) {
        if !out.contains(&region) {
            out.push(region);
        }
    }

    fn push_regions(out: &mut Vec<RegionId>, regions: &[RegionId]) {
        for region in regions {
            Self::push_region(out, *region);
        }
    }

    fn set_last_region(&mut self, region: RegionId) {
        self.last_regions.clear();
        self.last_regions.push(region);
    }

    fn set_last_regions(&mut self, regions: &[RegionId]) {
        self.last_regions.clear();
        Self::push_regions(&mut self.last_regions, regions);
    }

    fn push_origin(out: &mut Vec<String>, origin: &str) {
        if !out.iter().any(|existing| existing == origin) {
            out.push(origin.to_string());
        }
    }

    fn extend_origins(out: &mut Vec<String>, origins: &[String]) {
        for origin in origins {
            Self::push_origin(out, origin);
        }
    }

    fn value_origins(&self, expr: &Expr) -> (Vec<String>, bool) {
        self.value_regions.get(&expr.span).map_or_else(
            || (Vec::new(), false),
            |info| (info.origins.clone(), info.origin_exact),
        )
    }

    fn append_expr_full(&self, expr: &Expr, out: &mut Vec<RegionId>) {
        if let Some(info) = self.value_regions.get(&expr.span) {
            for region in &info.owns {
                Self::push_region(out, *region);
            }
            for region in &info.refs {
                Self::push_region(out, *region);
            }
        }
    }

    fn block_result_expr(block: &Block) -> Option<&Expr> {
        match block.stmts.last().map(|stmt| &stmt.kind) {
            Some(StmtKind::Expr(expr)) => Some(expr),
            _ => None,
        }
    }

    fn record_value_regions(&mut self, expr: &Expr, ty: &Ty, own_regions: &[RegionId]) {
        if !self.region_value_ty(ty) {
            return;
        }
        let stack_backed = !self.at_top_level;
        let mut stack_taint = false;
        let mut stack_copy = false;
        let mut stack_fresh = false;
        let mut owns = Vec::new();
        let mut refs = Vec::new();
        let mut places = Vec::new();
        let mut stored = Vec::new();
        let mut field_places: HashMap<String, Vec<RegionId>> = HashMap::new();
        let mut elem_places = Vec::new();
        let mut sources = Vec::new();
        let mut origins = Vec::new();
        let mut origin_exact = false;
        let mut explicit_places = false;
        match &expr.kind {
            ExprKind::Name(name) => {
                explicit_places = true;
                if let Some(var) = self.lookup_var(name) {
                    stack_taint = var.stack_taint;
                    stack_copy = var.stack_copy;
                    stack_fresh = var.stack_fresh;
                    for region in &var.refs {
                        Self::push_region(&mut refs, *region);
                    }
                    for region in &var.places {
                        Self::push_region(&mut places, *region);
                    }
                    for region in &var.stored {
                        Self::push_region(&mut stored, *region);
                    }
                    field_places = var.field_places.clone();
                    elem_places = var.elem_places.clone();
                    Self::push_origin(&mut sources, name);
                    for source in &var.sources {
                        Self::push_origin(&mut sources, source);
                    }
                    origins = var.origins.clone();
                    origin_exact = var.origin_exact;
                }
            }
            ExprKind::Field { target, name } => {
                explicit_places = true;
                self.append_expr_full(target, &mut refs);
                if let Some(info) = self.value_regions.get(&target.span).cloned() {
                    stack_taint = info.stack_taint;
                    stack_copy = info.stack_copy;
                    origins = info.origins.clone();
                    origin_exact = info.origin_exact;
                    if let Some(field_regions) = info.field_places.get(name) {
                        for region in field_regions {
                            Self::push_region(&mut places, *region);
                        }
                    } else if !info.stored.is_empty() {
                        for region in &info.stored {
                            Self::push_region(&mut places, *region);
                        }
                    } else {
                        for region in &info.places {
                            Self::push_region(&mut places, *region);
                        }
                    }
                    for region in &info.stored {
                        Self::push_region(&mut stored, *region);
                    }
                    for source in &info.sources {
                        if let Some(var) = self.lookup_var(source) {
                            if let Some(field_regions) = var.field_places.get(name) {
                                for region in field_regions {
                                    Self::push_region(&mut places, *region);
                                }
                            }
                            if let Some(field_sources) = var.field_sources.get(name) {
                                for field_source in field_sources {
                                    Self::push_origin(&mut sources, field_source);
                                }
                            }
                        }
                    }
                }
            }
            ExprKind::Index { target, .. } => {
                explicit_places = true;
                self.append_expr_full(target, &mut refs);
                if let Some(info) = self.value_regions.get(&target.span).cloned() {
                    stack_taint = info.stack_taint;
                    stack_copy = info.stack_copy;
                    origins = info.origins.clone();
                    origin_exact = info.origin_exact;
                    if !info.elem_places.is_empty() {
                        for region in &info.elem_places {
                            Self::push_region(&mut places, *region);
                        }
                    } else if !info.stored.is_empty() {
                        for region in &info.stored {
                            Self::push_region(&mut places, *region);
                        }
                    } else {
                        for region in &info.places {
                            Self::push_region(&mut places, *region);
                        }
                    }
                    for region in &info.stored {
                        Self::push_region(&mut stored, *region);
                    }
                }
            }
            ExprKind::Slice { target, .. } => {
                explicit_places = true;
                if let Some(info) = self.value_regions.get(&target.span).cloned() {
                    stack_taint = info.stack_taint;
                    stack_copy = false;
                    origins = info.origins.clone();
                    origin_exact = info.origin_exact;
                    for region in &info.refs {
                        Self::push_region(&mut refs, *region);
                    }
                    for region in &info.places {
                        Self::push_region(&mut places, *region);
                    }
                    for region in &info.stored {
                        Self::push_region(&mut stored, *region);
                    }
                    field_places = info.field_places.clone();
                    elem_places = info.elem_places.clone();
                }
            }
            ExprKind::Str(_) => {
                explicit_places = true;
                stack_taint = stack_backed;
                stack_copy = stack_backed;
            }
            ExprKind::List(values) => {
                explicit_places = true;
                let mut all_copy = true;
                let mut any_noncopy_taint = false;
                let mut any_taint = false;
                for value in values {
                    let (v_taint, v_copy) = self.expr_stack_flags_any(value);
                    self.append_expr_full(value, &mut refs);
                    if let Some(info) = self.value_regions.get(&value.span).cloned() {
                        for region in info.places.iter().chain(info.stored.iter()) {
                            Self::push_region(&mut elem_places, *region);
                            Self::push_region(&mut stored, *region);
                        }
                    }
                    any_taint |= v_taint;
                    all_copy &= v_copy;
                    if v_taint && !v_copy {
                        any_noncopy_taint = true;
                    }
                }
                if stack_backed {
                    stack_taint = true;
                    stack_copy = all_copy && !any_noncopy_taint;
                    let _ = any_taint;
                } else {
                    stack_taint = false;
                    stack_copy = false;
                }
            }
            ExprKind::Variant { name, payload } => {
                for arg in payload {
                    self.append_expr_full(arg, &mut refs);
                }
                explicit_places = true;
                let payload_flags = payload
                    .first()
                    .map(|arg| self.expr_stack_flags_any(arg))
                    .unwrap_or((false, true));
                if self.is_unboxed_option(ty) {
                    if name != "none" {
                        stack_taint = payload_flags.0;
                        stack_copy = payload_flags.1;
                    } else {
                        stack_taint = false;
                        stack_copy = false;
                    }
                } else {
                    stack_taint = stack_backed || payload_flags.0;
                    stack_copy = stack_backed && payload_flags.1;
                }
                let payload_info = payload
                    .first()
                    .and_then(|arg| self.value_regions.get(&arg.span).cloned());
                if self.is_unboxed_option(ty) {
                    if name != "none" {
                        if let Some(info) = payload_info {
                            for region in &info.places {
                                Self::push_region(&mut places, *region);
                            }
                            for region in &info.stored {
                                Self::push_region(&mut stored, *region);
                            }
                            origins = info.origins;
                            origin_exact = info.origin_exact;
                            field_places = info.field_places;
                            elem_places = info.elem_places;
                            sources = info.sources;
                        }
                    }
                } else {
                    Self::push_regions(&mut places, own_regions);
                    if let Some(info) = payload_info {
                        for region in info.places.iter().chain(info.stored.iter()) {
                            Self::push_region(&mut stored, *region);
                        }
                        field_places = info.field_places;
                        elem_places = info.elem_places;
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                let (call_taint, call_copy) = self.call_result_stack_flags(expr, ty, own_regions[0]);
                stack_taint = call_taint;
                stack_copy = call_copy;
                stack_fresh = self.call_result_fresh(expr);
                let ExprKind::Name(name) = &callee.kind else {
                    explicit_places = true;
                    for arg in args {
                        self.append_expr_full(arg, &mut refs);
                        if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                            for region in info.places.iter().chain(info.stored.iter()) {
                                Self::push_region(&mut stored, *region);
                            }
                        }
                    }
                    return self.finish_value_regions(
                        expr,
                        ty,
                        own_regions,
                        stack_taint,
                        stack_copy,
                        stack_fresh,
                        RegionDepsSeed {
                            refs,
                            places,
                            stored,
                            field_places,
                            elem_places,
                            sources,
                            origins,
                            origin_exact,
                            explicit_places,
                        },
                    );
                };
                match name.as_str() {
                    "new" => {
                        if args.len() > 1 {
                            match &args[1].kind {
                                ExprKind::NamedFields(fields) => {
                                    for (field, value) in fields {
                                        self.append_expr_full(value, &mut refs);
                                        if let Some(info) = self.value_regions.get(&value.span).cloned() {
                                            let entry = field_places.entry(field.clone()).or_default();
                                            for region in info.places.iter().chain(info.stored.iter()) {
                                                Self::push_region(entry, *region);
                                                Self::push_region(&mut stored, *region);
                                            }
                                        }
                                    }
                                }
                                ExprKind::List(values) => {
                                    for value in values {
                                        self.append_expr_full(value, &mut refs);
                                        if let Some(info) = self.value_regions.get(&value.span).cloned() {
                                            for region in info.places.iter().chain(info.stored.iter()) {
                                                Self::push_region(&mut elem_places, *region);
                                                Self::push_region(&mut stored, *region);
                                            }
                                        }
                                    }
                                }
                                _ if !matches!(
                                    self.resolved(ty),
                                    Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..)
                                ) => {
                                    let resolved_ty = self.resolved(ty);
                                    let product = self.product_fields(&resolved_ty).unwrap_or_default();
                                    for (index, arg) in args[1..].iter().enumerate() {
                                        self.append_expr_full(arg, &mut refs);
                                        if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                                            let add_to_field = |field_places: &mut HashMap<String, Vec<RegionId>>, stored: &mut Vec<RegionId>| {
                                                if let Some((field, _)) = product.get(index) {
                                                    let entry = field_places.entry(field.clone()).or_default();
                                                    for region in info.places.iter().chain(info.stored.iter()) {
                                                        Self::push_region(entry, *region);
                                                        Self::push_region(stored, *region);
                                                    }
                                                } else {
                                                    for region in info.places.iter().chain(info.stored.iter()) {
                                                        Self::push_region(stored, *region);
                                                    }
                                                }
                                            };
                                            add_to_field(&mut field_places, &mut stored);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "copy" | "clone" => {
                        if let Some(arg) = args.first() {
                            if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                                if name == "copy" {
                                    self.append_expr_full(arg, &mut refs);
                                    explicit_places = true;
                                    for region in &info.places {
                                        Self::push_region(&mut places, *region);
                                    }
                                    for region in &info.stored {
                                        Self::push_region(&mut stored, *region);
                                    }
                                    if places.is_empty() {
                                        Self::push_regions(&mut places, own_regions);
                                    }
                                    field_places = info.field_places;
                                    elem_places = info.elem_places;
                                } else {
                                    // clone reallocates its handle graph in the destination region
                                    explicit_places = true;
                                    Self::push_regions(&mut places, own_regions);
                                    Self::push_regions(&mut stored, own_regions);
                                    if !info.elem_places.is_empty() {
                                        Self::push_regions(&mut elem_places, own_regions);
                                    }
                                }
                            }
                        }
                    }
                    "map" => {
                        if let Some(arg) = args.get(1) {
                            if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                                for region in &info.refs {
                                    Self::push_region(&mut refs, *region);
                                }
                            }
                        }
                    }
                    "table-entries" => {
                        Self::push_regions(&mut refs, own_regions);
                        let entry_types = match self.resolved(ty) {
                            Ty::Slice(item) => match &*item {
                                Ty::Named(name, args) if name == "table-entry" && args.len() == 2 => {
                                    Some((args[0].clone(), args[1].clone()))
                                }
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some((key_ty, val_ty)) = entry_types {
                            if self.has_handle(&key_ty) || self.has_handle(&val_ty) {
                                if let Some(arg) = args.first() {
                                    if let Some(info) =
                                        self.value_regions.get(&arg.span).cloned()
                                    {
                                        Self::push_regions(&mut refs, &info.owns);
                                        for region in info
                                            .refs
                                            .iter()
                                            .chain(info.places.iter())
                                            .chain(info.stored.iter())
                                            .chain(info.elem_places.iter())
                                        {
                                            Self::push_region(&mut refs, *region);
                                        }
                                        for regions in info.field_places.values() {
                                            for region in regions {
                                                Self::push_region(&mut refs, *region);
                                            }
                                        }
                                    }
                                    if let ExprKind::Name(name) = &arg.kind {
                                        if let Some(var) = self.lookup_var(name) {
                                            if let Some(storage) = var.storage {
                                                Self::push_region(&mut refs, storage);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    "transmute" | "transmute/deep" | "escape" => {
                        explicit_places = true;
                        if let Some(arg) = args.first() {
                            if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                                for region in &info.refs {
                                    Self::push_region(&mut refs, *region);
                                }
                                if name == "transmute/deep" || name == "escape" {
                                    Self::push_regions(&mut places, own_regions);
                                    field_places = info.field_places;
                                    elem_places = info.elem_places;
                                    for region in &info.stored {
                                        Self::push_region(&mut stored, *region);
                                    }
                                } else {
                                    for region in &info.places {
                                        Self::push_region(&mut places, *region);
                                    }
                                    if places.is_empty() {
                                        Self::push_regions(&mut places, own_regions);
                                    }
                                    field_places = info.field_places;
                                    elem_places = info.elem_places;
                                    for region in &info.stored {
                                        Self::push_region(&mut stored, *region);
                                    }
                                }
                            } else {
                                Self::push_regions(&mut places, own_regions);
                            }
                        }
                    }
                    _ if self.types.contains_key(name) => {
                        let resolved_ty = self.resolved(ty);
                        let product = self.product_fields(&resolved_ty).unwrap_or_default();
                        for (index, arg) in args.iter().enumerate() {
                            self.append_expr_full(arg, &mut refs);
                            if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                                if let Some((field, _)) = product.get(index) {
                                    let entry = field_places.entry(field.clone()).or_default();
                                    for region in info.places.iter().chain(info.stored.iter()) {
                                        Self::push_region(entry, *region);
                                    }
                                }
                                for region in info.places.iter().chain(info.stored.iter()) {
                                    Self::push_region(&mut stored, *region);
                                }
                            }
                        }
                    }
                    _ => {
                        if let Some(sig) = self
                            .values
                            .get(name)
                            .and_then(|def| def.sig.as_ref())
                        {
                            if !sig.summary.returns.is_empty() {
                                let mut ret_places = Vec::new();
                                let mut ret_stored = Vec::new();
                                let mut ret_refs = Vec::new();
                                let mut ret_fields: HashMap<String, Vec<RegionId>> =
                                    HashMap::new();
                                let mut ret_elem = Vec::new();
                                let mut ret_sources = Vec::new();
                                for origin in &sig.summary.returns {
                                    match origin {
                                        Origin::Param(index) => {
                                            let Some(arg) = args.get(*index) else {
                                                continue;
                                            };
                                            if let Some(info) =
                                                self.value_regions.get(&arg.span).cloned()
                                            {
                                                for region in info.places {
                                                    Self::push_region(&mut ret_places, region);
                                                }
                                                for region in info.stored {
                                                    Self::push_region(&mut ret_stored, region);
                                                }
                                                for region in info.refs {
                                                    Self::push_region(&mut ret_refs, region);
                                                }
                                                for (field, regions) in info.field_places {
                                                    let entry =
                                                        ret_fields.entry(field).or_default();
                                                    for region in regions {
                                                        Self::push_region(entry, region);
                                                    }
                                                }
                                                for region in info.elem_places {
                                                    Self::push_region(&mut ret_elem, region);
                                                }
                                                for source in info.sources {
                                                    Self::push_origin(&mut ret_sources, &source);
                                                }
                                            } else {
                                                for region in self.argument_own_regions(arg) {
                                                    Self::push_region(&mut ret_places, region);
                                                }
                                            }
                                        }
                                        Origin::Inside(index) => {
                                            let Some(arg) = args.get(*index) else {
                                                continue;
                                            };
                                            let (loaded, stored) =
                                                self.loaded_out_metadata(arg);
                                            for region in loaded {
                                                Self::push_region(&mut ret_places, region);
                                            }
                                            for region in stored {
                                                Self::push_region(&mut ret_stored, region);
                                            }
                                            if let Some(info) =
                                                self.value_regions.get(&arg.span).cloned()
                                            {
                                                Self::push_regions(&mut ret_refs, &info.owns);
                                                for region in info.refs {
                                                    Self::push_region(&mut ret_refs, region);
                                                }
                                                for source in info.sources {
                                                    Self::push_origin(&mut ret_sources, &source);
                                                }
                                            }
                                        }
                                        other => {
                                            for region in
                                                self.summary_origin_regions(*other, args)
                                            {
                                                Self::push_region(&mut ret_places, region);
                                            }
                                        }
                                    }
                                }
                                if !ret_places.is_empty() || !ret_stored.is_empty() {
                                    explicit_places = true;
                                    places = ret_places;
                                    stored = ret_stored;
                                    refs = ret_refs;
                                    field_places = ret_fields;
                                    elem_places = ret_elem;
                                    sources = ret_sources;
                                }
                            }
                        }
                    }
                }
            }
            ExprKind::Or { value, fallback } => {
                explicit_places = true;
                self.append_expr_full(value, &mut refs);
                self.append_expr_full(fallback, &mut refs);
                let (value_taint, value_copy) = self.expr_stack_flags_any(value);
                let (fallback_taint, fallback_copy) = if matches!(fallback.kind, ExprKind::Fail) {
                    (false, true)
                } else {
                    self.expr_stack_flags_any(fallback)
                };
                let any = value_taint || fallback_taint;
                stack_taint = any;
                stack_copy = any
                    && (!value_taint || value_copy)
                    && (!fallback_taint || fallback_copy);
                for part in [value.as_ref(), fallback] {
                    if let Some(info) = self.value_regions.get(&part.span).cloned() {
                        Self::push_regions(&mut owns, &info.owns);
                        for region in info.places.iter().chain(info.stored.iter()) {
                            Self::push_region(&mut places, *region);
                            Self::push_region(&mut stored, *region);
                        }
                        if info.places.is_empty() {
                            Self::push_regions(&mut places, &info.owns);
                        }
                        for (field, regions) in info.field_places {
                            let entry = field_places.entry(field).or_default();
                            for region in regions {
                                Self::push_region(entry, region);
                            }
                        }
                        Self::push_regions(&mut elem_places, &info.elem_places);
                    }
                }
                let mut exact = true;
                let mut found = false;
                for part in [value.as_ref(), fallback] {
                    if matches!(part.kind, ExprKind::Fail) {
                        continue;
                    }
                    if let Some(info) = self.value_regions.get(&part.span) {
                        found = true;
                        Self::extend_origins(&mut origins, &info.origins);
                        exact &= info.origin_exact;
                    } else {
                        exact = false;
                    }
                }
                origin_exact = found && exact;
            }
            ExprKind::If { branches, otherwise } => {
                explicit_places = true;
                let mut results: Vec<&Expr> = Vec::new();
                for branch in branches {
                    if let Some(result) = Self::block_result_expr(&branch.body) {
                        results.push(result);
                    }
                }
                if let Some(otherwise) = otherwise {
                    if let Some(result) = Self::block_result_expr(otherwise) {
                        results.push(result);
                    }
                }
                for result in results {
                    if let Some(info) = self.value_regions.get(&result.span).cloned() {
                        Self::push_regions(&mut owns, &info.owns);
                        if !info.places.is_empty() {
                            Self::push_regions(&mut places, &info.places);
                        } else {
                            Self::push_regions(&mut places, &info.owns);
                        }
                        Self::push_regions(&mut refs, &info.refs);
                        Self::push_regions(&mut stored, &info.stored);
                        Self::push_regions(&mut elem_places, &info.elem_places);
                        Self::extend_origins(&mut sources, &info.sources);
                        for (field, regions) in info.field_places {
                            let entry = field_places.entry(field).or_default();
                            for region in regions {
                                Self::push_region(entry, region);
                            }
                        }
                    }
                }
                if owns.is_empty() && places.is_empty() {
                    Self::push_regions(&mut owns, own_regions);
                    Self::push_regions(&mut places, own_regions);
                }
                origins = self.last_origins.clone();
                origin_exact = self.last_origins_exact;
                stack_taint = self.last_stack_taint;
                stack_copy = self.last_stack_copy;
            }
            ExprKind::Match { arms, .. } => {
                explicit_places = true;
                for arm in arms {
                    if let Some(result) = Self::block_result_expr(&arm.body) {
                        if let Some(info) = self.value_regions.get(&result.span).cloned() {
                            Self::push_regions(&mut owns, &info.owns);
                            if !info.places.is_empty() {
                                Self::push_regions(&mut places, &info.places);
                            } else {
                                Self::push_regions(&mut places, &info.owns);
                            }
                            Self::push_regions(&mut refs, &info.refs);
                            Self::push_regions(&mut stored, &info.stored);
                            Self::push_regions(&mut elem_places, &info.elem_places);
                            Self::extend_origins(&mut sources, &info.sources);
                            for (field, regions) in info.field_places {
                                let entry = field_places.entry(field).or_default();
                                for region in regions {
                                    Self::push_region(entry, region);
                                }
                            }
                        }
                    }
                }
                if owns.is_empty() && places.is_empty() {
                    Self::push_regions(&mut owns, own_regions);
                    Self::push_regions(&mut places, own_regions);
                }
                origins = self.last_origins.clone();
                origin_exact = self.last_origins_exact;
                stack_taint = self.last_stack_taint;
                stack_copy = self.last_stack_copy;
            }
            ExprKind::Using { .. } => {
                origins = self.last_origins.clone();
                origin_exact = self.last_origins_exact;
                stack_taint = self.last_stack_taint;
                stack_copy = self.last_stack_copy;
            }
            _ => {}
        }
        if !explicit_places {
            Self::push_regions(&mut places, own_regions);
        }
        let owns = if self.is_unboxed_option(ty)
            && matches!(&expr.kind, ExprKind::Variant { name, .. } if name == "none")
        {
            places.clear();
            stored.clear();
            field_places.clear();
            elem_places.clear();
            sources.clear();
            Vec::new()
        } else {
            if owns.is_empty() {
                Self::push_regions(&mut owns, own_regions);
            }
            owns
        };
        if !owns.is_empty() || !places.is_empty() {
            let mut result_regions = Vec::new();
            Self::push_regions(&mut result_regions, &owns);
            Self::push_regions(&mut result_regions, &places);
            self.set_last_regions(&result_regions);
        }
        let summary_origins = if self.has_handle(ty) {
            self.summary_origins_of(expr, Some(ty))
        } else {
            BTreeSet::new()
        };
        self.value_regions.insert(
            expr.span,
            RegionDeps {
                owns,
                refs,
                places,
                stored,
                field_places,
                elem_places,
                sources,
                origins,
                origin_exact,
                summary_origins,
                stack_taint,
                stack_copy,
                stack_fresh,
            },
        );
    }

    fn finish_value_regions(
        &mut self,
        expr: &Expr,
        ty: &Ty,
        own_regions: &[RegionId],
        stack_taint: bool,
        stack_copy: bool,
        stack_fresh: bool,
        seed: RegionDepsSeed,
    ) {
        let RegionDepsSeed {
            refs,
            places,
            stored,
            field_places,
            elem_places,
            sources,
            origins,
            origin_exact,
            explicit_places,
        } = seed;
        let mut places = places;
        if !explicit_places {
            Self::push_regions(&mut places, own_regions);
        }
        let owns = if self.is_unboxed_option(ty)
            && matches!(&expr.kind, ExprKind::Variant { name, .. } if name == "none")
        {
            Vec::new()
        } else {
            let mut owns = Vec::new();
            Self::push_regions(&mut owns, own_regions);
            owns
        };
        if !owns.is_empty() || !places.is_empty() {
            let mut result_regions = Vec::new();
            Self::push_regions(&mut result_regions, &owns);
            Self::push_regions(&mut result_regions, &places);
            self.set_last_regions(&result_regions);
        }
        let summary_origins = if self.has_handle(ty) {
            self.summary_origins_of(expr, Some(ty))
        } else {
            BTreeSet::new()
        };
        self.value_regions.insert(
            expr.span,
            RegionDeps {
                owns,
                refs,
                places,
                stored,
                field_places,
                elem_places,
                sources,
                origins,
                origin_exact,
                summary_origins,
                stack_taint,
                stack_copy,
                stack_fresh,
            },
        );
    }

    fn closure_param_handle_name(&self, origin: &str) -> Option<String> {
        let name = origin.strip_prefix(CLOSURE_PARAM_ORIGIN)?;
        if let Some(var) = self.lookup_var(name) {
            if !self.has_handle(&var.ty) {
                return None;
            }
        }
        Some(name.to_string())
    }

    fn check_closure_handle_store(
        &mut self,
        dest_origin: Option<&str>,
        source_origin: Option<&str>,
        span: Span,
    ) {
        if self.closure_frames.is_empty() {
            return;
        }
        let source = source_origin.and_then(|origin| self.closure_param_handle_name(origin));
        if let Some(name) = source {
            self.error(
                span,
                format!("closure cannot store handle parameter `{name}` into a handle"),
            );
            return;
        }
        let dest = dest_origin.and_then(|origin| self.closure_param_handle_name(origin));
        if let Some(name) = dest {
            self.error(
                span,
                format!("closure cannot store a handle into handle parameter `{name}`"),
            );
        }
    }

    fn callee_alloc_expr(&self, expr: &Expr, ty: &Ty) -> bool {
        let resolved = self.resolved(ty);
        if !self.region_value_ty(&resolved) {
            return false;
        }
        match &expr.kind {
            ExprKind::Name(name) => self
                .lookup_var(name)
                .map_or(false, |var| var.callee_alloc),
            ExprKind::Str(_) | ExprKind::List(_) => self.current_region() == CALL_REGION,
            ExprKind::Call { callee, .. } => {
                matches!(&callee.kind, ExprKind::Name(name) if name == "new" || name == "format")
                    && self.current_region() == CALL_REGION
            }
            ExprKind::Variant { name, payload } => {
                if !self.is_unboxed_option(&resolved)
                    && name != "none"
                    && self.current_region() == CALL_REGION
                {
                    return true;
                }
                let payload_ty = self
                    .variants_of(&resolved)
                    .and_then(|variants| {
                        variants
                            .into_iter()
                            .find(|(variant, _)| variant == name)
                            .and_then(|(_, payload)| payload)
                    });
                payload.iter().enumerate().any(|(index, arg)| {
                    let ty = if index == 0 {
                        payload_ty.clone().unwrap_or(Ty::Unknown)
                    } else {
                        Ty::Unknown
                    };
                    self.callee_alloc_expr(arg, &ty)
                })
            }
            ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Slice { .. } => {
                lvalue_root(expr)
                    .and_then(|root| self.lookup_var(&root))
                    .map_or(false, |var| var.callee_alloc)
            }
            ExprKind::Or { value, fallback } => {
                self.callee_alloc_expr(value, &resolved)
                    || self.callee_alloc_expr(fallback, &resolved)
            }
            _ => false,
        }
    }

    fn load_origins<I>(&self, origins: I) -> BTreeSet<Origin>
    where
        I: IntoIterator<Item = Origin>,
    {
        let mut out = BTreeSet::new();
        for origin in origins {
            let base = match origin {
                Origin::Param(i) | Origin::Inside(i) => Origin::Inside(i),
                other => other,
            };
            out.insert(base);
            if let Some(summary) = &self.current_summary {
                for &(dest, value) in &summary.stores {
                    let same_object = match (origin, dest) {
                        (Origin::Param(i) | Origin::Inside(i), Origin::Param(j) | Origin::Inside(j)) => {
                            i == j
                        }
                        _ => dest == origin,
                    };
                    if same_object {
                        out.insert(value);
                    }
                }
            }
        }
        out
    }

    fn storage_origin(origin: Origin) -> Origin {
        match origin {
            Origin::Param(i) | Origin::Inside(i) | Origin::Storage(i) => Origin::Storage(i),
            other => other,
        }
    }

    fn summary_param_index(origin: Origin) -> Option<usize> {
        match origin {
            Origin::Param(i) | Origin::Inside(i) | Origin::Storage(i) => Some(i),
            _ => None,
        }
    }

    fn summary_alloc_origin(&self) -> Origin {
        if let Some(&Some(index)) = self.summary_using.last() {
            Origin::Storage(index)
        } else if self.current_region() == MAIN_REGION {
            Origin::Main
        } else {
            Origin::Local
        }
    }

    fn rewrite_origin(
        &self,
        origin: Origin,
        args: &[BTreeSet<Origin>],
    ) -> BTreeSet<Origin> {
        match origin {
            Origin::Param(index) => args.get(index).cloned().unwrap_or_default(),
            Origin::Inside(index) => args
                .get(index)
                .map(|origins| self.load_origins(origins.iter().copied()))
                .unwrap_or_default(),
            Origin::Storage(index) => args
                .get(index)
                .map(|origins| {
                    origins
                        .iter()
                        .copied()
                        .map(Self::storage_origin)
                        .collect()
                })
                .unwrap_or_default(),
            Origin::Local => BTreeSet::from([Origin::Local]),
            Origin::Main => BTreeSet::from([Origin::Main]),
        }
    }

    fn summary_origins_of(&self, expr: &Expr, ty: Option<&Ty>) -> BTreeSet<Origin> {
        if let Some(info) = self.value_regions.get(&expr.span) {
            return info.summary_origins.clone();
        }
        let mut out = BTreeSet::new();
        match &expr.kind {
            ExprKind::Name(name) => {
                if let Some(var) = self.lookup_var(name) {
                    out.extend(var.summary_origins.iter().copied());
                } else if self.values.contains_key(name) {
                    out.insert(Origin::Main);
                }
            }
            ExprKind::Field { target, .. }
            | ExprKind::Index { target, .. }
            | ExprKind::Slice { target, .. } => {
                out.extend(
                    self.load_origins(self.summary_origins_of(target, None)),
                );
            }
            ExprKind::Variant { name, payload } => {
                let unboxed = ty.map_or(false, |ty| self.is_unboxed_option(ty));
                if unboxed {
                    if name != "none" {
                        if let Some(arg) = payload.first() {
                            out = self.summary_origins_of(arg, None);
                        }
                    }
                } else {
                    out.insert(self.summary_alloc_origin());
                }
            }
            ExprKind::Call { callee, args } => {
                let ExprKind::Name(name) = &callee.kind else {
                    return out;
                };
                match name.as_str() {
                    "new" | "format" => {
                        out.insert(self.summary_alloc_origin());
                    }
                    "copy" | "transmute" | "escape" => {
                        if let Some(arg) = args.first() {
                            out = self.summary_origins_of(arg, None);
                        }
                    }
                    "clone" | "transmute/deep" | "map" => {
                        out.insert(self.summary_alloc_origin());
                    }
                    "as" | "len" | "invalidate" | "append" | "table-entries"
                    | "not" | "+" | "-" | "*" | "/" | "%" | "<" | "<=" | ">" | ">="
                    | "=" | "not=" | "and" | "or" | "abs" | "min" | "max" | "clamp"
                    | "mod" | "print" | "println" => {}
                    _ if self.types.contains_key(name) => {
                        out.insert(self.summary_alloc_origin());
                    }
                    _ => {
                        let Some(sig) = self
                            .values
                            .get(name)
                            .and_then(|def| def.sig.as_ref())
                        else {
                            return out;
                        };
                        let arg_origins: Vec<BTreeSet<Origin>> = args
                            .iter()
                            .map(|arg| self.summary_origins_of(arg, None))
                            .collect();
                        for origin in &sig.summary.returns {
                            out.extend(self.rewrite_origin(*origin, &arg_origins));
                        }
                    }
                }
            }
            ExprKind::List(_) | ExprKind::Str(_) => {
                out.insert(self.summary_alloc_origin());
            }
            ExprKind::Or { value, fallback } => {
                out.extend(self.summary_origins_of(value, None));
                if !matches!(fallback.kind, ExprKind::Fail) {
                    out.extend(self.summary_origins_of(fallback, None));
                }
            }
            ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Using { .. } => {
                out = self.last_summary_origins.clone();
            }
            _ => {}
        }
        out
    }

    fn record_summary_store(&mut self, dest: &BTreeSet<Origin>, value: &BTreeSet<Origin>) {
        let Some(summary) = self.current_summary.as_mut() else {
            return;
        };
        for dest in dest {
            for value in value {
                summary.add_store(*dest, *value);
            }
        }
    }

    fn record_summary_value_store(
        &mut self,
        dest: &BTreeSet<Origin>,
        value: &Expr,
        ty: &Ty,
    ) {
        if !self.has_handle(ty) {
            return;
        }
        let value_origins = self.summary_origins_of(value, Some(ty));
        self.record_summary_store(dest, &value_origins);
    }

    fn record_alloc_summary_store(&mut self, value: &Expr, ty: &Ty) {
        let dest = BTreeSet::from([self.summary_alloc_origin()]);
        self.record_summary_value_store(&dest, value, ty);
    }

    fn record_summary_invalidate(&mut self, origins: &BTreeSet<Origin>) {
        let Some(summary) = self.current_summary.as_mut() else {
            return;
        };
        for origin in origins {
            if let Origin::Param(index) = origin {
                summary.invalidates.insert(*index);
            }
        }
    }

    fn apply_summary_call(&mut self, summary: &Summary, args: &[Expr]) {
        if self.current_summary.is_none() {
            return;
        }
        let arg_origins: Vec<BTreeSet<Origin>> = args
            .iter()
            .map(|arg| self.summary_origins_of(arg, None))
            .collect();
        for &(dest, value) in &summary.stores {
            let dest = self.rewrite_origin(dest, &arg_origins);
            let value = self.rewrite_origin(value, &arg_origins);
            self.record_summary_store(&dest, &value);
        }
        let mut invalidates = BTreeSet::new();
        for &index in &summary.invalidates {
            if let Some(origins) = arg_origins.get(index) {
                for origin in origins {
                    if let Origin::Param(param) = origin {
                        invalidates.insert(*param);
                    }
                }
            }
        }
        if let Some(current) = self.current_summary.as_mut() {
            current.invalidates.extend(invalidates);
        }
    }

    fn possible_places_at(&self, expr: &Expr) -> Vec<RegionId> {
        let mut out = Vec::new();
        match &expr.kind {
            ExprKind::Name(name) => {
                if let Some(var) = self.lookup_var(name) {
                    for region in &var.places {
                        Self::push_region(&mut out, *region);
                    }
                    Self::push_regions(&mut out, &var.regions);
                }
            }
            _ => {
                if let Some(info) = self.value_regions.get(&expr.span) {
                    for region in info.places.iter().chain(info.stored.iter()) {
                        Self::push_region(&mut out, *region);
                    }
                }
                if out.is_empty() {
                    if let Some(root) = lvalue_root(expr) {
                        if let Some(var) = self.lookup_var(&root) {
                            for region in &var.stored {
                                Self::push_region(&mut out, *region);
                            }
                            Self::push_regions(&mut out, &var.regions);
                        }
                    }
                }
            }
        }
        out
    }

    fn store_source_parts(&self, value: &Expr) -> (Vec<RegionId>, Option<RegionId>) {
        let source_storage = match &value.kind {
            ExprKind::Name(name) => self.lookup_var(name).and_then(|var| var.storage),
            _ => None,
        };
        let Some(info) = self.value_regions.get(&value.span) else {
            return (Vec::new(), source_storage);
        };
        let mut deps = Vec::new();
        if !info.places.is_empty() {
            for region in &info.places {
                Self::push_region(&mut deps, *region);
            }
        } else if !info.owns.is_empty() || !info.refs.is_empty() {
            Self::push_regions(&mut deps, &info.owns);
            for region in &info.refs {
                Self::push_region(&mut deps, *region);
            }
        }
        (deps, source_storage)
    }

    fn ensure_store_regions_outlive(
        &mut self,
        span: Span,
        deps: &[RegionId],
        source_storage: Option<RegionId>,
        dests: &[RegionId],
        owner_storage: Option<RegionId>,
        what: &str,
    ) {
        for dest in dests {
            for dep in deps {
                if *dep == STACK_REGION {
                    continue;
                }
                if let Some(storage) = source_storage {
                    if self.is_ancestor(storage, *dep) {
                        continue;
                    }
                }
                if let Some(storage) = owner_storage {
                    if self.is_ancestor(storage, *dep) {
                        continue;
                    }
                }
                let outlives = self.is_ancestor(*dep, *dest)
                    || (self.regions.get(*dep).map(|node| &node.kind)
                        == Some(&RegionKind::Storage)
                        && self
                            .regions
                            .get(*dep)
                            .and_then(|node| node.parent)
                            .map_or(false, |header| self.is_ancestor(header, *dest)));
                if !outlives {
                    self.error(
                        span,
                        format!(
                            "`{what}` stores a handle from region `{}` that does not outlive destination region `{}`",
                            self.region_label(*dep),
                            self.region_label(*dest)
                        ),
                    );
                    return;
                }
            }
        }
    }

    fn ensure_store_outlives_many(
        &mut self,
        value: &Expr,
        ty: &Ty,
        dests: &[RegionId],
        owner_storage: Option<RegionId>,
        what: &str,
    ) {
        if !self.region_value_ty(ty) {
            return;
        }
        let Some(info) = self.value_regions.get(&value.span) else {
            return;
        };
        if info.places.is_empty() && info.owns.is_empty() && info.refs.is_empty() {
            return;
        }
        let (deps, source_storage) = self.store_source_parts(value);
        self.ensure_store_regions_outlive(
            value.span,
            &deps,
            source_storage,
            dests,
            owner_storage,
            what,
        );
    }

    fn ensure_store_outlives(
        &mut self,
        value: &Expr,
        ty: &Ty,
        dest: RegionId,
        owner_storage: Option<RegionId>,
        what: &str,
    ) {
        self.ensure_store_outlives_many(value, ty, &[dest], owner_storage, what);
    }

    fn mark_store_self_ref(&mut self, root: &str) {
        if let Some(var) = self.var_mut(root) {
            var.self_ref = true;
            var.unique = false;
        }
    }

    fn record_store_root(
        &mut self,
        root: &str,
        field_name: Option<&str>,
        is_index: bool,
        table_target: bool,
        stores_handle: bool,
        places_to_store: &[RegionId],
        value_places_to_store: &[RegionId],
        source_names: &[String],
        refs: &[RegionId],
        record_refs: bool,
    ) {
        if let Some(var) = self.var_mut(root) {
            for place in places_to_store {
                Self::push_region(&mut var.stored, *place);
            }
            if let Some(field_name) = field_name {
                let entry = var.field_places.entry(field_name.to_string()).or_default();
                for place in places_to_store {
                    Self::push_region(entry, *place);
                }
                if stores_handle && !source_names.is_empty() {
                    let source_entry = var
                        .field_sources
                        .entry(field_name.to_string())
                        .or_default();
                    for source in source_names {
                        Self::push_origin(source_entry, source);
                    }
                }
            }
            if is_index {
                let places = if table_target {
                    value_places_to_store
                } else {
                    places_to_store
                };
                for place in places {
                    Self::push_region(&mut var.elem_places, *place);
                }
            }
        }
        if record_refs {
            if let Some(var) = self.var_mut(root) {
                for region in refs {
                    Self::push_region(&mut var.refs, *region);
                }
            }
        }
    }

    fn arg_storage_region(&self, arg: &Expr) -> Option<RegionId> {
        if let Some(root) = lvalue_root(arg) {
            if let Some(storage) = self.lookup_var(&root).and_then(|var| var.storage) {
                return Some(storage);
            }
        }
        self.value_regions.get(&arg.span).and_then(|info| {
            info.owns.iter().copied().find(|region| {
                self.regions
                    .get(*region)
                    .map_or(false, |node| node.kind == RegionKind::Storage)
            })
        })
    }

    fn loaded_out_metadata(&self, arg: &Expr) -> (Vec<RegionId>, Vec<RegionId>) {
        let info = self.value_regions.get(&arg.span);
        let mut loaded = Vec::new();
        if let Some(info) = info {
            for regions in info.field_places.values() {
                for region in regions {
                    Self::push_region(&mut loaded, *region);
                }
            }
            for region in &info.stored {
                Self::push_region(&mut loaded, *region);
            }
            for region in &info.elem_places {
                Self::push_region(&mut loaded, *region);
            }
        }
        if loaded.is_empty() {
            for region in self.possible_places_at(arg) {
                Self::push_region(&mut loaded, region);
            }
        }
        let stored = info.map(|info| info.stored.clone()).unwrap_or_default();
        (loaded, stored)
    }

    fn summary_origin_regions(&self, origin: Origin, args: &[Expr]) -> Vec<RegionId> {
        match origin {
            Origin::Param(index) => args
                .get(index)
                .map(|arg| self.argument_own_regions(arg))
                .unwrap_or_default(),
            Origin::Inside(index) => args
                .get(index)
                .map(|arg| self.loaded_out_metadata(arg).0)
                .unwrap_or_default(),
            Origin::Local => vec![self.current_region()],
            Origin::Storage(index) => args
                .get(index)
                .and_then(|arg| self.arg_storage_region(arg))
                .into_iter()
                .collect(),
            Origin::Main => vec![MAIN_REGION],
        }
    }

    fn map_summary_dest(
        &self,
        origin: Origin,
        args: &[Expr],
        caller_region: RegionId,
    ) -> MappedStoreDest {
        match origin {
            Origin::Param(index) => {
                let arg = args.get(index);
                let regions = arg
                    .map(|arg| self.possible_places_at(arg))
                    .unwrap_or_default();
                let root = arg.and_then(lvalue_root);
                let owner_storage = root
                    .as_deref()
                    .and_then(|root| self.lookup_var(root))
                    .and_then(|var| var.storage);
                MappedStoreDest {
                    regions,
                    owner_storage,
                    root,
                }
            }
            Origin::Inside(index) => {
                let regions = args
                    .get(index)
                    .map(|arg| self.loaded_out_metadata(arg).0)
                    .unwrap_or_default();
                let root = args.get(index).and_then(lvalue_root);
                MappedStoreDest {
                    regions,
                    owner_storage: None,
                    root,
                }
            }
            Origin::Local => MappedStoreDest {
                regions: vec![caller_region],
                owner_storage: None,
                root: None,
            },
            Origin::Storage(index) => {
                let region = args
                    .get(index)
                    .and_then(|arg| self.arg_storage_region(arg))
                    .unwrap_or(caller_region);
                let root = args.get(index).and_then(lvalue_root);
                MappedStoreDest {
                    regions: vec![region],
                    owner_storage: None,
                    root,
                }
            }
            Origin::Main => MappedStoreDest {
                regions: vec![MAIN_REGION],
                owner_storage: None,
                root: None,
            },
        }
    }

    fn map_summary_value(
        &self,
        origin: Origin,
        args: &[Expr],
        caller_region: RegionId,
    ) -> MappedStoreValue {
        match origin {
            Origin::Param(index) => {
                let arg = args.get(index);
                let (deps, source_storage) = arg
                    .map(|arg| self.store_source_parts(arg))
                    .unwrap_or_default();
                let info = arg.and_then(|arg| self.value_regions.get(&arg.span));
                let places = info
                    .map(|info| info.places.clone())
                    .filter(|places| !places.is_empty())
                    .unwrap_or_else(|| deps.clone());
                let stored = info.map(|info| info.stored.clone()).unwrap_or_default();
                let mut refs = Vec::new();
                if let Some(info) = info {
                    Self::push_regions(&mut refs, &info.owns);
                    for region in &info.refs {
                        Self::push_region(&mut refs, *region);
                    }
                }
                let sources = info.map(|info| info.sources.clone()).unwrap_or_default();
                MappedStoreValue {
                    deps,
                    source_storage,
                    places,
                    stored,
                    refs,
                    sources,
                    alias_arg: Some(index),
                    reference_arg: Some(index),
                }
            }
            Origin::Inside(index) => {
                let arg = args.get(index);
                let (loaded, stored) = arg
                    .map(|arg| self.loaded_out_metadata(arg))
                    .unwrap_or_default();
                let info = arg.and_then(|arg| self.value_regions.get(&arg.span));
                let mut refs = Vec::new();
                if let Some(info) = info {
                    Self::push_regions(&mut refs, &info.owns);
                    for region in &info.refs {
                        Self::push_region(&mut refs, *region);
                    }
                }
                let sources = info.map(|info| info.sources.clone()).unwrap_or_default();
                MappedStoreValue {
                    deps: loaded.clone(),
                    source_storage: None,
                    places: loaded,
                    stored,
                    refs,
                    sources,
                    alias_arg: None,
                    reference_arg: None,
                }
            }
            Origin::Local => MappedStoreValue {
                deps: vec![caller_region],
                source_storage: None,
                places: vec![caller_region],
                stored: Vec::new(),
                refs: vec![caller_region],
                sources: Vec::new(),
                alias_arg: None,
                reference_arg: None,
            },
            Origin::Storage(index) => {
                let region = args
                    .get(index)
                    .and_then(|arg| self.arg_storage_region(arg))
                    .unwrap_or(caller_region);
                MappedStoreValue {
                    deps: vec![region],
                    source_storage: None,
                    places: vec![region],
                    stored: Vec::new(),
                    refs: vec![region],
                    sources: Vec::new(),
                    alias_arg: None,
                    reference_arg: None,
                }
            }
            Origin::Main => MappedStoreValue {
                deps: vec![MAIN_REGION],
                source_storage: None,
                places: vec![MAIN_REGION],
                stored: Vec::new(),
                refs: vec![MAIN_REGION],
                sources: Vec::new(),
                alias_arg: None,
                reference_arg: None,
            },
        }
    }

    fn apply_summary_stores(
        &mut self,
        name: &str,
        sig: &FnSig,
        args: &[Expr],
        arg_tys: &[Option<Ty>],
        span: Span,
    ) {
        if sig.summary.stores.is_empty() {
            return;
        }
        let caller_region = self.current_region();
        for &(dest_origin, value_origin) in &sig.summary.stores {
            let dest = self.map_summary_dest(dest_origin, args, caller_region);
            let value = self.map_summary_value(value_origin, args, caller_region);
            let value_span = Self::summary_param_index(value_origin)
                .and_then(|index| args.get(index))
                .map_or(span, |arg| arg.span);
            let (value_stack_taint, value_stack_copy) = if matches!(value_origin, Origin::Storage(_)) {
                (false, false)
            } else {
                Self::summary_param_index(value_origin)
                    .and_then(|index| args.get(index))
                    .map(|arg| self.expr_stack_flags_any(arg))
                    .unwrap_or((false, false))
            };
            if value_stack_taint && !value_stack_copy {
                if let Some(root) = dest.root.as_deref() {
                    let allowed = self.lookup_var(root).map_or(false, |var| {
                        var.local_owner
                            || var.regions.iter().all(|region| *region == STACK_REGION)
                    });
                    if allowed {
                        if let Some(var) = self.var_mut(root) {
                            var.stack_taint = true;
                            var.stack_copy = false;
                        }
                    } else {
                        self.error(
                            value_span,
                            format!(
                                "call to `{name}` stores stack data into `{root}` which may outlive the current stack frame"
                            ),
                        );
                    }
                } else if !dest.regions.iter().any(|region| *region == STACK_REGION) {
                    self.error(
                        value_span,
                        format!(
                            "call to `{name}` stores stack data in a destination that may outlive the current stack frame"
                        ),
                    );
                }
            }
            if !dest.regions.is_empty() {
                self.ensure_store_regions_outlive(
                    value_span,
                    &value.deps,
                    value.source_storage,
                    &dest.regions,
                    dest.owner_storage,
                    &format!("call to {name}"),
                );
            }
            if let Some(index) = value.alias_arg {
                if let (Some(arg), Some(ty)) =
                    (args.get(index), arg_tys.get(index).and_then(|ty| ty.clone()))
                {
                    self.mark_aliased(arg, &ty);
                }
            }
            if let Some(root) = dest.root.as_deref() {
                let references = value.reference_arg.and_then(|index| args.get(index)).map_or(
                    false,
                    |arg| expr_references_name(arg, root),
                );
                if references {
                    self.mark_store_self_ref(root);
                }
                let mut places_to_store = Vec::new();
                for region in value.places.iter().chain(value.stored.iter()) {
                    Self::push_region(&mut places_to_store, *region);
                }
                let record_refs = self
                    .lookup_var(root)
                    .map_or(false, |var| self.region_value_ty(&var.ty));
                self.record_store_root(
                    root,
                    None,
                    false,
                    false,
                    true,
                    &places_to_store,
                    &places_to_store,
                    &value.sources,
                    &value.refs,
                    record_refs && !value.refs.is_empty(),
                );
            }
        }
    }

    fn size_expr(&mut self, expr: &Expr) -> Ty {
        let size = Ty::Int(Int::U64);
        let actual = self.expr_inner(expr, &size);
        let mut actual = self.resolved(&actual);
        if matches!(self.whnf(&actual), Ty::Infer(_)) && self.unify_types(&actual, &size) {
            actual = self.resolved(&actual);
        }
        let ty = actual.clone();
        if !matches!(actual, Ty::Int(_) | Ty::IntLit | Ty::Unknown) {
            self.error(
                expr.span,
                format!("size expression must be an integer, found {actual}"),
            );
        }
        if self.report {
            self.typed_exprs.insert(expr.span, ty.clone());
            if matches!(expr.kind, ExprKind::Call { .. }) {
                if let Some(info) = self.typed_calls.get_mut(&expr.span) {
                    info.ret = ty.clone();
                }
            }
        }
        ty
    }

    fn expr_inner(&mut self, expr: &Expr, expected: &Ty) -> Ty {
        match &expr.kind {
            ExprKind::Int(_) => {
                let expected = self.whnf(expected);
                let ty = int_literal_type(&expected);
                self.set_last_region(self.current_region());
                ty
            }
            ExprKind::Float(_) => {
                let expected = self.whnf(expected);
                let ty = float_literal_type(&expected);
                self.set_last_region(self.current_region());
                ty
            }
            ExprKind::Str(_) => {
                self.set_last_region(self.current_region());
                Ty::Slice(Box::new(Ty::Int(Int::U8)))
            }
            ExprKind::Char(_) => {
                self.set_last_region(self.current_region());
                Ty::Int(Int::U8)
            }
            ExprKind::Bool(_) => {
                self.set_last_region(self.current_region());
                Ty::Bool
            }
            ExprKind::Null => {
                self.set_last_region(self.current_region());
                Ty::Ptr
            }
            ExprKind::Name(name) => self.name_expr(name, expr.span),
            ExprKind::Field { target, name } => {
                let ty = self.expr(target, &Ty::Unknown);
                let regions = self.last_regions.clone();
                let result = self.field_type(&ty, name, expr.span);
                self.set_last_regions(&regions);
                result
            }
            ExprKind::Variant { name, payload } => {
                self.variant_expr(name, payload, expected, expr.span)
            }
            ExprKind::Call { callee, args } => self.call(callee, args, expected, expr.span),
            ExprKind::ExternCall { name, args } => {
                self.extern_call(name, args, expr.span)
            }
            ExprKind::Index { target, index } => {
                let ty = self.expr(target, &Ty::Unknown);
                let regions = self.last_regions.clone();
                let resolved_ty = self.resolved(&ty);
                if let Some((key_ty, val_ty)) = self.table_types(&resolved_ty) {
                    self.expr(index, &key_ty);
                    let result = Ty::Option(Box::new(val_ty));
                    if self.is_unboxed_option(&result) {
                        self.set_last_regions(&regions);
                    } else {
                        self.set_last_region(self.current_region());
                    }
                    return result;
                }
                self.size_expr(index);
                let result = self.element_type(&resolved_ty, expr.span);
                self.set_last_regions(&regions);
                result
            }
            ExprKind::Slice { target, start, end } => {
                self.slice_expr(target, start, end, expr.span)
            }
            ExprKind::Or { value, fallback } => self.or_expr(value, fallback, expected),
            ExprKind::Fail => {
                self.error(expr.span, "`fail` is only valid as `or fail`");
                self.set_last_region(self.current_region());
                Ty::Unknown
            }
            ExprKind::If {
                branches,
                otherwise,
            } => self.if_expr(branches, otherwise, expected),
            ExprKind::While { cond, body } => self.while_expr(cond, body),
            ExprKind::Match { value, arms } => self.match_expr(value, arms, expected),
            ExprKind::Region { name, body } => self.region_expr(name, body, expr.span),
            ExprKind::Subregion { name, body } => self.subregion_expr(name, body, expr.span),
            ExprKind::Using { target, body } => self.using_expr(target, body),
            ExprKind::Fn { params, body } => {
                let ty = self.closure_expr(params, body, expected);
                if has_ptr(&self.resolved(&ty)) {
                    self.error(
                        expr.span,
                        "`ptr` cannot appear in a function or closure type",
                    );
                }
                ty
            }
            ExprKind::Type(_) => {
                self.error(expr.span, "a type is not a value");
                self.set_last_region(self.current_region());
                Ty::Unknown
            }
            ExprKind::NamedFields(fields) => {
                self.error(
                    expr.span,
                    "named fields are only valid as a `new` initializer",
                );
                for (_, value) in fields {
                    self.expr(value, &Ty::Unknown);
                }
                self.set_last_region(self.current_region());
                Ty::Unknown
            }
            ExprKind::List(values) => self.list_expr(values, expected),
        }
    }

    fn list_expr(&mut self, values: &[Expr], expected: &Ty) -> Ty {
        let expected = self.resolved(expected);
        let (explicit_elem, result_array) = match &self.whnf(&expected) {
            Ty::Slice(item) | Ty::Growable(item) => (Some((**item).clone()), None),
            Ty::Array(len, item) => (Some((**item).clone()), Some(*len)),
            _ => (None, None),
        };
        let result_growable = matches!(self.whnf(&expected), Ty::Growable(_));
        if let Some(len) = result_array {
            if values.len() as u64 != len {
                self.error(
                    values
                        .first()
                        .map_or(Span::new(0, 0, 0, 0), |value| value.span),
                    format!(
                        "fixed array `{expected}` needs exactly {len} elements, found {}",
                        values.len()
                    ),
                );
            }
        }
        let mut elem_ty = explicit_elem.clone();
        for value in values {
            let actual = match &explicit_elem {
                Some(elem) => self.expr(value, elem),
                None => self.expr(value, &Ty::Unknown),
            };
            let actual = self.resolved(&actual);
            if has_ptr(&actual) {
                self.error(value.span, "`ptr` cannot be stored in a slice element");
            }
            self.mark_aliased(value, &actual);
            if let Some(elem) = &explicit_elem {
                self.typed_handle_value(value, elem);
            }
            let dest = self.current_region();
            self.ensure_store_outlives(value, &actual, dest, None, "slice literal");
            self.record_alloc_summary_store(value, &actual);
            if explicit_elem.is_none() {
                match &elem_ty {
                    None => elem_ty = Some(actual.clone()),
                    Some(existing) => {
                        elem_ty = Some(self.merge_list_elem(existing, &actual, value.span));
                    }
                }
            }
        }
        let elem_ty = elem_ty.unwrap_or(Ty::Unknown);
        self.set_last_region(self.current_region());
        if let Some(len) = result_array {
            Ty::Array(len, Box::new(elem_ty))
        } else if result_growable {
            self.error(
                values.first().map_or(Span::new(0, 0, 0, 0), |value| value.span),
                "growable `[..]T` values must be created with `new`",
            );
            Ty::Growable(Box::new(elem_ty))
        } else {
            Ty::Array(values.len() as u64, Box::new(elem_ty))
        }
    }

    fn merge_list_elem(&mut self, elem_ty: &Ty, actual: &Ty, span: Span) -> Ty {
        let elem_ty = self.resolved(elem_ty);
        let actual = self.resolved(actual);
        match (&elem_ty, &actual) {
            (Ty::Unknown, _) => return actual,
            (Ty::IntLit, Ty::Int(_) | Ty::Float(_)) => return actual,
            (Ty::Float(_) | Ty::Int(_), Ty::IntLit) => return elem_ty,
            _ => {}
        }
        let mark = self.infer.checkpoint();
        if self.unify_types(&elem_ty, &actual) {
            return self.resolved(&elem_ty);
        }
        self.infer.rollback(mark);
        self.error(
            span,
            format!("slice elements must have the same type; expected {elem_ty}, found {actual}"),
        );
        elem_ty
    }

    fn name_expr(&mut self, name: &str, span: Span) -> Ty {
        if let Some((index, var)) = self
            .lookup_var_at(name)
            .map(|(index, var)| (index, var.clone()))
        {
            self.note_capture(index, name);
            if !var.alive {
                self.error(span, Self::moved_message(name, &var));
            }
            self.set_last_regions(&var.regions);
            return self.instantiate(&var.ty);
        }
        if let Some(def) = self.values.get(name).cloned() {
            if let Some(sig) = &def.sig {
                if !sig.type_params.is_empty() {
                    self.error(
                        span,
                        format!("generic function `{name}` needs type arguments"),
                    );
                }
            }
            self.set_last_region(MAIN_REGION);
            return self.instantiate(&def.ty);
        }
        if let Some(module) = self.modules.get(name) {
            self.error(
                span,
                format!(
                    "module `{name}` cannot be used as a value ({module}): module loading is not implemented"
                ),
            );
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        if self.types.contains_key(name) || builtin_type_name(name) {
            self.error(span, format!("type `{name}` cannot be used as a value"));
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        self.error(span, format!("unknown name `{name}`"));
        self.set_last_region(self.current_region());
        Ty::Unknown
    }

    fn expect(&mut self, span: Span, expected: &Ty, actual: &Ty) {
        let expected = self.resolved(expected);
        let actual = self.resolved(actual);
        if matches!(self.whnf(&expected), Ty::Unknown) {
            return;
        }
        let closure_to_handle =
            matches!(actual, Ty::Closure(..)) && self.fn_ty(&expected).is_some();
        if closure_to_handle {
            self.error(
                span,
                "capturing closure cannot be stored in a typed function handle",
            );
        } else {
            let mark = self.infer.checkpoint();
            if !self.compatible_directional(&expected, &actual) {
                self.infer.rollback(mark);
                let option_inner = match self.whnf(&expected) {
                    Ty::Option(inner) => Some(self.resolved(&inner)),
                    _ => None,
                };
                if let Some(inner) = option_inner {
                    if !matches!(self.whnf(&actual), Ty::Option(_)) {
                        let mark = self.infer.checkpoint();
                        if self.compatible_directional(&inner, &actual) {
                            return;
                        }
                        self.infer.rollback(mark);
                    }
                }
                if has_unknown(&actual) {
                    self.error(
                        span,
                        format!(
                            "expected {expected}, found {actual}; add an annotation to resolve the unknown type"
                        ),
                    );
                } else {
                    self.error(span, format!("expected {expected}, found {actual}"));
                }
            }
        }
    }

    fn compatible_directional(&mut self, expected: &Ty, actual: &Ty) -> bool {
        let expected = self.whnf(expected);
        let actual = self.whnf(actual);
        match (&expected, &actual) {
            (Ty::Slice(expected), Ty::Growable(actual)) => {
                self.compatible_directional(expected, actual)
            }
            (Ty::Slice(expected), Ty::Array(_, actual)) => {
                self.compatible_directional(expected, actual)
            }
            (Ty::Growable(_), Ty::Slice(_))
            | (Ty::Array(..), Ty::Slice(_)) => false,
            (Ty::Slice(expected), Ty::Slice(actual))
            | (Ty::Growable(expected), Ty::Growable(actual))
            | (Ty::Option(expected), Ty::Option(actual)) => {
                self.compatible_directional(expected, actual)
            }
            (Ty::Result(ok, err), Ty::Result(ok2, err2)) => {
                self.compatible_directional(ok, ok2)
                    && self.compatible_directional(err, err2)
            }
            _ => self.unify_types(&expected, &actual),
        }
    }

    fn typed_handle_value(&mut self, value: &Expr, expected: &Ty) {
        if self.fn_ty(expected).is_some() {
            self.check_typed_handle_arg(value, value.span);
        }
    }

    fn check_typed_handle_arg(&mut self, arg: &Expr, span: Span) {
        let ExprKind::Name(fn_name) = &arg.kind else {
            return;
        };
        let fn_name = fn_name.clone();
        if self.lookup_var(&fn_name).is_some() {
            return;
        }
        let Some(sig) = self
            .values
            .get(&fn_name)
            .and_then(|def| def.sig.as_ref())
        else {
            return;
        };
        let stores: Vec<(String, String)> = sig
            .summary
            .stores
            .iter()
            .filter_map(|&(dest, value)| match (dest, value) {
                (Origin::Param(dest), Origin::Param(source))
                | (Origin::Param(dest), Origin::Inside(source)) => {
                    let dest_name = sig.param_names.get(dest)?.clone();
                    let source_name = sig.param_names.get(source)?.clone();
                    Some((dest_name, source_name))
                }
                _ => None,
            })
            .collect();
        for (dest_name, source_name) in stores {
            self.error(
                span,
                format!(
                    "`{fn_name}` stores handle parameter `{source_name}` into handle parameter `{dest_name}`; it cannot be used as a typed function handle"
                ),
            );
        }
    }

    fn table_types(&self, ty: &Ty) -> Option<(Ty, Ty)> {
        let ty = self.resolved(ty);
        let Ty::Named(name, args) = ty else {
            return None;
        };
        if name != "table" || args.len() != 2 {
            return None;
        }
        Some((args[0].clone(), args[1].clone()))
    }

    fn valid_table_key(&self, ty: &Ty) -> bool {
        match self.resolved(ty) {
            Ty::Bool | Ty::Int(_) | Ty::IntLit | Ty::Float(_) => true,
            Ty::Slice(item) => matches!(self.resolved(&item), Ty::Int(Int::U8)),
            Ty::Unknown | Ty::Infer(_) | Ty::Param(_) | Ty::Generic(_) => true,
            _ => false,
        }
    }

    fn field_type(&mut self, ty: &Ty, name: &str, span: Span) -> Ty {
        let ty = self.resolved(ty);
        if matches!(&ty, Ty::Named(type_name, _) if type_name == "table") {
            self.error(span, format!("cannot access field `{name}` on a table"));
            return Ty::Unknown;
        }
        if matches!(ty, Ty::Option(_)) {
            self.error(
                span,
                format!("cannot access field `{name}` on union {ty}; unpack it first"),
            );
            return Ty::Unknown;
        }
        match &ty {
            Ty::Unknown => Ty::Unknown,
            Ty::Infer(_) => {
                let mut owners = Vec::new();
                let mut names: Vec<_> = self.types.keys().cloned().collect();
                names.sort();
                for type_name in names {
                    if type_name == "table" || type_name == "table-entry" {
                        continue;
                    }
                    let Some(def) = self.types.get(&type_name) else {
                        continue;
                    };
                    if let TypeShape::Product(fields) = &def.shape {
                        if fields.iter().any(|(field, _)| field == name) {
                            owners.push(type_name);
                        }
                    }
                }
                if owners.len() != 1 {
                    if owners.is_empty() {
                        self.error(span, format!("type {ty} has no field `{name}`"));
                    } else {
                        self.error(
                            span,
                            format!("field `{name}` is ambiguous; annotate the value"),
                        );
                    }
                    return Ty::Unknown;
                }
                let type_name = owners.remove(0);
                let def = self.types[&type_name].clone();
                let args: Vec<Ty> = (0..def.params.len()).map(|_| self.fresh()).collect();
                let TypeShape::Product(fields) = &def.shape else {
                    return Ty::Unknown;
                };
                let field_ty = fields
                    .iter()
                    .find(|(field, _)| field == name)
                    .map(|(_, field_ty)| substitute(field_ty, &subst_for(&def.params, &args)))
                    .unwrap_or(Ty::Unknown);
                let receiver = Ty::Named(type_name, args);
                self.unify_types(&ty, &receiver);
                field_ty
            }
            Ty::Named(type_name, args) => {
                let Some(def) = self.types.get(type_name).cloned() else {
                    self.error(span, format!("unknown type `{type_name}`"));
                    return Ty::Unknown;
                };
                let TypeShape::Product(fields) = &def.shape else {
                    self.error(span, format!("type `{type_name}` has no fields"));
                    return Ty::Unknown;
                };
                let Some((_, field_ty)) = fields.iter().find(|(field, _)| field == name) else {
                    self.error(span, format!("type `{type_name}` has no field `{name}`"));
                    return Ty::Unknown;
                };
                let subst = subst_for(&def.params, args);
                substitute(field_ty, &subst)
            }
            _ => {
                self.error(span, format!("type {ty} has no field `{name}`"));
                Ty::Unknown
            }
        }
    }

    fn element_type(&mut self, ty: &Ty, span: Span) -> Ty {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Slice(item) | Ty::Growable(item) | Ty::Array(_, item) => (**item).clone(),
            Ty::Infer(_) => {
                let item = self.fresh();
                let slice = Ty::Slice(Box::new(item.clone()));
                if self.unify_types(&ty, &slice) {
                    item
                } else {
                    Ty::Unknown
                }
            }
            Ty::Unknown => Ty::Unknown,
            _ => {
                self.error(span, format!("type {ty} cannot be indexed"));
                Ty::Unknown
            }
        }
    }

    fn slice_expr(
        &mut self,
        target: &Expr,
        start: &Option<Box<Expr>>,
        end: &Option<Box<Expr>>,
        span: Span,
    ) -> Ty {
        let ty = self.expr(target, &Ty::Unknown);
        let regions = self.last_regions.clone();
        if let Some(start) = start {
            self.size_expr(start);
        }
        if let Some(end) = end {
            self.size_expr(end);
        }
        self.set_last_regions(&regions);
        let ty = self.resolved(&ty);
        match &ty {
            Ty::Slice(item) => Ty::Slice(item.clone()),
            Ty::Growable(item) | Ty::Array(_, item) => Ty::Slice(item.clone()),
            Ty::Infer(_) => {
                let item = self.fresh();
                let slice = Ty::Slice(Box::new(item));
                self.unify_types(&ty, &slice);
                slice
            }
            Ty::Unknown => Ty::Unknown,
            other => {
                self.error(span, format!("type {other} cannot be sliced"));
                Ty::Unknown
            }
        }
    }

    fn or_expr(&mut self, value: &Expr, fallback: &Expr, _expected: &Ty) -> Ty {
        let ty = self.expr(value, &Ty::Unknown);
        let ty = self.resolved(&ty);
        let value_regions = self.last_regions.clone();
        let value_stack_flags = self.last_stack_flags();
        let value_state = self.capture_state();
        let fail = matches!(fallback.kind, ExprKind::Fail);
        let mut fallback_regions = None;
        let mut eval_fallback = false;
        let result = match ty {
            Ty::Option(item) => {
                if fail {
                    self.error(
                        fallback.span,
                        "`or fail` needs a result; options use `or <expr>`",
                    );
                    self.early_returns.push(value_state.clone());
                } else {
                    self.expr(fallback, &item);
                    fallback_regions = Some(self.last_regions.clone());
                    eval_fallback = true;
                }
                *item
            }
            Ty::Result(item, err) => {
                if fail {
                    self.early_returns.push(value_state.clone());
                    self.check_error_propagation(&err, fallback.span);
                    self.check_error_region(&err, &value_regions, fallback.span);
                } else {
                    self.error(
                        fallback.span,
                        "a result has no `or <expr>` form; use `or fail` or match",
                    );
                    self.expr(fallback, &Ty::Unknown);
                    fallback_regions = Some(self.last_regions.clone());
                    eval_fallback = true;
                }
                *item
            }
            Ty::Infer(id) => {
                let receiver = Ty::Infer(id);
                if fail {
                    let ok = self.fresh();
                    let err = self.fresh();
                    let result = Ty::Result(Box::new(ok.clone()), Box::new(err.clone()));
                    self.unify_types(&receiver, &result);
                    self.early_returns.push(value_state.clone());
                    self.check_error_propagation(&err, fallback.span);
                    let resolved = self.resolved(&err);
                    self.check_error_region(&resolved, &value_regions, fallback.span);
                    ok
                } else {
                    let item = self.fresh();
                    let option = Ty::Option(Box::new(item.clone()));
                    self.unify_types(&receiver, &option);
                    self.expr(fallback, &item);
                    fallback_regions = Some(self.last_regions.clone());
                    eval_fallback = true;
                    item
                }
            }
            Ty::Unknown => {
                if !fail {
                    self.expr(fallback, &Ty::Unknown);
                    fallback_regions = Some(self.last_regions.clone());
                    eval_fallback = true;
                } else {
                    self.early_returns.push(value_state.clone());
                }
                Ty::Unknown
            }
            other => {
                if fail {
                    self.error(
                        fallback.span,
                        format!("`or fail` needs a result, found {other}"),
                    );
                    self.early_returns.push(value_state.clone());
                } else {
                    self.error(
                        fallback.span,
                        format!("`or` needs an option, found {other}"),
                    );
                    self.expr(fallback, &Ty::Unknown);
                    fallback_regions = Some(self.last_regions.clone());
                    eval_fallback = true;
                }
                Ty::Unknown
            }
        };
        if eval_fallback {
            let fallback_state = self.capture_state();
            self.merge_states(&value_state, &[value_state.clone(), fallback_state]);
        }
        let fallback_stack_flags = if eval_fallback {
            self.last_stack_flags()
        } else {
            (false, true)
        };
        let mut result_regions = value_regions;
        if let Some(fallback_regions) = fallback_regions {
            Self::push_regions(&mut result_regions, &fallback_regions);
        }
        self.set_last_regions(&result_regions);
        let any_stack = value_stack_flags.0 || fallback_stack_flags.0;
        self.last_stack_taint = any_stack;
        self.last_stack_copy = any_stack
            && (!value_stack_flags.0 || value_stack_flags.1)
            && (!fallback_stack_flags.0 || fallback_stack_flags.1);
        self.resolved(&result)
    }

    fn capture_state(&self) -> Vec<HashMap<String, Var>> {
        self.scopes.clone()
    }

    fn restore_state(&mut self, state: &[HashMap<String, Var>]) {
        self.scopes = state.to_vec();
    }

    fn merge_states(
        &mut self,
        base: &[HashMap<String, Var>],
        states: &[Vec<HashMap<String, Var>>],
    ) {
        if states.is_empty() {
            self.scopes = base.to_vec();
            return;
        }
        let mut merged = base.to_vec();
        for si in 0..merged.len() {
            let names: Vec<String> = merged[si].keys().cloned().collect();
            for name in names {
                let mut alive = true;
                let mut dead = true;
                let mut unique = true;
                let mut regions = Vec::new();
                let mut refs = Vec::new();
                let mut places = Vec::new();
                let mut stored = Vec::new();
                let mut field_places: HashMap<String, Vec<RegionId>> = HashMap::new();
                let mut field_sources: HashMap<String, Vec<String>> = HashMap::new();
                let mut elem_places = Vec::new();
                let mut sources = Vec::new();
                let mut origins = Vec::new();
                let mut origin_exact = true;
                let mut summary_origins = BTreeSet::new();
                let mut invalidated = false;
                let mut self_ref = false;
                let mut stack_taint = false;
                let mut stack_copy = true;
                let mut stack_fresh = true;
                let mut local_owner = true;
                let mut ty = merged[si][&name].ty.clone();
                let mut storage = merged[si][&name].storage;
                let mut first_storage = true;
                let mut storage_matches = true;
                for state in states {
                    match state.get(si).and_then(|scope| scope.get(&name)) {
                        Some(var) => {
                            alive &= var.alive;
                            dead &= var.dead;
                            unique &= var.unique;
                            for region in &var.regions {
                                Self::push_region(&mut regions, *region);
                            }
                            for region in &var.refs {
                                if !refs.contains(region) {
                                    refs.push(*region);
                                }
                            }
                            for region in &var.places {
                                if !places.contains(region) {
                                    places.push(*region);
                                }
                            }
                            for region in &var.stored {
                                if !stored.contains(region) {
                                    stored.push(*region);
                                }
                            }
                            for (field, regions) in &var.field_places {
                                let entry = field_places.entry(field.clone()).or_default();
                                for region in regions {
                                    if !entry.contains(region) {
                                        entry.push(*region);
                                    }
                                }
                            }
                            for (field, names) in &var.field_sources {
                                let entry = field_sources.entry(field.clone()).or_default();
                                for source in names {
                                    Self::push_origin(entry, source);
                                }
                            }
                            for source in &var.sources {
                                Self::push_origin(&mut sources, source);
                            }
                            for region in &var.elem_places {
                                if !elem_places.contains(region) {
                                    elem_places.push(*region);
                                }
                            }
                            Self::extend_origins(&mut origins, &var.origins);
                            origin_exact &= var.origin_exact;
                            summary_origins.extend(var.summary_origins.iter().copied());
                            invalidated |= var.invalidated;
                            self_ref |= var.self_ref;
                            if var.stack_taint {
                                stack_taint = true;
                                stack_copy &= var.stack_copy;
                            }
                            stack_fresh &= var.stack_fresh;
                            local_owner &= var.local_owner;
                            if first_storage {
                                storage = var.storage;
                                first_storage = false;
                            } else if storage != var.storage {
                                storage_matches = false;
                            }
                            if matches!(ty, Ty::IntLit) && !matches!(var.ty, Ty::IntLit) {
                                ty = var.ty.clone();
                            }
                        }
                        None => {
                            alive = false;
                            dead = false;
                            unique = false;
                            storage_matches = false;
                            origin_exact = false;
                            stack_copy = false;
                            stack_fresh = false;
                        }
                    }
                }
                if !storage_matches {
                    storage = merged[si][&name].storage;
                }
                if regions.is_empty() {
                    regions = merged[si][&name].regions.clone();
                }
                if let Some(var) = merged[si].get_mut(&name) {
                    var.alive = alive;
                    var.dead = dead;
                    var.unique = unique;
                    var.ty = ty;
                    var.regions = regions;
                    var.storage = storage;
                    var.refs = refs;
                    var.places = places;
                    var.stored = stored;
                    var.field_places = field_places;
                    var.field_sources = field_sources;
                    var.elem_places = elem_places;
                    var.sources = sources;
                    var.origins = origins;
                    var.origin_exact = origin_exact;
                    var.summary_origins = summary_origins;
                    var.invalidated = invalidated;
                    var.self_ref = self_ref;
                    var.stack_taint = stack_taint;
                    var.stack_copy = if stack_taint { stack_copy } else { false };
                    var.stack_fresh = stack_fresh;
                    var.local_owner = local_owner;
                }
            }
        }
        self.scopes = merged;
    }

    fn if_expr(&mut self, branches: &[IfBranch], otherwise: &Option<Block>, expected: &Ty) -> Ty {
        let base = self.capture_state();
        let mut states = Vec::new();
        let mut result = None;
        let mut result_regions = Vec::new();
        let mut result_origins = Vec::new();
        let mut result_origins_exact = true;
        let mut result_summary_origins = BTreeSet::new();
        let mut result_stack_taint = false;
        let mut result_stack_copy = true;
        let expected = self.resolved(expected);
        let branch_expected = if matches!(self.whnf(&expected), Ty::Infer(_)) {
            Ty::Unknown
        } else {
            expected.clone()
        };
        let mut failed = false;
        for branch in branches {
            self.restore_state(&base);
            self.expr(&branch.cond, &Ty::Bool);
            let before = self.errors.len();
            let ty = self.block(&branch.body, &branch_expected);
            failed |= self.errors.len() > before;
            Self::push_regions(&mut result_regions, &self.last_regions);
            result_origins.push(self.last_origins.clone());
            result_origins_exact &= self.last_origins_exact;
            result_summary_origins.extend(self.last_summary_origins.iter().copied());
            if self.last_stack_taint {
                result_stack_taint = true;
                result_stack_copy &= self.last_stack_copy;
            }
            states.push(self.capture_state());
            result = Some(self.join(result, ty, branch.body.span, !failed));
        }
        if let Some(otherwise) = otherwise {
            self.restore_state(&base);
            let before = self.errors.len();
            let ty = self.block(otherwise, &branch_expected);
            failed |= self.errors.len() > before;
            Self::push_regions(&mut result_regions, &self.last_regions);
            result_origins.push(self.last_origins.clone());
            result_origins_exact &= self.last_origins_exact;
            result_summary_origins.extend(self.last_summary_origins.iter().copied());
            if self.last_stack_taint {
                result_stack_taint = true;
                result_stack_copy &= self.last_stack_copy;
            }
            states.push(self.capture_state());
            result = Some(self.join(result, ty, otherwise.span, !failed));
        } else {
            let expected_ty = self.resolved(&expected);
            if matches!(self.whnf(&expected_ty), Ty::Infer(_)) {
                self.unify_types(&expected_ty, &Ty::Void);
            } else if !is_void(&expected_ty) {
                self.error(
                    branches[0].body.span,
                    format!("an `if` without `else` cannot produce {expected_ty}"),
                );
            }
            states.push(base.clone());
            result_origins.push(Vec::new());
            result_origins_exact = false;
        }
        self.merge_states(&base, &states);
        let expected_ty = self.resolved(&expected);
        let ty = match self.whnf(&expected_ty) {
            Ty::Unknown => result.unwrap_or(Ty::Void),
            Ty::Infer(_) if otherwise.is_some() => result.unwrap_or(Ty::Void),
            _ => self.resolved(&expected_ty),
        };
        if result_regions.is_empty() {
            self.set_last_region(self.current_region());
        } else {
            self.set_last_regions(&result_regions);
        }
        self.last_origins.clear();
        for origins in result_origins {
            Self::extend_origins(&mut self.last_origins, &origins);
        }
        self.last_origins_exact = result_origins_exact && !self.last_origins.is_empty();
        self.last_summary_origins = result_summary_origins;
        self.last_stack_taint = result_stack_taint;
        self.last_stack_copy = result_stack_taint && result_stack_copy;
        ty
    }

    fn join(&mut self, left: Option<Ty>, right: Ty, span: Span, report: bool) -> Ty {
        let Some(left) = left else {
            return self.resolved(&right);
        };
        let left = self.resolved(&left);
        let right = self.resolved(&right);
        let mark = self.infer.checkpoint();
        if self.unify_types(&left, &right) {
            let left = self.resolved(&left);
            let right = self.resolved(&right);
            return match (&left, &right) {
                (Ty::Unknown, _) => right,
                (Ty::IntLit, Ty::Int(_) | Ty::Float(_)) => right,
                _ => left,
            };
        }
        self.infer.rollback(mark);
        if report {
            if has_unknown(&left) || has_unknown(&right) {
                self.error(
                    span,
                    format!("branches have unknown types: {left} and {right}; add an annotation"),
                );
            } else {
                self.error(
                    span,
                    format!("branches have different types: {left} and {right}"),
                );
            }
        }
        left
    }

    fn while_expr(&mut self, cond: &Expr, body: &Block) -> Ty {
        self.loop_frames.push(self.scopes.len());
        self.expr(cond, &Ty::Bool);
        let after_cond = self.capture_state();
        self.block(body, &Ty::Unknown);
        self.loop_frames.pop();
        let body_end = self.capture_state();
        self.merge_states(&after_cond, &[after_cond.clone(), body_end]);
        self.set_last_region(self.current_region());
        Ty::Void
    }

    fn match_expr(&mut self, value: &Expr, arms: &[MatchArm], expected: &Ty) -> Ty {
        let mut ty = self.expr(value, &Ty::Unknown);
        ty = self.resolved(&ty);
        let value_regions = self.last_regions.clone();
        if matches!(self.whnf(&ty), Ty::Unknown | Ty::Infer(_)) {
            let mut names = Vec::new();
            for arm in arms {
                if let PatternKind::Variant { name, .. } = &arm.pattern.kind {
                    if !names.contains(name) {
                        names.push(name.clone());
                    }
                }
            }
            if !names.is_empty() {
                let owners = self.matching_variant_owners(&names);
                if owners.len() == 1 {
                    let inferred = self.instantiate_variant_owner(&owners[0]);
                    if matches!(self.whnf(&ty), Ty::Infer(_)) {
                        self.unify_types(&ty, &inferred);
                    }
                    ty = self.resolved(&inferred);
                } else if owners.is_empty() {
                    let mut reported = false;
                    for arm in arms {
                        if let PatternKind::Variant { name, .. } = &arm.pattern.kind {
                            if self
                                .matching_variant_owners(std::slice::from_ref(name))
                                .is_empty()
                            {
                                self.error(arm.pattern.span, format!("unknown variant `.{name}`"));
                                reported = true;
                                break;
                            }
                        }
                    }
                    if !reported {
                        self.error(
                            value.span,
                            "match patterns do not fit one union or enum; annotate the value",
                        );
                    }
                    ty = Ty::Unknown;
                } else {
                    self.error(
                        value.span,
                        "match value type is ambiguous; annotate the value",
                    );
                    ty = Ty::Unknown;
                }
            }
        }
        let variants = self.variants_of(&ty);
        if variants.is_none() && !matches!(self.whnf(&ty), Ty::Unknown | Ty::Infer(_)) {
            self.error(
                value.span,
                format!("match needs a union or enum, found {ty}"),
            );
        }
        let base = self.capture_state();
        let mut states = Vec::new();
        let mut result = None;
        let mut result_regions = Vec::new();
        let mut result_origins = Vec::new();
        let mut result_origins_exact = true;
        let mut result_summary_origins = BTreeSet::new();
        let mut result_stack_taint = false;
        let mut result_stack_copy = true;
        let mut failed = false;
        for arm in arms {
            self.restore_state(&base);
            self.scopes.push(HashMap::new());
            let mut bindings = Vec::new();
            let value_info = self.value_regions.get(&value.span).cloned();
            let value_summary_origins = self.summary_origins_of(value, None);
            let binding_summary_origins = self.load_origins(value_summary_origins);
            let value_handle_origin = self.expr_handle_origin(value);
            let binding_refs = value_info.as_ref().map(|info| info.refs.clone()).unwrap_or_default();
            let binding_places = value_info.as_ref().map(|info| info.places.clone()).unwrap_or_default();
            let binding_stored = value_info.as_ref().map(|info| info.stored.clone()).unwrap_or_default();
            let binding_fields = value_info
                .as_ref()
                .map(|info| info.field_places.clone())
                .unwrap_or_default();
            let binding_elem = value_info
                .as_ref()
                .map(|info| info.elem_places.clone())
                .unwrap_or_default();
            let binding_sources = value_info
                .as_ref()
                .map(|info| info.sources.clone())
                .unwrap_or_default();
            let fresh_value = value_info.as_ref().map_or(false, |info| info.stack_fresh);
            let binding_stack_taint = !fresh_value
                && value_info.as_ref().map_or(false, |info| info.stack_taint);
            let binding_stack_copy = !fresh_value
                && value_info.as_ref().map_or(false, |info| info.stack_copy);
            self.bind_pattern(
                &arm.pattern,
                &ty,
                &binding_refs,
                &binding_places,
                &binding_stored,
                &binding_fields,
                &binding_elem,
                &binding_sources,
                binding_stack_taint,
                binding_stack_copy,
                &mut bindings,
            );
            for binding in bindings {
                let PatternBinding {
                    name,
                    ty: binding_ty,
                    span,
                    refs,
                    places,
                    stored,
                    field_places,
                    elem_places,
                    sources,
                    stack_taint,
                    stack_copy,
                    local_owner,
                } = binding;
                if self.report {
                    self.local_types
                        .push((span, format!("binding `{name}`"), binding_ty.clone()));
                }
                let handle_origin = if self.has_handle(&binding_ty) {
                    value_handle_origin.clone()
                } else {
                    None
                };
                let (origins, origin_exact) = self.value_origins(value);
                let summary_origins = if self.has_handle(&binding_ty) {
                    binding_summary_origins.clone()
                } else {
                    BTreeSet::new()
                };
                let self_ref = self.expr_self_ref(value);
                self.bind(
                    &name,
                    Var {
                        ty: binding_ty,
                        decl_span: Some(span),
                        mutable: true,
                        consume: false,
                        creator: false,
                        alive: true,
                        dead: false,
                        unique: false,
                        home: value_regions.first().copied().unwrap_or_else(|| self.current_region()),
                        regions: value_regions.clone(),
                        storage: None,
                        refs,
                        places,
                        stored,
                        field_places,
                        field_sources: HashMap::new(),
                        elem_places,
                        sources,
                        handle_param: false,
                        handle_origin,
                        handle_loaded: true,
                        callee_alloc: self.callee_alloc_expr(value, &ty),
                        origins,
                        origin_exact,
                        summary_origins,
                        invalidated: false,
                        self_ref,
                        stack_taint,
                        stack_copy,
                        stack_fresh: false,
                        local_owner,
                    },
                    span,
                );
            }
            let before = self.errors.len();
            let arm_ty = self.block(&arm.body, expected);
            failed |= self.errors.len() > before;
            Self::push_regions(&mut result_regions, &self.last_regions);
            result_origins.push(self.last_origins.clone());
            result_origins_exact &= self.last_origins_exact;
            result_summary_origins.extend(self.last_summary_origins.iter().copied());
            if self.last_stack_taint {
                result_stack_taint = true;
                result_stack_copy &= self.last_stack_copy;
            }
            result = Some(self.join(result, arm_ty, arm.body.span, !failed));
            self.scopes.pop();
            states.push(self.capture_state());
        }
        if states.is_empty() {
            states.push(base.clone());
        }
        self.merge_states(&base, &states);
        if let Some(variants) = variants {
            self.check_exhaustive(&variants, arms, value.span);
        }
        let expected_ty = self.resolved(expected);
        let ty = if matches!(self.whnf(&expected_ty), Ty::Unknown) {
            result.unwrap_or(Ty::Void)
        } else {
            self.resolved(&expected_ty)
        };
        if result_regions.is_empty() {
            self.set_last_regions(&value_regions);
        } else {
            self.set_last_regions(&result_regions);
        }
        self.last_origins.clear();
        for origins in result_origins {
            Self::extend_origins(&mut self.last_origins, &origins);
        }
        self.last_origins_exact = result_origins_exact
            && !self.last_origins.is_empty()
            && !arms.is_empty();
        self.last_summary_origins = result_summary_origins;
        self.last_stack_taint = result_stack_taint;
        self.last_stack_copy = result_stack_taint && result_stack_copy;
        ty
    }

    fn bind_pattern(
        &mut self,
        pattern: &Pattern,
        ty: &Ty,
        refs: &[RegionId],
        places: &[RegionId],
        stored: &[RegionId],
        field_places: &HashMap<String, Vec<RegionId>>,
        elem_places: &[RegionId],
        sources: &[String],
        stack_taint: bool,
        stack_copy: bool,
        out: &mut Vec<PatternBinding>,
    ) {
        if self.report {
            let resolved = self.resolved(ty);
            self.typed_patterns.insert(pattern.span, resolved);
        }
        match &pattern.kind {
            PatternKind::Wildcard => {}
            PatternKind::Bind(name) => {
                self.reject_reserved(name, pattern.span);
                if self.report {
                    let resolved = self.resolved(ty);
                    self.typed_bindings.insert(pattern.span, resolved);
                }
                out.push(PatternBinding {
                    name: name.clone(),
                    ty: ty.clone(),
                    span: pattern.span,
                    refs: refs.to_vec(),
                    places: places.to_vec(),
                    stored: stored.to_vec(),
                    field_places: field_places.clone(),
                    elem_places: elem_places.to_vec(),
                    sources: sources.to_vec(),
                    stack_taint,
                    stack_copy,
                    local_owner: true,
                })
            }
            PatternKind::Variant { name, fields } => {
                let mut ty = self.resolved(ty);
                let mut variants = self.variants_of(&ty);
                if variants.is_none() && matches!(self.whnf(&ty), Ty::Infer(_)) {
                    let owners = self.matching_variant_owners(std::slice::from_ref(name));
                    if owners.len() == 1 {
                        let inferred = self.instantiate_variant_owner(&owners[0]);
                        self.unify_types(&ty, &inferred);
                        ty = self.resolved(&inferred);
                        variants = self.variants_of(&ty);
                    } else if owners.is_empty() {
                        self.error(pattern.span, format!("unknown variant `.{name}`"));
                        for field in fields {
                            self.bind_pattern(field, &Ty::Unknown, refs, &[], &[], field_places, &[], sources, stack_taint, stack_copy, out);
                        }
                        return;
                    } else {
                        self.error(
                            pattern.span,
                            format!("variant `.{name}` is ambiguous; annotate the value"),
                        );
                        for field in fields {
                            self.bind_pattern(field, &Ty::Unknown, refs, &[], &[], field_places, &[], sources, stack_taint, stack_copy, out);
                        }
                        return;
                    }
                }
                let Some(variants) = variants else {
                    if matches!(self.whnf(&ty), Ty::Unknown) {
                        for field in fields {
                            self.bind_pattern(field, &Ty::Unknown, refs, &[], &[], field_places, &[], sources, stack_taint, stack_copy, out);
                        }
                    } else {
                        self.error(pattern.span, format!("cannot match `.{name}` on type {ty}"));
                    }
                    return;
                };
                let Some((_, payload)) = variants.iter().find(|(variant, _)| variant == name)
                else {
                    self.error(pattern.span, format!("type {ty} has no variant `.{name}`"));
                    return;
                };
                if fields.len() > 1 {
                    self.error(pattern.span, format!("variant `.{name}` takes one payload"));
                }
                let mut payload_places = places.to_vec();
                if !self.is_unboxed_option(&ty) {
                    for region in stored {
                        Self::push_region(&mut payload_places, *region);
                    }
                }
                let payload_stored = if self.is_unboxed_option(&ty) {
                    stored.to_vec()
                } else {
                    let mut regions = stored.to_vec();
                    for region in places {
                        Self::push_region(&mut regions, *region);
                    }
                    regions
                };
                match (payload, fields.first()) {
                    (None, Some(_)) => {
                        self.error(pattern.span, format!("variant `.{name}` has no payload"))
                    }
                    (Some(payload), Some(field)) => self.bind_pattern(
                        field,
                        payload,
                        refs,
                        &payload_places,
                        &payload_stored,
                        field_places,
                        elem_places,
                        sources,
                        stack_taint,
                        stack_copy,
                        out,
                    ),
                    _ => {}
                }
            }
        }
    }

    fn matching_variant_owners(&self, names: &[String]) -> Vec<VariantOwner> {
        if names.is_empty() {
            return Vec::new();
        }
        let mut owners = Vec::new();
        if names.iter().all(|name| name == "some" || name == "none") {
            owners.push(VariantOwner::Option);
        }
        if names.iter().all(|name| name == "ok" || name == "err") {
            owners.push(VariantOwner::Result);
        }
        let mut type_names: Vec<String> = self.types.keys().cloned().collect();
        type_names.sort();
        for type_name in type_names {
            let Some(def) = self.types.get(&type_name) else {
                continue;
            };
            let found = match &def.shape {
                TypeShape::Union(variants) => names
                    .iter()
                    .all(|name| variants.iter().any(|(variant, _)| variant == name)),
                TypeShape::Enum(variants) => names.iter().all(|name| variants.contains(name)),
                _ => false,
            };
            if found {
                owners.push(VariantOwner::Named(type_name));
            }
        }
        owners
    }

    fn instantiate_variant_owner(&mut self, owner: &VariantOwner) -> Ty {
        match owner {
            VariantOwner::Option => Ty::Option(Box::new(self.fresh())),
            VariantOwner::Result => {
                let ok = self.fresh();
                let err = self.fresh();
                Ty::Result(Box::new(ok), Box::new(err))
            }
            VariantOwner::Named(type_name) => {
                let arity = self.types.get(type_name).map_or(0, |def| def.params.len());
                let mut args = Vec::with_capacity(arity);
                for _ in 0..arity {
                    args.push(self.fresh());
                }
                Ty::Named(type_name.clone(), args)
            }
        }
    }

    fn variants_of(&self, ty: &Ty) -> Option<Vec<(String, Option<Ty>)>> {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Option(item) => Some(vec![
                ("none".to_string(), None),
                ("some".to_string(), Some((**item).clone())),
            ]),
            Ty::Result(ok, err) => Some(vec![
                ("ok".to_string(), Some((**ok).clone())),
                ("err".to_string(), Some((**err).clone())),
            ]),
            Ty::Named(name, args) => {
                let def = self.types.get(name)?;
                match &def.shape {
                    TypeShape::Union(variants) => {
                        let subst = subst_for(&def.params, args);
                        Some(
                            variants
                                .iter()
                                .map(|(name, payload)| {
                                    (
                                        name.clone(),
                                        payload.as_ref().map(|ty| substitute(ty, &subst)),
                                    )
                                })
                                .collect(),
                        )
                    }
                    TypeShape::Enum(variants) => {
                        Some(variants.iter().map(|name| (name.clone(), None)).collect())
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn check_exhaustive(
        &mut self,
        variants: &[(String, Option<Ty>)],
        arms: &[MatchArm],
        span: Span,
    ) {
        if arms
            .iter()
            .any(|arm| matches!(arm.pattern.kind, PatternKind::Wildcard))
        {
            return;
        }
        let mut missing = Vec::new();
        for (name, payload) in variants {
            let fields: Vec<&[Pattern]> = arms
                .iter()
                .filter_map(|arm| match &arm.pattern.kind {
                    PatternKind::Variant {
                        name: arm_name,
                        fields,
                    } if arm_name == name => Some(fields.as_slice()),
                    _ => None,
                })
                .collect();
            if fields.is_empty() {
                missing.push(name.clone());
                continue;
            }
            let Some(payload) = payload else {
                continue;
            };
            if fields.iter().any(|fields| fields.is_empty()) {
                continue;
            }
            let nested: Vec<&Pattern> = fields.iter().filter_map(|fields| fields.first()).collect();
            let nested_missing = self.patterns_exhaust(payload, &nested);
            if !nested_missing.is_empty() {
                self.error(
                    span,
                    format!(
                        "match on `.{name}` is missing {}",
                        format_variants(&nested_missing)
                    ),
                );
            }
        }
        if !missing.is_empty() {
            self.error(
                span,
                format!("match is missing {}", format_variants(&missing)),
            );
        }
    }

    fn patterns_exhaust(&self, ty: &Ty, patterns: &[&Pattern]) -> Vec<String> {
        if patterns
            .iter()
            .any(|pattern| matches!(pattern.kind, PatternKind::Wildcard | PatternKind::Bind(_)))
        {
            return Vec::new();
        }
        let Some(variants) = self.variants_of(ty) else {
            return Vec::new();
        };
        let mut missing = Vec::new();
        for (name, payload) in variants {
            let fields: Vec<&[Pattern]> = patterns
                .iter()
                .filter_map(|pattern| match &pattern.kind {
                    PatternKind::Variant {
                        name: pattern_name,
                        fields,
                    } if pattern_name == &name => Some(fields.as_slice()),
                    _ => None,
                })
                .collect();
            if fields.is_empty() {
                missing.push(name);
                continue;
            }
            let Some(payload) = payload else {
                continue;
            };
            if fields.iter().any(|fields| fields.is_empty()) {
                continue;
            }
            let nested: Vec<&Pattern> = fields.iter().filter_map(|fields| fields.first()).collect();
            missing.extend(self.patterns_exhaust(&payload, &nested));
        }
        missing
    }

    fn reset_regions(&mut self, baseline: RegionId) {
        self.regions = vec![
            RegionNode {
                parent: None,
                depth: 0,
                name: Some("main".to_string()),
                kind: RegionKind::Root,
            },
            RegionNode {
                parent: Some(MAIN_REGION),
                depth: 1,
                name: None,
                kind: RegionKind::Caller,
            },
            RegionNode {
                parent: Some(CALL_REGION),
                depth: 2,
                name: None,
                kind: RegionKind::Stack,
            },
        ];
        self.region_stack = vec![baseline];
        self.region_names = vec![("main".to_string(), MAIN_REGION)];
        self.required_nodes.clear();
        self.subregions.clear();
        self.set_last_region(baseline);
    }

    fn recompute_depths(&mut self) {
        let count = self.regions.len();
        for _ in 0..=count {
            for id in 0..count {
                let parent = self.regions[id].parent;
                let depth = match parent {
                    Some(parent) if parent < count => self.regions[parent].depth + 1,
                    _ => 0,
                };
                self.regions[id].depth = depth;
            }
        }
    }

    fn ensure_required_region(&mut self, name: &str) -> RegionId {
        if let Some(id) = self.required_nodes.get(name) {
            return *id;
        }
        let parent = self
            .regions
            .get(CALL_REGION)
            .and_then(|node| node.parent)
            .unwrap_or(MAIN_REGION);
        let depth = self.regions.get(parent).map_or(0, |node| node.depth + 1);
        let id = self.regions.len();
        self.regions.push(RegionNode {
            parent: Some(parent),
            depth,
            name: Some(name.to_string()),
            kind: RegionKind::Required,
        });
        if let Some(caller) = self.regions.get_mut(CALL_REGION) {
            caller.parent = Some(id);
        }
        self.required_nodes.insert(name.to_string(), id);
        self.region_names.push((name.to_string(), id));
        self.recompute_depths();
        id
    }

    fn required_region_name(&self, id: RegionId) -> Option<String> {
        self.required_nodes
            .iter()
            .find_map(|(name, node)| (*node == id).then(|| name.clone()))
    }

    fn active_region_id(&self, name: &str) -> Option<RegionId> {
        self.region_names
            .iter()
            .rev()
            .find_map(|(existing, id)| (existing == name).then_some(*id))
    }

    fn current_region(&self) -> RegionId {
        *self.region_stack.last().unwrap_or(&MAIN_REGION)
    }

    fn stack_region(&self) -> RegionId {
        if self.at_top_level {
            MAIN_REGION
        } else {
            STACK_REGION
        }
    }

    fn region_parent(&self) -> RegionId {
        self.current_region()
    }

    fn block_placeable(&self, block: &Block) -> bool {
        match block.stmts.last() {
            Some(Stmt {
                kind: StmtKind::Expr(expr),
                ..
            }) => self.expr_stack_safe(expr),
            _ => false,
        }
    }

    fn call_result_fresh(&self, expr: &Expr) -> bool {
        let ExprKind::Call { callee, args } = &expr.kind else {
            return false;
        };
        let ExprKind::Name(name) = &callee.kind else {
            return false;
        };
        let Some(sig) = self.values.get(name).and_then(|def| def.sig.as_ref()) else {
            return false;
        };
        if !sig.ret_stack_fresh {
            return false;
        }
        for origin in &sig.summary.returns {
            if let Some(index) = Self::summary_param_index(*origin) {
                if let Some(arg) = args.get(index) {
                    let (taint, copy) = self.expr_stack_flags_any(arg);
                    if taint && !copy {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn expr_stack_safe(&self, expr: &Expr) -> bool {
        let (taint, copy) = self.expr_stack_flags_any(expr);
        if !taint || copy {
            return true;
        }
        match &expr.kind {
            ExprKind::Str(_) | ExprKind::List(_) => match &expr.kind {
                ExprKind::List(values) => values.iter().all(|value| self.expr_stack_safe(value)),
                _ => true,
            },
            ExprKind::Variant { payload, .. } => {
                payload.iter().all(|arg| self.expr_stack_safe(arg))
            }
            ExprKind::Call { callee, args } => match &callee.kind {
                ExprKind::Type(_) => args.iter().all(|arg| match &arg.kind {
                    ExprKind::List(values) => {
                        values.iter().all(|value| self.expr_stack_safe(value))
                    }
                    _ => self.expr_stack_safe(arg),
                }),
                ExprKind::Name(name) if self.types.contains_key(name) => {
                    args.iter().all(|arg| self.expr_stack_safe(arg))
                }
                ExprKind::Name(name) if self.values.contains_key(name) => {
                    self.call_result_fresh(expr)
                }
                _ => false,
            },
            ExprKind::If {
                branches,
                otherwise,
            } => {
                branches
                    .iter()
                    .all(|branch| self.block_placeable(&branch.body))
                    && otherwise
                        .as_ref()
                        .map_or(true, |body| self.block_placeable(body))
            }
            ExprKind::Match { arms, .. } => {
                arms.iter().all(|arm| self.block_placeable(&arm.body))
            }
            ExprKind::Using { body, .. }
            | ExprKind::Region { body, .. }
            | ExprKind::Subregion { body, .. } => self.block_placeable(body),
            ExprKind::Or { value, fallback } => {
                self.expr_stack_safe(value)
                    && (matches!(fallback.kind, ExprKind::Fail)
                        || self.expr_stack_safe(fallback))
            }
            _ => false,
        }
    }

    fn last_stack_flags(&self) -> (bool, bool) {
        (self.last_stack_taint, self.last_stack_copy)
    }

    fn expr_stack_flags_any(&self, expr: &Expr) -> (bool, bool) {
        if let Some(info) = self.value_regions.get(&expr.span) {
            (info.stack_taint, info.stack_copy)
        } else {
            (false, true)
        }
    }

    fn call_result_stack_flags(&self, expr: &Expr, ty: &Ty, own_region: RegionId) -> (bool, bool) {
        let ExprKind::Call { callee, args } = &expr.kind else {
            return (false, false);
        };
        let _ = own_region;
        let stack_backed = !self.at_top_level;
        if matches!(callee.kind, ExprKind::Type(_)) {
            let array_ty = self.resolved(ty);
            if !matches!(array_ty, Ty::Array(..)) {
                return (false, false);
            }
            if !stack_backed {
                return (false, false);
            }
            let mut copy = true;
            for arg in args {
                match &arg.kind {
                    ExprKind::List(values) => {
                        for value in values {
                            let (taint, value_copy) = self.expr_stack_flags_any(value);
                            if taint && !value_copy {
                                copy = false;
                            }
                        }
                    }
                    _ => {
                        let (taint, value_copy) = self.expr_stack_flags_any(arg);
                        if taint && !value_copy {
                            copy = false;
                        }
                    }
                }
            }
            return (true, copy);
        }
        let ExprKind::Name(name) = &callee.kind else {
            return (false, false);
        };
        match name.as_str() {
            "new" => {
                let mut taint = false;
                let mut check_value = |value: &Expr| {
                    let (v_taint, v_copy) = self.expr_stack_flags_any(value);
                    if v_taint && !v_copy {
                        taint = true;
                    }
                };
                for arg in &args[1..] {
                    match &arg.kind {
                        ExprKind::NamedFields(fields) => {
                            for (_, value) in fields {
                                check_value(value);
                            }
                        }
                        ExprKind::List(values) => {
                            for value in values {
                                check_value(value);
                            }
                        }
                        _ => {
                            if !matches!(
                                self.resolved(ty),
                                Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..)
                            ) {
                                check_value(arg);
                            }
                        }
                    }
                }
                (taint, false)
            }
            "copy" | "transmute" | "transmute/deep" | "escape" => args
                .first()
                .map(|arg| self.expr_stack_flags_any(arg))
                .unwrap_or((false, false)),
            "clone" | "format" | "map" | "table-entries" | "ffi-copy" => (false, false),
            _ if self.types.contains_key(name) => {
                if !stack_backed {
                    return (false, false);
                }
                let mut copy = !self.has_handle(ty) && !self.has_owning(ty);
                if copy {
                    for arg in args {
                        let (arg_taint, arg_copy) = self.expr_stack_flags_any(arg);
                        if arg_taint && !arg_copy {
                            copy = false;
                        }
                    }
                }
                (true, copy)
            }
            _ => {
                let Some(sig) = self
                    .values
                    .get(name)
                    .and_then(|def| def.sig.as_ref())
                else {
                    return (false, false);
                };
                let mut any_stack = sig.ret_stack_taint;
                let mut taint = sig.ret_stack_taint;
                let mut copy = sig.ret_stack_copy;
                if !any_stack {
                    copy = true;
                }
                for origin in &sig.summary.returns {
                    let index = match origin {
                        Origin::Param(index) | Origin::Inside(index) => *index,
                        _ => continue,
                    };
                    let Some(arg) = args.get(index) else {
                        continue;
                    };
                    let (arg_taint, arg_copy) = self.expr_stack_flags_any(arg);
                    if arg_taint {
                        any_stack = true;
                        taint = true;
                        copy &= arg_copy;
                    }
                }
                if !any_stack {
                    return (false, false);
                }
                (taint, copy)
            }
        }
    }

    fn region_label(&self, id: RegionId) -> String {
        match self.regions.get(id) {
            Some(node) => match &node.name {
                Some(name) => name.clone(),
                None => match node.kind {
                    RegionKind::Root => "main".to_string(),
                    RegionKind::Caller => "caller".to_string(),
                    RegionKind::Stack => "stack".to_string(),
                    RegionKind::Region => "region".to_string(),
                    RegionKind::Subregion => "subregion".to_string(),
                    RegionKind::Required => "required region".to_string(),
                    RegionKind::Storage => "storage".to_string(),
                },
            },
            None => "unknown".to_string(),
        }
    }

    fn push_region_node(
        &mut self,
        parent: RegionId,
        name: Option<String>,
        kind: RegionKind,
    ) -> RegionId {
        let depth = self.regions.get(parent).map_or(0, |node| node.depth + 1);
        let id = self.regions.len();
        self.regions.push(RegionNode {
            parent: Some(parent),
            depth,
            name,
            kind,
        });
        id
    }

    fn is_ancestor(&self, ancestor: RegionId, mut node: RegionId) -> bool {
        loop {
            if node == ancestor {
                return true;
            }
            match self.regions.get(node).and_then(|n| n.parent) {
                Some(parent) => node = parent,
                None => return false,
            }
        }
    }

    fn scan_regions(&mut self) {
        self.item_declared.clear();
        let mut active = vec!["main".to_string()];
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            self.declared_regions.clear();
            match item.kind {
                ItemKind::Fn { body, .. } => {
                    self.scan_block_regions(&body, &mut active);
                }
                ItemKind::Let { value, .. } => {
                    self.scan_expr_regions(&value, &mut active);
                }
                _ => {}
            }
            self.item_declared.push(self.declared_regions.clone());
        }
    }

    fn scan_block_regions(&mut self, block: &Block, active: &mut Vec<String>) {
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::Let { value, .. } => {
                    self.scan_expr_regions(value, active);
                }
                StmtKind::Assign { target, value } => {
                    self.scan_expr_regions(target, active);
                    self.scan_expr_regions(value, active);
                }
                StmtKind::Expr(expr) => self.scan_expr_regions(expr, active),
            }
        }
    }

    fn scan_expr_regions(&mut self, expr: &Expr, active: &mut Vec<String>) {
        match &expr.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::Name(_)
            | ExprKind::Type(_)
            | ExprKind::Fail => {}
            ExprKind::List(values) => {
                for value in values {
                    self.scan_expr_regions(value, active);
                }
            }
            ExprKind::NamedFields(fields) => {
                for (_, value) in fields {
                    self.scan_expr_regions(value, active);
                }
            }
            ExprKind::Field { target, .. } => self.scan_expr_regions(target, active),
            ExprKind::Variant { payload, .. } => {
                for arg in payload {
                    self.scan_expr_regions(arg, active);
                }
            }
            ExprKind::Call { callee, args } => {
                self.scan_expr_regions(callee, active);
                for arg in args {
                    self.scan_expr_regions(arg, active);
                }
            }
            ExprKind::ExternCall { args, .. } => {
                for arg in args {
                    self.scan_expr_regions(arg, active);
                }
            }
            ExprKind::Index { target, index } => {
                self.scan_expr_regions(target, active);
                self.scan_expr_regions(index, active);
            }
            ExprKind::Slice { target, start, end } => {
                self.scan_expr_regions(target, active);
                if let Some(start) = start {
                    self.scan_expr_regions(start, active);
                }
                if let Some(end) = end {
                    self.scan_expr_regions(end, active);
                }
            }
            ExprKind::Or { value, fallback } => {
                self.scan_expr_regions(value, active);
                self.scan_expr_regions(fallback, active);
            }
            ExprKind::If {
                branches,
                otherwise,
            } => {
                for branch in branches {
                    self.scan_expr_regions(&branch.cond, active);
                    self.scan_block_regions(&branch.body, active);
                }
                if let Some(otherwise) = otherwise {
                    self.scan_block_regions(otherwise, active);
                }
            }
            ExprKind::While { cond, body } => {
                self.scan_expr_regions(cond, active);
                self.scan_block_regions(body, active);
            }
            ExprKind::Match { value, arms } => {
                self.scan_expr_regions(value, active);
                for arm in arms {
                    self.scan_block_regions(&arm.body, active);
                }
            }
            ExprKind::Region { name, body } | ExprKind::Subregion { name, body } => {
                let mut pushed = false;
                if let Some(name) = name {
                    self.declared_regions.insert(name.clone());
                    if active.iter().any(|existing| existing == name) {
                        self.error(
                            expr.span,
                            format!("conflicting region `{name}`: nested duplicate"),
                        );
                    } else {
                        active.push(name.clone());
                        pushed = true;
                    }
                }
                self.scan_block_regions(body, active);
                if pushed {
                    active.pop();
                }
            }
            ExprKind::Using { target, body } => {
                self.scan_expr_regions(target, active);
                self.scan_block_regions(body, active);
            }
            ExprKind::Fn { body, .. } => self.scan_block_regions(body, active),
        }
    }

    fn region_expr(&mut self, name: &Option<String>, body: &Block, span: Span) -> Ty {
        let parent = self.region_parent();
        let id = self.push_region_node(parent, name.clone(), RegionKind::Region);
        let mut pushed_name = false;
        if let Some(name) = name {
            if self.required_nodes.contains_key(name) {
                self.error(
                    span,
                    format!("conflicting region `{name}`: already required by `using`"),
                );
            } else if self
                .region_names
                .iter()
                .any(|(existing, _)| existing == name)
            {
                self.error(
                    span,
                    format!("conflicting region `{name}`: nested duplicate"),
                );
            } else {
                self.region_names.push((name.clone(), id));
                pushed_name = true;
            }
        }
        self.region_stack.push(id);
        self.block(body, &Ty::Unknown);
        self.region_stack.pop();
        if pushed_name {
            self.region_names.retain(|(_, region)| *region != id);
        }
        self.set_last_region(self.current_region());
        Ty::Void
    }

    fn subregion_expr(&mut self, name: &Option<String>, body: &Block, span: Span) -> Ty {
        let parent = self.region_parent();
        let label = name.clone().unwrap_or_else(|| "subregion".to_string());
        let id = self.push_region_node(parent, name.clone(), RegionKind::Subregion);
        if let Some(name) = name {
            if self.required_nodes.contains_key(name) {
                self.error(
                    span,
                    format!("conflicting region `{name}`: already required by `using`"),
                );
            } else if self
                .region_names
                .iter()
                .any(|(existing, _)| existing == name)
            {
                self.error(
                    span,
                    format!("conflicting region `{name}`: nested duplicate"),
                );
            } else {
                self.region_names.push((name.clone(), id));
            }
        }
        self.region_stack.push(id);
        self.subregions.push(SubregionFrame {
            id,
            parent,
            escaped: false,
        });
        let ty = self.block(body, &Ty::Unknown);
        let escaped = self.subregions.last().map_or(false, |frame| frame.escaped);
        self.subregions.pop();
        if !escaped {
            if self.region_stack.last() == Some(&id) {
                self.region_stack.pop();
            }
            self.region_names.retain(|(_, region)| *region != id);
            if !is_void(&ty) && self.last_regions.contains(&id) {
                self.error(
                    body.span,
                    format!(
                        "value created in subregion `{label}` does not outlive it; use `escape`"
                    ),
                );
            }
        }
        if is_void(&ty) {
            self.set_last_region(self.current_region());
        }
        self.last_origins.clear();
        self.last_origins_exact = false;
        self.last_summary_origins.clear();
        ty
    }

    fn using_expr(&mut self, target: &Expr, body: &Block) -> Ty {
        let ExprKind::Name(name) = &target.kind else {
            self.error(
                target.span,
                "`using` takes an owning variable or region name",
            );
            return self.block_in_place(body, &Ty::Unknown);
        };
        if self.types.contains_key(name) || builtin_type_name(name) {
            self.error(
                target.span,
                format!("`using` takes an owning variable or region, not type `{name}`"),
            );
            return self.block_in_place(body, &Ty::Unknown);
        }
        let region = if let Some((index, var)) = self
            .lookup_var_at(name)
            .map(|(index, var)| (index, var.clone()))
        {
            if self.report {
                let ty = self.resolved(&var.ty);
                self.typed_exprs.insert(target.span, ty);
            }
            self.note_capture(index, name);
            let value_region = var
                .regions
                .first()
                .copied()
                .unwrap_or_else(|| self.current_region());
            if !matches!(var.ty, Ty::Unknown) && !self.owns(&var.ty) {
                self.error(
                    target.span,
                    format!("`using` needs an owning value, found {}", var.ty),
                );
                value_region
            } else if let Some(storage) = var.storage {
                storage
            } else {
                let storage = self.new_storage(value_region);
                if let Some(binding) = self.var_mut(name) {
                    binding.storage = Some(storage);
                }
                storage
            }
        } else if let Some(id) = self.active_region_id(name) {
            id
        } else {
            self.require_region(name, target.span)
        };
        let using_param = self.lookup_var(name).and_then(|var| {
            let mut indices = BTreeSet::new();
            for origin in &var.summary_origins {
                if let Some(index) = Self::summary_param_index(*origin) {
                    indices.insert(index);
                }
            }
            (indices.len() == 1).then(|| *indices.iter().next().unwrap())
        });
        self.summary_using.push(using_param);
        self.region_stack.push(region);
        let ty = self.block_in_place(body, &Ty::Unknown);
        self.region_stack.pop();
        self.summary_using.pop();
        if is_void(&ty) {
            self.set_last_region(self.current_region());
        }
        ty
    }

    fn require_region(&mut self, name: &str, span: Span) -> RegionId {
        let id = self.ensure_required_region(name);
        match &self.current_fn {
            Some(function) if function != "main" => {
                self.fn_requirements.insert(name.to_string());
            }
            _ => self.error(span, format!("unknown region `{name}`")),
        }
        id
    }

    fn closure_expr(&mut self, params: &[Param], body: &Block, expected: &Ty) -> Ty {
        let outer_region = self.current_region();
        let expected_fn = match self.fn_ty(expected) {
            Some(Ty::Fn(fn_params, ret)) if fn_params.len() == params.len() => {
                Some((fn_params, *ret))
            }
            _ => None,
        };
        let expected_params = expected_fn.as_ref().map(|(params, _)| params.clone());
        let expected_ret = expected_fn.map_or(Ty::Unknown, |(_, ret)| ret);
        let mut scope = HashMap::new();
        let mut tys = Vec::new();
        for (index, param) in params.iter().enumerate() {
            self.reject_reserved(&param.name, param.span);
            let ty = expected_params
                .as_ref()
                .and_then(|params| params.get(index).cloned())
                .unwrap_or_else(|| self.fresh());
            let handle_origin = Some(format!("{CLOSURE_PARAM_ORIGIN}{}", param.name));
            scope.insert(
                param.name.clone(),
                Var {
                    ty: ty.clone(),
                    decl_span: None,
                    mutable: true,
                    consume: param.consume,
                    creator: param.consume,
                    alive: true,
                    dead: false,
                    unique: param.consume,
                    home: outer_region,
                    regions: vec![outer_region],
                    storage: None,
                    refs: Vec::new(),
                    places: if self.has_handle(&ty) {
                        vec![outer_region]
                    } else {
                        Vec::new()
                    },
                    stored: Vec::new(),
                    field_places: HashMap::new(),
                    field_sources: HashMap::new(),
                    elem_places: Vec::new(),
                    sources: Vec::new(),
                    handle_param: false,
                    handle_origin,
                    handle_loaded: false,
                    callee_alloc: false,
                    origins: Vec::new(),
                    origin_exact: false,
                    summary_origins: BTreeSet::new(),
                    invalidated: false,
                    self_ref: false,
                    stack_taint: false,
                    stack_copy: false,
                    stack_fresh: false,
                    local_owner: false,
                },
            );
            tys.push(ty);
        }
        let base = self.scopes.len();
        self.scopes.push(scope);
        self.closure_frames.push(ClosureFrame {
            base,
            captured: false,
        });
        let saved_fixed = self.allow_fixed_array;
        self.allow_fixed_array = false;
        let ret = self.block(body, &expected_ret);
        self.allow_fixed_array = saved_fixed;
        let ret = self.resolved(&ret);
        let captured = self
            .closure_frames
            .pop()
            .map_or(false, |frame| frame.captured);
        self.scopes.pop();
        self.set_last_region(outer_region);
        let tys: Vec<Ty> = tys.iter().map(|ty| self.resolved(ty)).collect();
        if captured {
            Ty::Closure(tys, Box::new(ret))
        } else {
            Ty::Fn(tys, Box::new(ret))
        }
    }

    fn check_error_propagation(&mut self, err: &Ty, span: Span) {
        let err = self.resolved(err);
        if matches!(err, Ty::Unknown) {
            return;
        }
        let current = match self.error_ty.clone() {
            Some(current) => self.resolved(&current),
            None => {
                let ret = self.resolved(&self.ret);
                if matches!(ret, Ty::Infer(_)) {
                    let ok = self.fresh();
                    let err_union = self.fresh();
                    let result = Ty::Result(Box::new(ok), Box::new(err_union.clone()));
                    self.unify_types(&ret, &result);
                    self.unify_types(&err_union, &err);
                    let inferred = self.resolved(&err_union);
                    self.error_ty = Some(inferred);
                    return;
                }
                self.error(span, "`or fail` needs a result return type");
                return;
            }
        };
        let mark = self.infer.checkpoint();
        if self.unify_types(&current, &err) {
            return;
        }
        self.infer.rollback(mark);
        if let Some(variants) = self.variants_of(&current) {
            for (_, payload) in variants {
                let Some(payload) = payload else {
                    continue;
                };
                let mark = self.infer.checkpoint();
                if self.unify_types(&payload, &err) {
                    return;
                }
                self.infer.rollback(mark);
            }
        }
        self.error(span, format!("error type {err} is not part of {current}"));
    }

    fn check_error_region(&mut self, err: &Ty, regions: &[RegionId], span: Span) {
        let err = self.resolved(err);
        if matches!(
            err,
            Ty::Unknown
                | Ty::Infer(_)
                | Ty::Void
                | Ty::Bool
                | Ty::Int(_)
                | Ty::IntLit
                | Ty::Float(_)
        ) {
            return;
        }
        let Some(region) = regions
            .iter()
            .copied()
            .find(|region| !self.region_outlives_fn(*region))
        else {
            return;
        };
        let label = self.region_label(region);
        self.error(
            span,
            format!(
                "`or fail` cannot propagate {err} allocated in region `{label}`, which does not outlive the function; allocate the error payload in `main`, the caller region, or a required region"
            ),
        );
    }

    fn region_outlives_fn(&self, mut region: RegionId) -> bool {
        for _ in 0..self.regions.len() {
            let Some(node) = self.regions.get(region) else {
                return false;
            };
            match node.kind {
                RegionKind::Root | RegionKind::Caller | RegionKind::Required => return true,
                RegionKind::Stack | RegionKind::Region | RegionKind::Subregion => return false,
                RegionKind::Storage => match node.parent {
                    Some(parent) => region = parent,
                    None => return false,
                },
            }
        }
        false
    }

    fn owns(&self, ty: &Ty) -> bool {
        match self.resolved(ty) {
            Ty::Named(name, _) => self.types.get(&name).map_or(false, |def| def.owning),
            _ => false,
        }
    }

    fn has_owning(&self, ty: &Ty) -> bool {
        self.has_owning_seen(ty, &mut Vec::new())
    }

    fn has_owning_seen(&self, ty: &Ty, seen: &mut Vec<String>) -> bool {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) => false,
            Ty::Option(item) => self.has_owning_seen(item, seen),
            Ty::Result(ok, err) => {
                self.has_owning_seen(ok, seen) || self.has_owning_seen(err, seen)
            }
            Ty::Named(name, args) => {
                let Some(def) = self.types.get(name) else {
                    return false;
                };
                if def.owning {
                    return true;
                }
                if seen.contains(name) {
                    return false;
                }
                seen.push(name.clone());
                let subst = subst_for(&def.params, args);
                let result = match &def.shape {
                    TypeShape::Product(fields) => fields
                        .iter()
                        .any(|(_, ty)| self.has_owning_seen(&substitute(ty, &subst), seen)),
                    TypeShape::Union(variants) => variants.iter().any(|(_, payload)| {
                        payload.as_ref().map_or(false, |ty| {
                            self.has_owning_seen(&substitute(ty, &subst), seen)
                        })
                    }),
                    TypeShape::Enum(_) | TypeShape::Fn(_, _) => false,
                };
                seen.pop();
                result
            }
            _ => false,
        }
    }

    fn has_handle(&self, ty: &Ty) -> bool {
        self.has_handle_seen(ty, &mut Vec::new())
    }

    fn has_handle_seen(&self, ty: &Ty, seen: &mut Vec<String>) -> bool {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) => true,
            Ty::Option(item) => self.has_handle_seen(item, seen),
            Ty::Result(ok, err) => {
                self.has_handle_seen(ok, seen) || self.has_handle_seen(err, seen)
            }
            Ty::Named(name, args) => {
                let Some(def) = self.types.get(name) else {
                    return false;
                };
                if def.owning {
                    return true;
                }
                if seen.contains(name) {
                    return false;
                }
                seen.push(name.clone());
                let subst = subst_for(&def.params, args);
                let result = match &def.shape {
                    TypeShape::Product(fields) => fields
                        .iter()
                        .any(|(_, ty)| self.has_handle_seen(&substitute(ty, &subst), seen)),
                    TypeShape::Union(variants) => variants.iter().any(|(_, payload)| {
                        payload.as_ref().map_or(false, |ty| {
                            self.has_handle_seen(&substitute(ty, &subst), seen)
                        })
                    }),
                    TypeShape::Enum(_) | TypeShape::Fn(_, _) => false,
                };
                seen.pop();
                result
            }
            _ => false,
        }
    }

    fn special_form(&mut self, name: &str, args: &[Expr], span: Span) -> Option<Ty> {
        match name {
            "new" => Some(self.new_expr(name, args, span)),
            "copy" | "clone" | "transmute" | "transmute/deep" => {
                Some(self.movement(name, args, span))
            }
            "append" => Some(self.append_expr(args, span)),
            "map" => Some(self.map_expr(args, span)),
            "invalidate" => Some(self.invalidate_expr(args, span)),
            "escape" => Some(self.escape_expr(args, span)),
            "as" => Some(self.cast_expr(args, span)),
            _ => None,
        }
    }

    fn cast_expr(&mut self, args: &[Expr], span: Span) -> Ty {
        if args.len() != 2 {
            self.error(
                span,
                format!(
                    "`as` takes a type and a value, not {} arguments",
                    args.len()
                ),
            );
            for arg in args.iter().skip(1) {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let type_params = self.type_params.clone();
        let target = self.expr_as_type(&args[0], &type_params);
        let target = self.resolved(&target);
        if !matches!(target, Ty::Unknown) && !is_cast_scalar(&target) {
            self.error(
                args[0].span,
                format!("`as` target must be a primitive scalar type, found {target}"),
            );
        }
        let source = self.expr(&args[1], &Ty::Unknown);
        let source = self.resolved(&source);
        if matches!(source, Ty::Unknown | Ty::Infer(_) | Ty::Param(_)) {
            self.error(
                args[1].span,
                "cannot determine the source type of `as`; add an annotation",
            );
        } else if !is_cast_scalar(&source) && !matches!(source, Ty::IntLit) {
            self.error(
                args[1].span,
                format!("`as` needs a primitive scalar value, found {source}"),
            );
        }
        self.set_last_region(self.current_region());
        if is_cast_scalar(&target) {
            target
        } else {
            Ty::Unknown
        }
    }

    fn product_fields(&self, ty: &Ty) -> Option<Vec<(String, Ty)>> {
        let ty = self.resolved(ty);
        let Ty::Named(name, args) = &ty else {
            return None;
        };
        let def = self.types.get(name)?;
        let TypeShape::Product(fields) = &def.shape else {
            return None;
        };
        let subst = subst_for(&def.params, args);
        Some(
            fields
                .iter()
                .map(|(field, field_ty)| (field.clone(), substitute(field_ty, &subst)))
                .collect(),
        )
    }

    fn check_initializer_value(&mut self, value: &Expr, ty: &Ty) {
        let actual = self.expr(value, ty);
        let actual = self.resolved(&actual);
        if has_ptr(&actual) {
            self.error(
                value.span,
                "`ptr` cannot be stored in a field or initializer",
            );
        }
        self.mark_aliased(value, &actual);
        self.typed_handle_value(value, ty);
        let dest = self.current_region();
        self.ensure_store_outlives(value, &actual, dest, None, "initializer");
        self.record_alloc_summary_store(value, &actual);
    }

    fn new_expr(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.is_empty() {
            self.error(
                span,
                format!("`{name}` takes a type and an optional initializer"),
            );
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let type_params = self.type_params.clone();
        let ty = self.expr_as_type(&args[0], &type_params);
        let ty = self.resolved(&ty);
        if matches!(ty, Ty::Void) {
            self.error(
                args[0].span,
                format!("cannot allocate `void` with `{name}`"),
            );
        }
        self.set_last_region(self.current_region());
        if self.at_top_level {
            self.error(span, "top-level values cannot allocate in a region with `new`");
            for arg in &args[1..] {
                self.check_initializer_arg_unknown(arg);
            }
            self.set_last_region(self.current_region());
            return ty;
        }
        if matches!(&ty, Ty::Array(..)) {
            self.error(
                span,
                "`new` cannot allocate a fixed array; fixed arrays are stack or static values",
            );
            for arg in &args[1..] {
                self.check_initializer_arg_unknown(arg);
            }
            self.set_last_region(self.current_region());
            return ty;
        }
        if matches!(&ty, Ty::Named(name, _) if name == "table-entry") {
            self.error(
                span,
                "`new` cannot construct a table entry; use `(table-entries t)`",
            );
            for arg in &args[1..] {
                self.check_initializer_arg_unknown(arg);
            }
            self.set_last_region(self.current_region());
            return ty;
        }
        if args.len() == 1 {
            return ty;
        }
        if matches!(&ty, Ty::Named(name, _) if name == "table") {
            self.error(
                span,
                "`new` table initializer does not accept values; tables start empty",
            );
            for arg in &args[1..] {
                self.check_initializer_arg_unknown(arg);
            }
            self.set_last_region(self.current_region());
            return ty;
        }
        let named_count = args[1..]
            .iter()
            .filter(|arg| matches!(arg.kind, ExprKind::NamedFields(_)))
            .count();
        if named_count > 0 {
            if named_count > 1 || args.len() != 2 {
                self.error(span, "named fields cannot be mixed with positional values");
                for arg in &args[1..] {
                    self.check_initializer_arg_unknown(arg);
                }
                self.set_last_region(self.current_region());
                return ty;
            }
            let ExprKind::NamedFields(fields) = &args[1].kind else {
                unreachable!();
            };
            let Some(product) = self.product_fields(&ty) else {
                self.error(
                    args[1].span,
                    format!("named field initializer needs a product type, found {ty}"),
                );
                for (_, value) in fields {
                    self.expr(value, &Ty::Unknown);
                }
                self.set_last_region(self.current_region());
                return ty;
            };
            let mut seen = HashSet::new();
            for (field, value) in fields {
                if !seen.insert(field.clone()) {
                    self.error(
                        value.span,
                        format!("field `{field}` is initialized more than once"),
                    );
                }
                if let Some((_, field_ty)) = product.iter().find(|(name, _)| name == field) {
                    let field_ty = field_ty.clone();
                    self.check_initializer_value(value, &field_ty);
                } else {
                    self.error(value.span, format!("type {ty} has no field `{field}`"));
                    self.expr(value, &Ty::Unknown);
                }
            }
            self.set_last_region(self.current_region());
            return ty;
        }
        let product = self.product_fields(&ty);
        match &ty {
            Ty::Array(len, item) => {
                if args.len() != 2 {
                    self.error(
                        span,
                        format!(
                            "`{name}` fixed array initializer takes one list, not {} values",
                            args.len() - 1
                        ),
                    );
                    for arg in &args[1..] {
                        self.expr(arg, &Ty::Unknown);
                    }
                    self.set_last_region(self.current_region());
                    return ty;
                }
                if matches!(args[1].kind, ExprKind::List(_)) {
                    let _ = item;
                    self.expr(&args[1], &ty);
                } else {
                    self.error(
                        args[1].span,
                        format!(
                            "`{name}` fixed array `[{len}]...` initializer must be a list of {len} elements"
                        ),
                    );
                    self.expr(&args[1], &Ty::Unknown);
                }
                self.set_last_region(self.current_region());
                ty
            }
            Ty::Slice(item) | Ty::Growable(item) => {
                if args.len() != 2 {
                    self.error(
                        span,
                        format!(
                            "`{name}` slice initializer takes one size or list, not {} values",
                            args.len() - 1
                        ),
                    );
                    for arg in &args[1..] {
                        self.expr(arg, &Ty::Unknown);
                    }
                    self.set_last_region(self.current_region());
                    return ty;
                }
                let elem_ty = (**item).clone();
                match &args[1].kind {
                    ExprKind::List(values) => {
                        for value in values {
                            let actual = self.expr(value, &elem_ty);
                            let actual = self.resolved(&actual);
                            self.mark_aliased(value, &actual);
                            self.typed_handle_value(value, &actual);
                            let dest = self.current_region();
                            self.ensure_store_outlives(
                                value,
                                &actual,
                                dest,
                                None,
                                "slice initializer",
                            );
                            self.record_alloc_summary_store(value, &actual);
                        }
                    }
                    ExprKind::Str(_) if matches!(elem_ty, Ty::Int(Int::U8)) => {
                        let bytes = Ty::Slice(Box::new(Ty::Int(Int::U8)));
                        self.expr(&args[1], &bytes);
                    }
                    _ => {
                        self.size_expr(&args[1]);
                    }
                }
                self.set_last_region(self.current_region());
                ty
            }
            _ if product.is_some() => {
                let fields = product.unwrap();
                let provided = &args[1..];
                if provided.len() > fields.len() {
                    self.error(
                        span,
                        format!(
                            "`{name}` initializes {} values for {ty}, which has {} fields",
                            provided.len(),
                            fields.len()
                        ),
                    );
                }
                if let Some(indexes) = positional_field_indexes(&fields, provided) {
                    for (arg, index) in provided.iter().zip(indexes) {
                        let field_ty = fields[index].1.clone();
                        self.check_initializer_value(arg, &field_ty);
                    }
                } else {
                    for (arg, (_, field_ty)) in provided.iter().zip(fields.iter()) {
                        let field_ty = field_ty.clone();
                        self.check_initializer_value(arg, &field_ty);
                    }
                    for arg in provided.iter().skip(fields.len()) {
                        self.expr(arg, &Ty::Unknown);
                    }
                }
                self.set_last_region(self.current_region());
                ty
            }
            _ if matches!(ty, Ty::Bool | Ty::Int(_) | Ty::IntLit | Ty::Float(_)) => {
                if args.len() != 2 {
                    self.error(
                        span,
                        format!(
                            "`{name}` scalar initializer takes one value, not {}",
                            args.len() - 1
                        ),
                    );
                    for arg in &args[1..] {
                        self.expr(arg, &Ty::Unknown);
                    }
                } else {
                    self.check_initializer_value(&args[1], &ty);
                }
                self.set_last_region(self.current_region());
                ty
            }
            _ => {
                self.error(
                    args[1].span,
                    format!(
                        "`{name}` initializer needs a slice, product, or scalar type, found {ty}"
                    ),
                );
                for arg in &args[1..] {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(self.current_region());
                ty
            }
        }
    }

    fn check_initializer_arg_unknown(&mut self, arg: &Expr) {
        match &arg.kind {
            ExprKind::NamedFields(fields) => {
                for (_, value) in fields {
                    self.expr(value, &Ty::Unknown);
                }
            }
            _ => {
                self.expr(arg, &Ty::Unknown);
            }
        }
    }

    fn movement(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.len() != 2 {
            self.error(
                span,
                format!("`{name}` takes a value and a destination region"),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let destination = self.check_destination(&args[1]);
        let fallback_region = self.current_region();
        match name {
            "copy" => {
                let ty = self.expr(&args[0], &Ty::Unknown);
                let source_regions = self.last_regions.clone();
                if self.has_owning(&ty) {
                    self.error(
                        span,
                        format!("`copy` cannot copy owning type {ty}; use `clone`"),
                    );
                } else if self.has_handle(&ty) {
                    if let Some(dest) = destination {
                        if source_regions
                            .iter()
                            .any(|region| !self.is_ancestor(*region, dest))
                        {
                            self.error(
                                span,
                                format!(
                                    "`copy` cannot prove source storage outlives destination region; use `clone`"
                                ),
                            );
                        }
                    }
                }
                self.set_last_region(destination.unwrap_or(fallback_region));
                ty
            }
            "clone" => {
                let ty = self.expr(&args[0], &Ty::Unknown);
                if matches!(self.resolved(&ty), Ty::Array(..)) {
                    self.error(
                        span,
                        format!("`clone` is not supported for fixed array type {ty}"),
                    );
                }
                self.set_last_region(destination.unwrap_or(fallback_region));
                ty
            }
            "transmute" => {
                if let Some(ty) = self.top_level_array_ty(&args[0]) {
                    self.error(
                        span,
                        format!("`transmute` is not supported for fixed array type {ty}"),
                    );
                    self.set_last_region(destination.unwrap_or(fallback_region));
                    return ty;
                }
                let ty = self.take_source(&args[0], name);
                if matches!(self.resolved(&ty), Ty::Array(..)) {
                    self.error(
                        span,
                        format!("`transmute` is not supported for fixed array type {ty}"),
                    );
                    self.set_last_region(destination.unwrap_or(fallback_region));
                    return ty;
                }
                let source_regions = self.last_regions.clone();
                if !self.owns(&ty)
                    && self.needs_deep_move(&ty)
                    && destination.map_or(false, |dest| {
                        source_regions
                            .iter()
                            .any(|region| !self.is_ancestor(*region, dest))
                    })
                {
                    self.error(
                        span,
                        "`transmute` would move a handle across regions; use `transmute/deep`",
                    );
                }
                self.set_last_region(destination.unwrap_or(fallback_region));
                ty
            }
            _ => {
                if let Some(ty) = self.top_level_array_ty(&args[0]) {
                    self.error(
                        span,
                        format!("`{name}` is not supported for fixed array type {ty}"),
                    );
                    self.set_last_region(destination.unwrap_or(fallback_region));
                    return ty;
                }
                let ty = self.take_source(&args[0], name);
                if matches!(self.resolved(&ty), Ty::Array(..)) {
                    self.error(
                        span,
                        format!("`{name}` is not supported for fixed array type {ty}"),
                    );
                }
                self.set_last_region(destination.unwrap_or(fallback_region));
                ty
            }
        }
    }

    fn top_level_array_ty(&mut self, expr: &Expr) -> Option<Ty> {
        let ExprKind::Name(name) = &expr.kind else {
            return None;
        };
        if self.lookup_var(name).is_some() {
            return None;
        }
        let ty = self.values.get(name)?.ty.clone();
        let ty = self.instantiate(&ty);
        let ty = self.resolved(&ty);
        if matches!(ty, Ty::Array(..)) {
            Some(ty)
        } else {
            None
        }
    }

    fn append_expr(&mut self, args: &[Expr], span: Span) -> Ty {
        let fallback = self.current_region();
        if !self.check_arity("append", args, 2, span) {
            self.set_last_region(fallback);
            return Ty::Unknown;
        }
        if let Some(ty) = self.top_level_array_ty(&args[0]) {
            let Ty::Array(_, item) = &ty else {
                unreachable!();
            };
            self.error(
                args[0].span,
                format!(
                    "`append` cannot grow fixed array `{ty}`; declare a growable `[..]{item}` instead"
                ),
            );
            let item = (**item).clone();
            self.expr(&args[1], &item);
            self.set_last_region(fallback);
            return ty;
        }
        let is_lvalue = matches!(
            args[0].kind,
            ExprKind::Name(_) | ExprKind::Field { .. } | ExprKind::Index { .. }
        );
        let before = self.errors.len();
        let (slice_ty, mutable) = if is_lvalue {
            let info = self.lvalue_info(&args[0]);
            if info.table.is_some() {
                self.error(
                    args[0].span,
                    "`append` cannot target a table entry; assign a new value instead",
                );
            }
            if let ExprKind::Name(name) = &args[0].kind {
                if self
                    .lookup_var(name)
                    .map_or(false, |var| var.decl_span.is_none())
                {
                    self.error(
                        args[0].span,
                        format!(
                            "`append` cannot target parameter `{name}`; parameters are immutable"
                        ),
                    );
                }
            }
            (info.ty, info.mutable)
        } else {
            let ty = self.expr(&args[0], &Ty::Unknown);
            self.error(args[0].span, "`append` needs a mutable slice lvalue");
            (ty, false)
        };
        if !mutable && self.errors.len() == before {
            self.error(args[0].span, "`append` needs a mutable slice binding");
        }
        let slice_ty = self.resolved(&slice_ty);
        let elem_ty = match &slice_ty {
            Ty::Growable(item) => Some((**item).clone()),
            Ty::Slice(item) => {
                self.error(
                    args[0].span,
                    format!(
                        "`append` needs a growable slice; `{slice_ty}` is a slice view, declare it `[..]{item}` instead"
                    ),
                );
                None
            }
            Ty::Array(len, item) => {
                self.error(
                    args[0].span,
                    format!(
                        "`append` cannot grow fixed array `[{len}]{item}`; declare a growable `[..]{item}` instead"
                    ),
                );
                None
            }
            Ty::Infer(_) => {
                let item = self.fresh();
                let slice = Ty::Growable(Box::new(item.clone()));
                self.unify_types(&slice_ty, &slice);
                Some(item)
            }
            Ty::Unknown => None,
            other => {
                self.error(
                    args[0].span,
                    format!("`append` needs a slice `[..]T`, found {other}"),
                );
                None
            }
        };
        let value_expected = elem_ty.clone().unwrap_or(Ty::Unknown);
        let value_ty = self.expr(&args[1], &value_expected);
        let value_ty = self.resolved(&value_ty);
        if has_ptr(&value_ty) {
            self.error(args[1].span, "`ptr` cannot be stored in a slice element");
        }
        if let Some(elem_ty) = elem_ty {
            self.mark_aliased(&args[1], &value_ty);
            self.typed_handle_value(&args[1], &elem_ty);
            let (value_stack_taint, value_stack_copy) = self
                .value_regions
                .get(&args[1].span)
                .map_or((false, false), |info| (info.stack_taint, info.stack_copy));
            if value_stack_taint && !value_stack_copy && self.region_value_ty(&value_ty) {
                if let Some(root) = lvalue_root(&args[0]) {
                    let allowed = self.lookup_var(&root).map_or(false, |var| {
                        var.local_owner
                            || var.regions.iter().all(|region| *region == STACK_REGION)
                    });
                    if allowed {
                        if let Some(var) = self.var_mut(&root) {
                            var.stack_taint = true;
                            var.stack_copy = false;
                        }
                    } else {
                        self.error(
                            args[1].span,
                            format!(
                                "`append` cannot store stack data into `{root}` because it may outlive the current stack frame"
                            ),
                        );
                    }
                } else {
                    self.error(
                        args[1].span,
                        "`append` cannot store stack data in a value that may outlive the current stack frame",
                    );
                }
            }
            let (dest_regions, owner_storage) = match &args[0].kind {
                ExprKind::Name(name) => (
                    self.lookup_var(name)
                        .map(|var| vec![var.home])
                        .unwrap_or_default(),
                    None,
                ),
                ExprKind::Field { target: base, .. } => {
                    let root = lvalue_root(&args[0]);
                    let var = root.as_deref().and_then(|root| self.lookup_var(root));
                    (
                        self.possible_places_at(base),
                        var.and_then(|var| var.storage),
                    )
                }
                ExprKind::Index { target: base, .. } => {
                    (self.possible_places_at(base), None)
                }
                _ => (Vec::new(), None),
            };
            if !dest_regions.is_empty() {
                self.ensure_store_outlives_many(
                    &args[1],
                    &value_ty,
                    &dest_regions,
                    owner_storage,
                    "append",
                );
            }
            let value_info = self.value_regions.get(&args[1].span).cloned();
            if let (Some(root), Some(info)) = (lvalue_root(&args[0]), value_info) {
                let mut refs = Vec::new();
                Self::push_regions(&mut refs, &info.owns);
                for region in &info.refs {
                    Self::push_region(&mut refs, *region);
                }
                let mut places = Vec::new();
                for region in info.places.iter().chain(info.stored.iter()) {
                    Self::push_region(&mut places, *region);
                }
                if let Some(var) = self.var_mut(&root) {
                    for region in refs {
                        Self::push_region(&mut var.refs, region);
                    }
                    for region in &places {
                        Self::push_region(&mut var.stored, *region);
                    }
                    match &args[0].kind {
                        ExprKind::Field { name, .. } => {
                            let entry = var.field_places.entry(name.clone()).or_default();
                            for region in &places {
                                Self::push_region(entry, *region);
                            }
                        }
                        ExprKind::Index { .. } | ExprKind::Name(_) => {
                            for region in &places {
                                Self::push_region(&mut var.elem_places, *region);
                            }
                        }
                        _ => {}
                    }
                }
            }
            let value_handle_origin = if self.has_handle(&value_ty) {
                self.expr_handle_origin(&args[1])
            } else {
                None
            };
            let target_origin = self.expr_handle_origin(&args[0]);
            if self.has_handle(&value_ty) {
                self.check_closure_handle_store(
                    target_origin.as_deref(),
                    value_handle_origin.as_deref(),
                    span,
                );
            }
            if self.has_handle(&value_ty) {
                let dest_origins = self.summary_origins_of(&args[0], None);
                self.record_summary_value_store(&dest_origins, &args[1], &value_ty);
            }
        }
        self.set_last_region(fallback);
        Ty::Void
    }

    fn map_expr(&mut self, args: &[Expr], span: Span) -> Ty {
        if !self.check_arity("map", args, 2, span) {
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let result_region = self.current_region();
        let fn_ty = self.expr(&args[0], &Ty::Unknown);
        let fn_ty = self.resolved(&fn_ty);
        let slice_ty = self.expr(&args[1], &Ty::Unknown);
        let slice_ty = self.resolved(&slice_ty);
        let elem_ty = match &slice_ty {
            Ty::Slice(item) | Ty::Growable(item) => Some((**item).clone()),
            Ty::Infer(_) => {
                let item = self.fresh();
                let slice = Ty::Slice(Box::new(item.clone()));
                if self.unify_types(&slice_ty, &slice) {
                    Some(self.resolved(&item))
                } else {
                    None
                }
            }
            Ty::Unknown => None,
            other => {
                self.error(
                    args[1].span,
                    format!("`map` needs a slice, found {other}"),
                );
                None
            }
        };
        let fn_parts = if matches!(self.whnf(&fn_ty), Ty::Infer(_)) {
            let param = self.fresh();
            let ret = self.fresh();
            let expected = Ty::Fn(vec![param.clone()], Box::new(ret.clone()));
            if self.unify_types(&fn_ty, &expected) {
                Some((vec![param], ret))
            } else {
                None
            }
        } else if matches!(self.whnf(&fn_ty), Ty::Unknown) {
            None
        } else {
            let parts = self.callable(&fn_ty);
            if parts.is_none() {
                self.error(
                    args[0].span,
                    format!("`map` needs a function, found {fn_ty}"),
                );
            }
            parts
        };
        let out_ty = if let Some((params, ret)) = fn_parts {
            if params.len() != 1 {
                self.error(
                    args[0].span,
                    format!(
                        "`map` function takes {} arguments, not 1",
                        params.len()
                    ),
                );
            } else if let Some(elem_ty) = &elem_ty {
                if !matches!(elem_ty, Ty::Unknown | Ty::Infer(_)) {
                    if !self.unify_types(&params[0], elem_ty) {
                        let param = self.resolved(&params[0]);
                        self.error(
                            args[0].span,
                            format!(
                                "`map` function takes {param}, found slice of {elem_ty}"
                            ),
                        );
                    }
                } else if matches!(elem_ty, Ty::Infer(_)) {
                    self.unify_types(&params[0], elem_ty);
                }
            }
            let out = self.resolved(&ret);
            if has_ptr(&out) {
                self.error(span, "`ptr` cannot be stored in a slice element");
            }
            out
        } else {
            Ty::Unknown
        };
        if let Some(elem_ty) = &elem_ty {
            if (self.has_handle(elem_ty) || self.has_owning(elem_ty))
                && !matches!(elem_ty, Ty::Unknown | Ty::Infer(_))
            {
                self.mark_aliased(&args[1], &slice_ty);
            }
        }
        self.set_last_region(result_region);
        Ty::Slice(Box::new(out_ty))
    }

    fn check_destination(&mut self, dest: &Expr) -> Option<RegionId> {
        let ExprKind::Name(region) = &dest.kind else {
            self.error(dest.span, "destination must be a region name");
            return None;
        };
        if let Some(id) = self.active_region_id(region) {
            return Some(id);
        }
        if self.declared_regions.contains(region) {
            self.error(dest.span, format!("region `{region}` is not in scope here"));
        } else {
            self.error(dest.span, format!("unknown region `{region}`"));
        }
        None
    }

    fn handle_storage_ty(&self, ty: &Ty) -> bool {
        match self.resolved(ty) {
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) | Ty::Option(_) | Ty::Result(..) => {
                true
            }
            Ty::Named(name, _) => self.types.get(&name).map_or(false, |def| {
                def.owning || matches!(def.shape, TypeShape::Product(_) | TypeShape::Union(_))
            }),
            _ => false,
        }
    }

    fn needs_deep_move(&self, ty: &Ty) -> bool {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Slice(item) | Ty::Growable(item) | Ty::Array(_, item) | Ty::Option(item) => {
                self.handle_storage_ty(item)
            }
            Ty::Result(ok, err) => {
                self.handle_storage_ty(ok) || self.handle_storage_ty(err)
            }
            Ty::Named(name, args) => {
                let Some(def) = self.types.get(name) else {
                    return false;
                };
                let subst = subst_for(&def.params, args);
                match &def.shape {
                    TypeShape::Product(fields) => fields.iter().any(|(_, field)| {
                        self.handle_storage_ty(&substitute(field, &subst))
                    }),
                    TypeShape::Union(variants) => variants.iter().any(|(_, payload)| {
                        payload.as_ref().map_or(false, |payload| {
                            self.handle_storage_ty(&substitute(payload, &subst))
                        })
                    }),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    fn take_source(&mut self, expr: &Expr, form: &str) -> Ty {
        let ExprKind::Name(name) = &expr.kind else {
            self.error(expr.span, format!("`{form}` needs a local binding"));
            return self.expr(expr, &Ty::Unknown);
        };
        let Some((scope_index, var)) = self
            .lookup_var_at(name)
            .map(|(index, var)| (index, var.clone()))
        else {
            if self.values.contains_key(name) {
                self.error(
                    expr.span,
                    format!("`{form}` needs a local binding; `{name}` is not one"),
                );
            } else {
                self.error(expr.span, format!("unknown binding `{name}`"));
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        if self.report {
            let ty = self.resolved(&var.ty);
            self.typed_exprs.insert(expr.span, ty);
        }
        self.note_capture(scope_index, name);
        if !var.alive {
            self.error(expr.span, Self::moved_message(name, &var));
            self.set_last_regions(&var.regions);
            return var.ty;
        }
        if self.outside_loop(scope_index) {
            self.error(
                expr.span,
                format!("`{form}` cannot move `{name}` inside a loop; it is declared outside the loop"),
            );
        }
        if !var.consume && !var.creator {
            self.error(
                expr.span,
                format!("`{form}` needs creator rights; `{name}` is not uniquely owned"),
            );
        } else if !var.unique {
            if var.self_ref {
                self.error(
                    expr.span,
                    format!(
                        "`{form}` needs a unique handle; `{name}` is aliased by a self-referential cycle"
                    ),
                );
            } else {
                self.error(
                    expr.span,
                    format!("`{form}` needs a unique handle; `{name}` is aliased"),
                );
            }
        }
        if let Some(var) = self.var_mut(name) {
            var.alive = false;
            var.dead = true;
        }
        self.set_last_regions(&var.regions);
        var.ty
    }

    fn var_points_into_storage(&self, var: &Var, storage: RegionId) -> bool {
        var.regions
            .iter()
            .any(|region| self.is_ancestor(storage, *region))
            || var
                .places
                .iter()
                .chain(var.elem_places.iter())
                .any(|region| self.is_ancestor(storage, *region))
    }

    fn var_stores_into_storage(&self, var: &Var, storage: RegionId) -> bool {
        var.refs
            .iter()
            .chain(var.stored.iter())
            .any(|region| self.is_ancestor(storage, *region))
            || var
                .field_places
                .values()
                .flatten()
                .any(|region| self.is_ancestor(storage, *region))
            || var
                .storage
                .map_or(false, |nested| nested != storage && self.is_ancestor(storage, nested))
    }

    fn invalidate_storage(
        &mut self,
        storage: RegionId,
        owner: Option<&str>,
        span: Span,
        reject_escaped: bool,
    ) {
        let mut direct = Vec::new();
        let mut escaped = Vec::new();
        for (scope_index, scope) in self.scopes.iter().enumerate() {
            for (name, var) in scope {
                if owner == Some(name.as_str()) {
                    continue;
                }
                if self.var_points_into_storage(var, storage) {
                    direct.push((scope_index, name.clone()));
                } else if self.var_stores_into_storage(var, storage) {
                    if reject_escaped {
                        escaped.push(name.clone());
                    } else {
                        direct.push((scope_index, name.clone()));
                    }
                }
            }
        }
        if let Some(owner) = owner {
            if let Some(escaped) = escaped.first() {
                self.error(
                    span,
                    format!(
                        "cannot invalidate `{owner}` while a handle into its storage is stored in `{escaped}`"
                    ),
                );
                return;
            }
        }
        for (scope_index, name) in direct {
            if let Some(var) = self
                .scopes
                .get_mut(scope_index)
                .and_then(|scope| scope.get_mut(&name))
            {
                var.alive = false;
                var.dead = true;
                var.invalidated = true;
            }
        }
    }

    fn invalidate_source(&mut self, expr: &Expr) -> Ty {
        if matches!(expr.kind, ExprKind::Field { .. } | ExprKind::Index { .. }) {
            if let Some(root) = lvalue_root(expr) {
                if let Some(var) = self.lookup_var(&root).cloned() {
                    if !var.alive {
                        self.error(expr.span, Self::moved_message(&root, &var));
                        self.set_last_regions(&var.regions);
                        return Ty::Unknown;
                    }
                    if !var.consume && !var.creator {
                        self.error(
                            expr.span,
                            format!(
                                "`invalidate` needs creator rights; `{root}` is not uniquely owned"
                            ),
                        );
                    }
                    let (ty, _) = self.lvalue(expr);
                    self.set_last_regions(&var.regions);
                    return self.resolved(&ty);
                } else if self.values.contains_key(&root) {
                    self.error(
                        expr.span,
                        format!("`invalidate` needs a local binding; `{root}` is not one"),
                    );
                    self.set_last_region(self.current_region());
                    return Ty::Unknown;
                }
            }
            return self.expr(expr, &Ty::Unknown);
        }
        self.take_source(expr, "invalidate")
    }

    fn invalidate_expr(&mut self, args: &[Expr], span: Span) -> Ty {
        if !self.check_arity("invalidate", args, 1, span) {
            self.set_last_region(self.current_region());
            return Ty::Void;
        }
        if let Some(ty) = self.top_level_array_ty(&args[0]) {
            self.error(
                span,
                format!("`invalidate` is not supported for fixed array type {ty}"),
            );
            self.set_last_region(self.current_region());
            return Ty::Void;
        }
        let before = self.errors.len();
        let owner = match &args[0].kind {
            ExprKind::Name(name) => self
                .lookup_var(name)
                .and_then(|var| var.storage.map(|storage| (name.clone(), storage))),
            _ => None,
        };
        let ty = self.invalidate_source(&args[0]);
        let origins = self.summary_origins_of(&args[0], None);
        self.record_summary_invalidate(&origins);
        if self.errors.len() == before {
            if let Some((name, storage)) = owner {
                self.invalidate_storage(storage, Some(&name), span, true);
            }
        }
        if !matches!(ty, Ty::Unknown | Ty::Void) && !self.owns(&ty) && !self.has_handle(&ty) {
            self.error(
                span,
                format!("`invalidate` needs a handle-bearing value, found {ty}"),
            );
        }
        self.set_last_region(self.current_region());
        Ty::Void
    }

    fn escape_expr(&mut self, args: &[Expr], span: Span) -> Ty {
        if !self.check_arity("escape", args, 1, span) {
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let Some(frame_index) = self.subregions.iter().rposition(|frame| !frame.escaped) else {
            if self.subregions.iter().any(|frame| frame.escaped) {
                self.error(span, "a subregion can escape only once");
            } else {
                self.error(span, "`escape` is only legal inside a subregion");
            }
            let ty = self.expr(&args[0], &Ty::Unknown);
            self.set_last_region(self.current_region());
            return ty;
        };
        let frame = self.subregions[frame_index].clone();
        if self.current_region() != frame.id {
            self.error(span, "`escape` is only legal directly inside a subregion");
            let ty = self.expr(&args[0], &Ty::Unknown);
            self.set_last_region(self.current_region());
            return ty;
        }
        if let Some(ty) = self.top_level_array_ty(&args[0]) {
            self.error(
                span,
                format!("`escape` is not supported for fixed array type {ty}"),
            );
            self.set_last_region(self.current_region());
            return ty;
        }
        let source = match &args[0].kind {
            ExprKind::Name(name) => self.lookup_var(name).cloned(),
            _ => None,
        };
        let ty = self.take_source(&args[0], "escape");
        if !matches!(ty, Ty::Unknown | Ty::Void) && !self.has_handle(&ty) {
            self.error(
                span,
                format!("`escape` needs a handle-bearing or owning value, found {ty}"),
            );
        } else if let Some(var) = source {
            if var.alive && var.regions.iter().any(|region| *region != frame.id) {
                self.error(
                    args[0].span,
                    "cannot escape a value that was not created in this subregion",
                );
            } else if var.refs.iter().any(|ref_region| {
                self.is_ancestor(frame.id, *ref_region)
                    && !var
                        .storage
                        .map_or(false, |storage| self.is_ancestor(storage, *ref_region))
            }) {
                let label = self.region_label(frame.id);
                self.error(
                    args[0].span,
                    format!("cannot escape a value with handles into subregion `{label}`"),
                );
            }
        }
        self.subregions[frame_index].escaped = true;
        if let Some(position) = self.region_stack.iter().rposition(|id| *id == frame.id) {
            self.region_stack.remove(position);
        }
        self.region_names.retain(|(_, id)| *id != frame.id);
        self.set_last_region(frame.parent);
        ty
    }

    fn builtin_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
        expected: &Ty,
    ) -> Option<Ty> {
        match name {
            "print" | "println" => Some(self.print_call(name, args, span)),
            "format" => Some(self.format_call(args, span)),
            "abs" | "min" | "max" | "clamp" | "mod" => {
                Some(self.numeric_builtin_call(name, args, span, expected))
            }
            "len" => Some(self.len_call(args, span)),
            "table-entries" => Some(self.table_entries_call(args, span)),
            "+" | "-" | "*" | "/" | "%" => Some(self.arith_call(name, args, span)),
            "<" | "<=" | ">" | ">=" => Some(self.compare_call(name, args, span)),
            "=" | "not=" => Some(self.equality_call(name, args, span)),
            "and" | "or" => Some(self.bool_call(name, args, span)),
            "not" => Some(self.not_call(args, span)),
            _ => None,
        }
    }

    fn print_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        self.check_format_call(name, args, span);
        self.set_last_region(self.current_region());
        Ty::Void
    }

    fn format_call(&mut self, args: &[Expr], span: Span) -> Ty {
        self.check_format_call("format", args, span);
        self.set_last_region(self.current_region());
        Ty::Slice(Box::new(Ty::Int(Int::U8)))
    }

    fn check_format_call(&mut self, name: &str, args: &[Expr], span: Span) {
        if args.is_empty() {
            self.error(span, format!("`{name}` takes at least 1 argument"));
            return;
        }
        if let ExprKind::Str(template) = &args[0].kind {
            let template = template.clone();
            self.expr(&args[0], &Ty::Unknown);
            let placeholders = match parse_template(&template) {
                Ok(parts) => Some(
                    parts
                        .iter()
                        .filter(|part| matches!(part, TemplatePart::Placeholder))
                        .count(),
                ),
                Err(message) => {
                    self.error(args[0].span, message);
                    None
                }
            };
            if let Some(count) = placeholders {
                let runtime = args.len() - 1;
                if count != runtime {
                    self.error(
                        span,
                        format!(
                            "format template has {count} placeholder(s), but {runtime} argument(s) were given"
                        ),
                    );
                }
            }
            for arg in &args[1..] {
                self.check_format_arg(arg);
            }
        } else if args.len() > 1 {
            self.error(
                span,
                "format template must be a string literal when multiple arguments are given",
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
        } else {
            self.check_format_arg(&args[0]);
        }
    }

    fn check_format_arg(&mut self, arg: &Expr) {
        let ty = self.expr(arg, &Ty::Unknown);
        let ty = self.resolved(&ty);
        if matches!(ty, Ty::Unknown) || self.format_value_ok(&ty) {
            return;
        }
        self.error(
            arg.span,
            format!(
                "cannot format value of type {ty}; expected a byte slice, integer, float, or bool"
            ),
        );
    }

    fn format_value_ok(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Bool | Ty::Int(_) | Ty::IntLit | Ty::Float(_) => true,
            Ty::Slice(inner) | Ty::Growable(inner) | Ty::Array(_, inner) => {
                matches!(self.resolved(inner), Ty::Int(Int::U8))
            }
            _ => false,
        }
    }

    fn numeric_builtin_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
        expected: &Ty,
    ) -> Ty {
        let arity = match name {
            "abs" => 1,
            "min" | "max" | "mod" => 2,
            "clamp" => 3,
            _ => 0,
        };
        if !self.check_arity(name, args, arity, span) {
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let mut resolved_args = Vec::with_capacity(args.len());
        for arg in args {
            let ty = self.expr(arg, &Ty::Unknown);
            resolved_args.push(self.resolved(&ty));
        }
        let mut seed: Option<Ty> = None;
        let mut invalid = false;
        let mut unknown = false;
        for (arg, ty) in args.iter().zip(resolved_args.iter()) {
            let int_literal = matches!(ty, Ty::IntLit);
            let float_literal =
                matches!(arg.kind, ExprKind::Float(_)) && matches!(ty, Ty::Float(_));
            if int_literal || float_literal {
                continue;
            }
            match ty {
                Ty::Unknown => unknown = true,
                Ty::Param(_) | Ty::Generic(_) | Ty::Infer(_) => {
                    self.error(
                        arg.span,
                        format!(
                            "`{name}` needs concrete numeric types, found {ty}; add an annotation"
                        ),
                    );
                    invalid = true;
                }
                Ty::Int(_) | Ty::Float(_) => {
                    if let Some(existing) = &seed {
                        if existing != ty {
                            self.error(
                                span,
                                format!(
                                    "`{name}` needs matching numeric types, found {existing} and {ty}"
                                ),
                            );
                            invalid = true;
                        }
                    } else {
                        seed = Some(ty.clone());
                    }
                }
                _ => {
                    self.error(
                        arg.span,
                        format!("`{name}` needs numeric arguments, found {ty}"),
                    );
                    invalid = true;
                }
            }
        }
        if let Some(existing) = &seed {
            if !matches!(existing, Ty::Float(_)) {
                for (arg, ty) in args.iter().zip(resolved_args.iter()) {
                    if matches!(arg.kind, ExprKind::Float(_)) && matches!(ty, Ty::Float(_)) {
                        self.error(
                            span,
                            format!(
                                "`{name}` needs matching numeric types, found {existing} and {ty}"
                            ),
                        );
                        invalid = true;
                        break;
                    }
                }
            }
        }
        let expected_ty = self.resolved(expected);
        let result = if let Some(seed_ty) = seed {
            seed_ty
        } else if invalid || unknown {
            Ty::Unknown
        } else {
            let has_float = args.iter().zip(resolved_args.iter()).any(|(arg, ty)| {
                matches!(arg.kind, ExprKind::Float(_)) && matches!(ty, Ty::Float(_))
            });
            match &expected_ty {
                Ty::Int(_) if !has_float => expected_ty.clone(),
                Ty::Float(_) => expected_ty.clone(),
                _ if has_float => Ty::Float(Float::F64),
                _ => Ty::IntLit,
            }
        };
        let resolved_result = self.resolved(&result);
        if !invalid {
            if name == "abs"
                && matches!(
                    resolved_result,
                    Ty::Int(Int::U8 | Int::U16 | Int::U32 | Int::U64)
                )
            {
                self.error(
                    span,
                    format!("`abs` needs a signed integer or float, found {resolved_result}"),
                );
            }
            if name == "mod" && matches!(resolved_result, Ty::Float(_)) {
                self.error(
                    span,
                    format!("`mod` needs integer types, found {resolved_result}"),
                );
            }
        }
        self.set_last_region(self.current_region());
        result
    }

    fn check_arity(&mut self, name: &str, args: &[Expr], count: usize, span: Span) -> bool {
        if args.len() == count {
            return true;
        }
        let noun = if count == 1 { "argument" } else { "arguments" };
        self.error(
            span,
            format!("`{name}` takes {count} {noun}, not {}", args.len()),
        );
        for arg in args {
            self.expr(arg, &Ty::Unknown);
        }
        false
    }

    fn len_call(&mut self, args: &[Expr], span: Span) -> Ty {
        if self.check_arity("len", args, 1, span) {
            let ty = self.expr(&args[0], &Ty::Unknown);
            let ty = self.resolved(&ty);
            if self.table_types(&ty).is_some() {
                self.set_last_region(self.current_region());
                return Ty::Int(Int::U64);
            }
            match &ty {
                Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) | Ty::Unknown => {}
                Ty::Param(_) => {
                    self.error(
                        span,
                        format!("`len` needs a slice, found {ty}; annotate it as a slice type"),
                    );
                }
                Ty::Infer(_) => {
                    let slice = Ty::Slice(Box::new(self.fresh()));
                    self.unify_types(&ty, &slice);
                }
                _ => self.error(span, format!("`len` needs a slice, found {ty}")),
            }
        }
        self.set_last_region(self.current_region());
        Ty::Int(Int::U64)
    }

    fn table_entries_call(&mut self, args: &[Expr], span: Span) -> Ty {
        if !self.check_arity("table-entries", args, 1, span) {
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let table_ty = self.expr(&args[0], &Ty::Unknown);
        let table_ty = self.resolved(&table_ty);
        if let Some((key_ty, val_ty)) = self.table_types(&table_ty) {
            self.mark_aliased(&args[0], &table_ty);
            self.set_last_region(self.current_region());
            let entry = Ty::Named("table-entry".to_string(), vec![key_ty, val_ty]);
            return Ty::Slice(Box::new(entry));
        }
        if !matches!(table_ty, Ty::Unknown) {
            self.error(
                span,
                format!("`table-entries` needs a table, found {table_ty}"),
            );
        }
        self.set_last_region(self.current_region());
        Ty::Unknown
    }

    fn arith_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.len() < 2 {
            self.error(
                span,
                format!("`{name}` takes at least 2 arguments, not {}", args.len()),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let mut result = self.expr(&args[0], &Ty::Unknown);
        for arg in &args[1..] {
            let right = self.expr(arg, &Ty::Unknown);
            result = self.numeric_result(name, &result, &right, span);
        }
        self.set_last_region(self.current_region());
        result
    }

    fn numeric_unify(&mut self, left: &Ty, right: &Ty) -> (Ty, Ty) {
        let left = self.resolved(left);
        let right = self.resolved(right);
        if !matches!(left, Ty::Infer(_)) && !matches!(right, Ty::Infer(_)) {
            return (left, right);
        }
        let mark = self.infer.checkpoint();
        if !self.unify_types(&left, &right) {
            self.infer.rollback(mark);
            return (left, right);
        }
        let mut left_now = self.resolved(&left);
        let mut right_now = self.resolved(&right);
        let numeric = |ty: &Ty| {
            matches!(
                ty,
                Ty::Int(_) | Ty::IntLit | Ty::Float(_) | Ty::Infer(_) | Ty::Unknown | Ty::Param(_)
            )
        };
        if !numeric(&left_now) || !numeric(&right_now) {
            self.infer.rollback(mark);
            return (self.resolved(&left), self.resolved(&right));
        }
        if matches!(left_now, Ty::Infer(_)) {
            self.unify_types(&left_now, &Ty::IntLit);
            left_now = self.resolved(&left_now);
            right_now = left_now.clone();
        }
        (left_now, right_now)
    }

    fn numeric_result(&mut self, name: &str, left: &Ty, right: &Ty, span: Span) -> Ty {
        let (left, right) = self.numeric_unify(left, right);
        use Ty::*;
        match (&left, &right) {
            (Unknown, _) | (_, Unknown) => Unknown,
            (Param(_), _) | (_, Param(_)) => {
                self.error(
                    span,
                    format!(
                        "`{name}` needs concrete numeric types, found {left} and {right}; add an annotation"
                    ),
                );
                Unknown
            }
            (IntLit, IntLit) => IntLit,
            (IntLit, Int(int)) | (Int(int), IntLit) => Int(*int),
            (Int(a), Int(b)) if a == b => Int(*a),
            (Float(a), Float(b)) if a == b => Float(*a),
            (IntLit, Float(float)) | (Float(float), IntLit) => Float(*float),
            _ => {
                self.error(
                    span,
                    format!("`{name}` needs matching numeric types, found {left} and {right}"),
                );
                Unknown
            }
        }
    }

    fn widen_int(&self, a: Int, b: Int) -> Option<Int> {
        if a == b {
            return Some(a);
        }
        if a.bits() > b.bits() {
            Some(a)
        } else if b.bits() > a.bits() {
            Some(b)
        } else {
            None
        }
    }

    fn comparison_numeric(&mut self, name: &str, left: &Ty, right: &Ty, span: Span) -> Ty {
        let (left, right) = self.numeric_unify(left, right);
        use Ty::*;
        match (&left, &right) {
            (Unknown, _) => right.clone(),
            (_, Unknown) => left.clone(),
            (Param(_), _) | (_, Param(_)) => {
                self.error(
                    span,
                    format!(
                        "`{name}` needs concrete numeric types, found {left} and {right}; add an annotation"
                    ),
                );
                Unknown
            }
            (IntLit, IntLit) => IntLit,
            (IntLit, Int(int)) | (Int(int), IntLit) => Int(*int),
            (Int(a), Int(b)) => {
                if let Some(wider) = self.widen_int(*a, *b) {
                    Int(wider)
                } else {
                    self.error(
                        span,
                        format!(
                            "`{name}` needs integer types of comparable width, found {left} and {right}"
                        ),
                    );
                    Unknown
                }
            }
            (Float(a), Float(b)) if a == b => Float(*a),
            (IntLit, Float(float)) | (Float(float), IntLit) => Float(*float),
            _ => {
                self.error(
                    span,
                    format!("`{name}` needs matching numeric types, found {left} and {right}"),
                );
                Unknown
            }
        }
    }

    fn comparable_types(&mut self, name: &str, left: &Ty, right: &Ty, span: Span) -> Ty {
        use Ty::*;
        let mut left = self.resolved(left);
        let mut right = self.resolved(right);
        if matches!(left, Infer(_)) || matches!(right, Infer(_)) {
            if self.unify_types(&left, &right) {
                left = self.resolved(&left);
                right = self.resolved(&right);
            }
        }
        let numeric = |ty: &Ty| matches!(ty, Int(_) | IntLit | Float(_));
        if numeric(&left) || numeric(&right) {
            return self.comparison_numeric(name, &left, &right, span);
        }
        if matches!(left, Unknown) {
            return right;
        }
        if matches!(right, Unknown) {
            return Unknown;
        }
        if matches!(left, Param(_)) || matches!(right, Param(_)) {
            self.error(
                span,
                format!(
                    "`{name}` needs concrete matching types, found {left} and {right}; add an annotation"
                ),
            );
            return Unknown;
        }
        if self.compatible(&left, &right) {
            return left;
        }
        self.error(
            span,
            format!("`{name}` needs matching types, found {left} and {right}"),
        );
        Unknown
    }

    fn compare_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.len() < 2 {
            self.error(
                span,
                format!("`{name}` takes at least 2 arguments, not {}", args.len()),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Bool;
        }
        let mut result = self.expr(&args[0], &Ty::Unknown);
        for arg in &args[1..] {
            let right = self.expr(arg, &Ty::Unknown);
            result = self.comparison_numeric(name, &result, &right, span);
        }
        self.set_last_region(self.current_region());
        Ty::Bool
    }

    fn equality_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.len() < 2 {
            self.error(
                span,
                format!("`{name}` takes at least 2 arguments, not {}", args.len()),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Bool;
        }
        let mut left = self.expr(&args[0], &Ty::Unknown);
        let mut left_resolved = self.resolved(&left);
        for arg in &args[1..] {
            let expected = if matches!(
                left_resolved,
                Ty::Int(_) | Ty::IntLit | Ty::Float(_) | Ty::Unknown
            ) {
                Ty::Unknown
            } else {
                left_resolved.clone()
            };
            let right = self.expr(arg, &expected);
            left = self.comparable_types(name, &left, &right, span);
            left_resolved = self.resolved(&left);
        }
        self.set_last_region(self.current_region());
        Ty::Bool
    }

    fn bool_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.len() < 2 {
            self.error(
                span,
                format!("`{name}` takes at least 2 arguments, not {}", args.len()),
            );
            for arg in args {
                self.expr(arg, &Ty::Bool);
            }
            self.set_last_region(self.current_region());
            return Ty::Bool;
        }
        for arg in args {
            self.expr(arg, &Ty::Bool);
        }
        self.set_last_region(self.current_region());
        Ty::Bool
    }

    fn not_call(&mut self, args: &[Expr], span: Span) -> Ty {
        if self.check_arity("not", args, 1, span) {
            self.expr(&args[0], &Ty::Bool);
        }
        self.set_last_region(self.current_region());
        Ty::Bool
    }

    fn expr_as_type(&mut self, expr: &Expr, params: &[String]) -> Ty {
        match &expr.kind {
            ExprKind::Type(te) => self.resolve_type(te, params),
            ExprKind::Call { callee, args } => {
                let Some(path) = expr_path(callee) else {
                    self.error(expr.span, "expected a type");
                    return Ty::Unknown;
                };
                let name = path.join(".");
                let mut tys = Vec::new();
                for arg in args {
                    tys.push(self.expr_as_type(arg, params));
                }
                self.resolve_apply(&name, tys, expr.span, params)
            }
            ExprKind::Name(_) | ExprKind::Field { .. } => {
                let Some(path) = expr_path(expr) else {
                    self.error(expr.span, "expected a type");
                    return Ty::Unknown;
                };
                self.resolve_named_type(&path.join("."), expr.span, params)
            }
            _ => {
                self.error(expr.span, "expected a type");
                Ty::Unknown
            }
        }
    }

    fn ffi_intrinsic(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        let bytes = Ty::Slice(Box::new(Ty::Int(Int::U8)));
        if !self.ffi_modules.contains(&self.current_module) {
            self.error(
                span,
                format!(
                    "`{name}` is only allowed in a module that declares extern functions"
                ),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return if name == "cstr" { Ty::Ptr } else { bytes };
        }
        match name {
            "cstr" => {
                if self.check_arity("cstr", args, 1, span) {
                    self.expr(&args[0], &bytes);
                }
                self.set_last_region(self.current_region());
                Ty::Ptr
            }
            "ffi-copy" => {
                if self.check_arity("ffi-copy", args, 2, span) {
                    self.expr(&args[0], &Ty::Ptr);
                    self.expr(&args[1], &Ty::Int(Int::U64));
                }
                self.set_last_region(self.current_region());
                bytes
            }
            _ => unreachable!(),
        }
    }

    fn extern_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        let Some(def) = self.externs.get(name).cloned() else {
            self.error(span, format!("unknown extern `{name}`"));
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        if args.len() != def.params.len() {
            self.error(
                span,
                format!(
                    "extern `{}` takes {} arguments, not {}",
                    def.symbol,
                    def.params.len(),
                    args.len()
                ),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return def.ret;
        }
        for (arg, param) in args.iter().zip(&def.params) {
            self.expr(arg, param);
        }
        self.set_last_region(self.current_region());
        def.ret
    }

    fn call(&mut self, callee: &Expr, args: &[Expr], expected: &Ty, span: Span) -> Ty {
        if let ExprKind::Type(te) = &callee.kind {
            let params = self.type_params.clone();
            let ty = self.resolve_type(te, &params);
            return self.array_constructor(&ty, args, span);
        }
        if let ExprKind::Name(name) = &callee.kind {
            if name == "cstr" || name == "ffi-copy" {
                return self.ffi_intrinsic(name, args, span);
            }
            if self.externs.contains_key(name) {
                return self.extern_call(name, args, span);
            }
            if let Some(ty) = self.special_form(name, args, span) {
                return ty;
            }
            if let Some(ty) = self.builtin_call(name, args, span, expected) {
                return ty;
            }
            if self.lookup_var(name).is_some() {
                let ty = self.name_expr(name, callee.span);
                if self.report {
                    let ty = self.resolved(&ty);
                    self.typed_exprs.insert(callee.span, ty);
                }
                return self.call_value(&ty, args, span);
            }
            if let Some(def) = self.values.get(name).cloned() {
                if let Some(sig) = def.sig {
                    return self.call_sig(name, &sig, args, span);
                }
                let ty = self.instantiate(&def.ty);
                if self.report {
                    let ty = self.resolved(&ty);
                    self.typed_exprs.insert(callee.span, ty.clone());
                }
                return self.call_value(&ty, args, span);
            }
            if self.types.contains_key(name) {
                return self.construct(name, args, span);
            }
            if builtin_type_name(name) {
                self.error(span, format!("`{name}` is a type, not a function"));
                self.set_last_region(self.current_region());
                return Ty::Unknown;
            }
            self.error(span, format!("unknown function `{name}`"));
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        if let Some(path) = expr_path(callee) {
            if path.len() > 1 && self.modules.contains_key(&path[0]) {
                self.error(
                    span,
                    format!(
                        "cannot resolve `{}`: module loading is not implemented",
                        path.join(".")
                    ),
                );
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(self.current_region());
                return Ty::Unknown;
            }
        }
        let callee_ty = self.expr(callee, &Ty::Unknown);
        self.call_value(&callee_ty, args, span)
    }

    fn array_constructor(&mut self, ty: &Ty, args: &[Expr], span: Span) -> Ty {
        self.set_last_region(self.current_region());
        match ty {
            Ty::Array(len, elem) => {
                let array_ty = Ty::Array(*len, elem.clone());
                if args.is_empty() {
                    return array_ty;
                }
                if args.len() != 1 {
                    self.error(
                        span,
                        format!(
                            "fixed array constructor `{ty}` takes at most one value list, not {} values",
                            args.len()
                        ),
                    );
                    for arg in args {
                        self.expr(arg, &Ty::Unknown);
                    }
                    return array_ty;
                }
                if matches!(args[0].kind, ExprKind::List(_)) {
                    self.expr(&args[0], &array_ty);
                } else {
                    self.error(
                        args[0].span,
                        format!("fixed array constructor `{ty}` needs a list of {len} elements"),
                    );
                    self.expr(&args[0], &Ty::Unknown);
                }
                array_ty
            }
            Ty::Slice(elem) => {
                if args.len() != 1 {
                    self.error(
                        span,
                        format!(
                            "slice array constructor `{ty}` needs one value list, not {} values",
                            args.len()
                        ),
                    );
                    for arg in args {
                        self.expr(arg, &Ty::Unknown);
                    }
                    return Ty::Unknown;
                }
                let ExprKind::List(values) = &args[0].kind else {
                    self.error(
                        args[0].span,
                        format!("slice array constructor `{ty}` needs a value list"),
                    );
                    self.expr(&args[0], &Ty::Unknown);
                    return Ty::Unknown;
                };
                let array_ty = Ty::Array(values.len() as u64, elem.clone());
                self.expr(&args[0], &array_ty);
                array_ty
            }
            Ty::Growable(_) => {
                self.error(
                    span,
                    "`[..]T` values can only be created with `new`",
                );
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                Ty::Unknown
            }
            _ => {
                self.error(span, format!("`{ty}` cannot be constructed as a fixed array"));
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(self.current_region());
                ty.clone()
            }
        }
    }

    fn satisfy_requirements(&mut self, callee: &str, sig: &FnSig, span: Span) {
        for required in &sig.required_regions {
            if self.active_region_id(required).is_some() {
                continue;
            }
            let propagates =
                matches!(self.current_fn.as_deref(), Some(function) if function != "main");
            if propagates {
                self.fn_requirements.insert(required.clone());
                self.ensure_required_region(required);
            } else {
                self.error(
                    span,
                    format!(
                        "`{callee}` requires region `{required}`; open it with `region {required}` or `using {required}`"
                    ),
                );
            }
        }
    }

    fn argument_own_regions(&self, expr: &Expr) -> Vec<RegionId> {
        let mut out = Vec::new();
        if let Some(info) = self.value_regions.get(&expr.span) {
            Self::push_regions(&mut out, &info.owns);
        }
        if out.is_empty() {
            if let Some(root) = lvalue_root(expr) {
                if let Some(var) = self.lookup_var(&root) {
                    Self::push_regions(&mut out, &var.regions);
                }
            }
        }
        out
    }

    fn call_result_regions(
        &mut self,
        sig: &FnSig,
        args: &[Expr],
        caller_region: RegionId,
    ) -> Vec<RegionId> {
        if matches!(sig.ret_region, ReturnRegion::Stack) {
            return vec![self.stack_region()];
        }
        if !sig.summary.returns.is_empty() {
            let mut regions = Vec::new();
            for origin in &sig.summary.returns {
                for region in self.summary_origin_regions(*origin, args) {
                    Self::push_region(&mut regions, region);
                }
            }
            if !regions.is_empty() {
                return regions;
            }
        }
        vec![self.return_region_id(&sig.ret_region, caller_region)]
    }

    fn return_region_id(&mut self, region: &ReturnRegion, caller_region: RegionId) -> RegionId {
        match region {
            ReturnRegion::Main => MAIN_REGION,
            ReturnRegion::Caller => caller_region,
            ReturnRegion::Stack => self.stack_region(),
            ReturnRegion::Required(name) => self
                .active_region_id(name)
                .unwrap_or_else(|| self.ensure_required_region(name)),
        }
    }

    fn call_sig(&mut self, name: &str, sig: &FnSig, args: &[Expr], span: Span) -> Ty {
        let caller_region = self.current_region();
        if args.len() != sig.params.len() {
            self.error(
                span,
                format!(
                    "`{name}` takes {} arguments, not {}",
                    sig.params.len(),
                    args.len()
                ),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            let subst: HashMap<String, Ty> = sig
                .type_params
                .iter()
                .map(|name| (name.clone(), Ty::Unknown))
                .collect();
            let mut generics = HashMap::new();
            let ret = substitute(&sig.ret, &subst);
            let ret = self.instantiate_generic(&ret, &mut generics);
            let region = self.return_region_id(&sig.ret_region, caller_region);
            self.set_last_region(region);
            return self.resolved(&ret);
        }
        self.satisfy_requirements(name, sig, span);
        let mut subst = HashMap::new();
        let type_params = self.type_params.clone();
        for (param, arg) in sig.params.iter().zip(args) {
            if let ParamTy::Type(type_name) = param {
                let ty = self.expr_as_type(arg, &type_params);
                subst.insert(type_name.clone(), ty);
            }
        }
        let mut generics = HashMap::new();
        let mut value_params = Vec::new();
        let mut arg_tys: Vec<Option<Ty>> = vec![None; args.len()];
        for index in 0..args.len() {
            let param = &sig.params[index];
            let arg = &args[index];
            if let ParamTy::Value(ty) = param {
                let substituted = substitute(ty, &subst);
                let expected = self.instantiate_generic(&substituted, &mut generics);
                let actual = self.expr(arg, &expected);
                if has_ptr(&self.resolved(&actual)) {
                    self.error(
                        arg.span,
                        "`ptr` can only be passed to extern functions",
                    );
                }
                self.typed_handle_value(arg, &expected);
                let resolved_expected = self.resolved(&expected);
                arg_tys[index] = Some(resolved_expected);
                value_params.push(expected);
            }
            if sig.consumes.get(index).copied().unwrap_or(false) {
                self.consume_arg(arg);
            }
        }
        self.apply_summary_call(&sig.summary, args);
        self.apply_summary_stores(name, sig, args, &arg_tys, span);
        let result_regions = self.call_result_regions(sig, args, caller_region);
        self.set_last_regions(&result_regions);
        let ret = substitute(&sig.ret, &subst);
        let ret = self.instantiate_generic(&ret, &mut generics);
        let ret = self.resolved(&ret);
        if self.report {
            let info = CallInfo {
                callee: Ty::Fn(value_params.clone(), Box::new(ret.clone())),
                params: value_params.iter().map(|ty| self.resolved(ty)).collect(),
                ret: ret.clone(),
                type_args: subst
                    .iter()
                    .map(|(name, ty)| (name.clone(), self.resolved(ty)))
                    .collect(),
                generic_args: generics
                    .iter()
                    .map(|(id, ty)| (*id, self.resolved(ty)))
                    .collect(),
            };
            self.typed_calls.insert(span, info);
        }
        ret
    }

    fn consume_arg(&mut self, arg: &Expr) {
        match &arg.kind {
            ExprKind::Name(name) => {
                let Some((index, var)) = self
                    .lookup_var_at(name)
                    .map(|(index, var)| (index, var.clone()))
                else {
                    if self.values.contains_key(name) || self.modules.contains_key(name) {
                        self.error(
                            arg.span,
                            format!("`consume` needs a local binding; `{name}` is not one"),
                        );
                    }
                    return;
                };
                if !var.alive {
                    return;
                }
                if self.outside_loop(index) {
                    self.error(
                        arg.span,
                        format!("`consume` cannot move `{name}` inside a loop; it is declared outside the loop"),
                    );
                }
                self.note_capture(index, name);
                if !var.unique {
                    self.error(arg.span, format!("cannot consume aliased binding `{name}`"));
                }
                if let Some(var) = self.var_mut(name) {
                    var.alive = false;
                    var.dead = true;
                }
                if let Some(storage) = var.storage {
                    self.invalidate_storage(storage, Some(name), arg.span, false);
                }
            }
            ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Slice { .. } => {
                let Some(root) = lvalue_root(arg) else {
                    return;
                };
                match self.lookup_var(&root) {
                    Some(var) if var.alive => self.error(
                        arg.span,
                        "`consume` needs a whole local binding; cannot consume a field or element",
                    ),
                    Some(_) => {}
                    None if self.values.contains_key(&root) || self.modules.contains_key(&root) => {
                        self.error(
                            arg.span,
                            format!("`consume` needs a local binding; `{root}` is not one"),
                        );
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }

    fn callable(&self, ty: &Ty) -> Option<(Vec<Ty>, Ty)> {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Closure(params, ret) | Ty::Fn(params, ret) => {
                Some((params.clone(), (**ret).clone()))
            }
            _ => match self.fn_ty(&ty) {
                Some(Ty::Fn(params, ret)) => Some((params, *ret)),
                _ => None,
            },
        }
    }

    fn call_value(&mut self, callee_ty: &Ty, args: &[Expr], span: Span) -> Ty {
        let caller_region = self.current_region();
        let callee_ty = self.resolved(callee_ty);
        if let Some((params, ret)) = self.callable(&callee_ty) {
            if args.len() != params.len() {
                self.error(
                    span,
                    format!(
                        "function takes {} arguments, not {}",
                        params.len(),
                        args.len()
                    ),
                );
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(caller_region);
                return ret;
            }
            for (param, arg) in params.iter().zip(args) {
                let actual = self.expr(arg, param);
                if has_ptr(&self.resolved(&actual)) {
                    self.error(
                        arg.span,
                        "`ptr` can only be passed to extern functions",
                    );
                }
            }
            self.set_last_region(caller_region);
            let ret = self.resolved(&ret);
            if self.report {
                self.typed_calls.insert(
                    span,
                    CallInfo {
                        callee: self.resolved(&callee_ty),
                        params: params.iter().map(|param| self.resolved(param)).collect(),
                        ret: ret.clone(),
                        type_args: Vec::new(),
                        generic_args: Vec::new(),
                    },
                );
            }
            return ret;
        }
        match &callee_ty {
            Ty::Infer(_) => {
                let mut params = Vec::new();
                for arg in args {
                    params.push(self.expr(arg, &Ty::Unknown));
                }
                let ret = self.fresh();
                let fn_ty = Ty::Fn(params.clone(), Box::new(ret.clone()));
                self.unify_types(&callee_ty, &fn_ty);
                self.set_last_region(caller_region);
                let ret = self.resolved(&ret);
                if self.report {
                    self.typed_calls.insert(
                        span,
                        CallInfo {
                            callee: self.resolved(&callee_ty),
                            params: params.iter().map(|param| self.resolved(param)).collect(),
                            ret: ret.clone(),
                            type_args: Vec::new(),
                            generic_args: Vec::new(),
                        },
                    );
                }
                ret
            }
            Ty::Unknown => {
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(caller_region);
                Ty::Unknown
            }
            Ty::Param(_) => {
                self.error(
                    span,
                    format!("{callee_ty} is a type parameter, not a function; add an annotation"),
                );
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(caller_region);
                Ty::Unknown
            }
            other => {
                self.error(span, format!("{other} is not a function"));
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(caller_region);
                Ty::Unknown
            }
        }
    }

    fn fn_ty(&self, ty: &Ty) -> Option<Ty> {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Fn(_, _) => Some(ty),
            Ty::Named(name, args) => {
                let def = self.types.get(name)?;
                let TypeShape::Fn(params, ret) = &def.shape else {
                    return None;
                };
                let subst = subst_for(&def.params, args);
                let params = params
                    .iter()
                    .map(|param| substitute(param, &subst))
                    .collect();
                Some(Ty::Fn(params, Box::new(substitute(ret, &subst))))
            }
            _ => None,
        }
    }

    fn compatible(&mut self, expected: &Ty, actual: &Ty) -> bool {
        let mark = self.infer.checkpoint();
        let ok = self.unify_types(expected, actual);
        self.infer.rollback(mark);
        ok
    }

    fn variant_expr(&mut self, name: &str, payload: &[Expr], expected: &Ty, span: Span) -> Ty {
        let expected = self.resolved(expected);
        let data_ty = if matches!(self.whnf(&expected), Ty::Unknown | Ty::Infer(_)) {
            let owners = self.matching_variant_owners(std::slice::from_ref(&name.to_string()));
            if owners.len() == 1 {
                let inferred = self.instantiate_variant_owner(&owners[0]);
                if matches!(self.whnf(&expected), Ty::Infer(_)) {
                    self.unify_types(&expected, &inferred);
                }
                self.resolved(&inferred)
            } else if owners.is_empty() {
                self.error(span, format!("unknown variant `.{name}`"));
                self.set_last_region(self.current_region());
                return Ty::Unknown;
            } else {
                self.error(
                    span,
                    format!("variant `.{name}` is ambiguous; annotate the value"),
                );
                self.set_last_region(self.current_region());
                return Ty::Unknown;
            }
        } else if self.variants_of(&expected).is_some() {
            expected.clone()
        } else {
            self.error(span, format!("variant `.{name}` does not fit {expected}"));
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        let Some(variants) = self.variants_of(&data_ty) else {
            self.error(span, format!("type {data_ty} has no variants"));
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        let Some((_, payload_ty)) = variants.iter().find(|(variant, _)| variant == name) else {
            self.error(span, format!("type {data_ty} has no variant `.{name}`"));
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        let unboxed = self.is_unboxed_option(&data_ty);
        let mut result_regions = vec![self.current_region()];
        match (payload_ty.as_ref(), payload.len()) {
            (None, 0) => {}
            (None, _) => self.error(span, format!("variant `.{name}` has no payload")),
            (Some(ty), 1) => {
                let actual = self.expr(&payload[0], ty);
                let payload_regions = self.last_regions.clone();
                if has_ptr(&self.resolved(&actual)) {
                    self.error(
                        payload[0].span,
                        "`ptr` cannot be stored in a variant payload",
                    );
                }
                self.mark_aliased(&payload[0], &actual);
                if unboxed {
                    result_regions = payload_regions;
                } else {
                    let dest = self.current_region();
                    self.ensure_store_outlives(
                        &payload[0],
                        &actual,
                        dest,
                        None,
                        "variant payload",
                    );
                }
            }
            (Some(_), 0) => self.error(span, format!("variant `.{name}` needs a payload")),
            (Some(_), _) => self.error(span, format!("variant `.{name}` takes one payload")),
        }
        self.set_last_regions(&result_regions);
        self.resolved(&data_ty)
    }

    fn construct(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if name == "table" {
            self.error(span, "`table` is a type, not a function; use `new (table k v)`");
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        if name == "table-entry" {
            self.error(
                span,
                "`table-entry` is a type, not a function; use `(table-entries t)`",
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let Some(def) = self.types.get(name).cloned() else {
            self.error(span, format!("unknown type `{name}`"));
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        let TypeShape::Product(fields) = &def.shape else {
            self.error(span, format!("`{name}` is not a product type"));
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        if args.len() != fields.len() {
            self.error(
                span,
                format!("`{name}` takes {} fields, not {}", fields.len(), args.len()),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Named(name.to_string(), vec![Ty::Unknown; def.params.len()]);
        }
        let mut type_args = Vec::with_capacity(def.params.len());
        for _ in 0..def.params.len() {
            type_args.push(self.fresh());
        }
        let subst = subst_for(&def.params, &type_args);
        for ((_, field_ty), arg) in fields.iter().zip(args) {
            let expected = substitute(field_ty, &subst);
            let actual = self.expr(arg, &expected);
            let actual = self.resolved(&actual);
            if has_ptr(&actual) {
                self.error(arg.span, "`ptr` cannot be stored in a product field");
            }
            self.mark_aliased(arg, &actual);
            let dest = self.current_region();
            self.ensure_store_outlives(arg, &actual, dest, None, "constructor field");
            self.record_alloc_summary_store(arg, &actual);
        }
        let type_args: Vec<Ty> = type_args.iter().map(|ty| self.resolved(ty)).collect();
        self.set_last_region(self.current_region());
        Ty::Named(name.to_string(), type_args)
    }
}

fn expr_path(expr: &Expr) -> Option<Vec<String>> {
    match &expr.kind {
        ExprKind::Name(name) => Some(vec![name.clone()]),
        ExprKind::Field { target, name } => {
            let mut path = expr_path(target)?;
            path.push(name.clone());
            Some(path)
        }
        _ => None,
    }
}

fn positional_field_indexes(fields: &[(String, Ty)], provided: &[Expr]) -> Option<Vec<usize>> {
    if provided.is_empty() {
        return None;
    }
    let mut indexes = Vec::with_capacity(provided.len());
    for arg in provided {
        let ExprKind::Name(name) = &arg.kind else {
            return None;
        };
        let index = fields.iter().position(|(field, _)| field == name)?;
        if indexes.contains(&index) {
            return None;
        }
        indexes.push(index);
    }
    Some(indexes)
}

fn expr_references_name(expr: &Expr, name: &str) -> bool {
    match &expr.kind {
        ExprKind::Name(found) => found == name,
        ExprKind::Field { target, .. }
        | ExprKind::Index { target, .. }
        | ExprKind::Slice { target, .. } => expr_references_name(target, name),
        ExprKind::Variant { payload, .. } => {
            payload.iter().any(|arg| expr_references_name(arg, name))
        }
        ExprKind::Call { callee, args } => {
            expr_references_name(callee, name)
                || args.iter().any(|arg| expr_references_name(arg, name))
        }
        ExprKind::List(values) => values.iter().any(|value| expr_references_name(value, name)),
        ExprKind::Or { value, fallback } => {
            expr_references_name(value, name) || expr_references_name(fallback, name)
        }
        _ => false,
    }
}

fn lvalue_root(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Name(name) => Some(name.clone()),
        ExprKind::Field { target, .. }
        | ExprKind::Index { target, .. }
        | ExprKind::Slice { target, .. } => lvalue_root(target),
        _ => None,
    }
}

fn has_ptr(ty: &Ty) -> bool {
    match ty {
        Ty::Ptr => true,
        Ty::Slice(item) | Ty::Growable(item) | Ty::Option(item) => has_ptr(item),
        Ty::Array(_, item) => has_ptr(item),
        Ty::Result(ok, err) => has_ptr(ok) || has_ptr(err),
        Ty::Named(_, args) => args.iter().any(has_ptr),
        Ty::Fn(params, ret) | Ty::Closure(params, ret) => {
            params.iter().any(has_ptr) || has_ptr(ret)
        }
        _ => false,
    }
}

fn expr_fresh_ptr(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Null | ExprKind::ExternCall { .. } => true,
        ExprKind::Call { callee, .. } => {
            matches!(&callee.kind, ExprKind::Name(name) if name == "cstr")
        }
        _ => false,
    }
}

fn int_literal_type(expected: &Ty) -> Ty {
    match expected {
        Ty::Int(int) => Ty::Int(*int),
        Ty::Float(float) => Ty::Float(*float),
        _ => Ty::IntLit,
    }
}

fn float_literal_type(expected: &Ty) -> Ty {
    match expected {
        Ty::Float(float) => Ty::Float(*float),
        _ => Ty::Float(Float::F64),
    }
}

fn is_void(ty: &Ty) -> bool {
    matches!(ty, Ty::Void | Ty::Unknown)
}

fn is_cast_scalar(ty: &Ty) -> bool {
    matches!(ty, Ty::Bool | Ty::Int(_) | Ty::Float(_))
}

fn creates_value(expr: &Expr) -> bool {
    !matches!(
        expr.kind,
        ExprKind::Name(_)
            | ExprKind::Field { .. }
            | ExprKind::Index { .. }
            | ExprKind::Slice { .. }
    )
}

fn has_generic(ty: &Ty) -> bool {
    match ty {
        Ty::Generic(_) => true,
        Ty::Slice(item) | Ty::Growable(item) | Ty::Option(item) => has_generic(item),
        Ty::Array(_, item) => has_generic(item),
        Ty::Result(ok, err) => has_generic(ok) || has_generic(err),
        Ty::Named(_, args) => args.iter().any(has_generic),
        Ty::Fn(params, ret) | Ty::Closure(params, ret) => {
            params.iter().any(has_generic) || has_generic(ret)
        }
        _ => false,
    }
}

fn has_unknown(ty: &Ty) -> bool {
    match ty {
        Ty::Unknown => true,
        Ty::Slice(item) | Ty::Growable(item) | Ty::Option(item) => has_unknown(item),
        Ty::Array(_, item) => has_unknown(item),
        Ty::Result(ok, err) => has_unknown(ok) || has_unknown(err),
        Ty::Named(_, args) => args.iter().any(has_unknown),
        Ty::Fn(params, ret) | Ty::Closure(params, ret) => {
            params.iter().any(has_unknown) || has_unknown(ret)
        }
        _ => false,
    }
}

fn has_unresolved(ty: &Ty) -> bool {
    match ty {
        Ty::Unknown | Ty::Infer(_) => true,
        Ty::Slice(item) | Ty::Growable(item) | Ty::Option(item) => has_unresolved(item),
        Ty::Array(_, item) => has_unresolved(item),
        Ty::Result(ok, err) => has_unresolved(ok) || has_unresolved(err),
        Ty::Named(_, args) => args.iter().any(has_unresolved),
        Ty::Fn(params, ret) | Ty::Closure(params, ret) => {
            params.iter().any(has_unresolved) || has_unresolved(ret)
        }
        _ => false,
    }
}

fn collect_free_infer(ty: &Ty, out: &mut Vec<u32>) {
    match ty {
        Ty::Infer(id) => {
            if !out.contains(id) {
                out.push(*id);
            }
        }
        Ty::Slice(item) | Ty::Growable(item) | Ty::Option(item) => collect_free_infer(item, out),
        Ty::Array(_, item) => collect_free_infer(item, out),
        Ty::Result(ok, err) => {
            collect_free_infer(ok, out);
            collect_free_infer(err, out);
        }
        Ty::Named(_, args) => {
            for arg in args {
                collect_free_infer(arg, out);
            }
        }
        Ty::Fn(params, ret) | Ty::Closure(params, ret) => {
            for param in params {
                collect_free_infer(param, out);
            }
            collect_free_infer(ret, out);
        }
        _ => {}
    }
}

fn replace_infer(ty: &Ty, vars: &[u32]) -> Ty {
    match ty {
        Ty::Infer(id) => vars
            .iter()
            .position(|var| var == id)
            .map_or_else(|| ty.clone(), |index| Ty::Generic(index as u32)),
        Ty::Slice(item) => Ty::Slice(Box::new(replace_infer(item, vars))),
        Ty::Growable(item) => Ty::Growable(Box::new(replace_infer(item, vars))),
        Ty::Array(len, item) => Ty::Array(*len, Box::new(replace_infer(item, vars))),
        Ty::Option(item) => Ty::Option(Box::new(replace_infer(item, vars))),
        Ty::Result(ok, err) => Ty::Result(
            Box::new(replace_infer(ok, vars)),
            Box::new(replace_infer(err, vars)),
        ),
        Ty::Named(name, args) => Ty::Named(
            name.clone(),
            args.iter().map(|arg| replace_infer(arg, vars)).collect(),
        ),
        Ty::Fn(params, ret) => Ty::Fn(
            params
                .iter()
                .map(|param| replace_infer(param, vars))
                .collect(),
            Box::new(replace_infer(ret, vars)),
        ),
        Ty::Closure(params, ret) => Ty::Closure(
            params
                .iter()
                .map(|param| replace_infer(param, vars))
                .collect(),
            Box::new(replace_infer(ret, vars)),
        ),
        _ => ty.clone(),
    }
}

fn subst_for(params: &[String], args: &[Ty]) -> HashMap<String, Ty> {
    params.iter().cloned().zip(args.iter().cloned()).collect()
}

fn substitute(ty: &Ty, subst: &HashMap<String, Ty>) -> Ty {
    match ty {
        Ty::Param(name) => subst.get(name).cloned().unwrap_or_else(|| ty.clone()),
        Ty::Slice(item) => Ty::Slice(Box::new(substitute(item, subst))),
        Ty::Growable(item) => Ty::Growable(Box::new(substitute(item, subst))),
        Ty::Array(len, item) => Ty::Array(*len, Box::new(substitute(item, subst))),
        Ty::Option(item) => Ty::Option(Box::new(substitute(item, subst))),
        Ty::Result(ok, err) => Ty::Result(
            Box::new(substitute(ok, subst)),
            Box::new(substitute(err, subst)),
        ),
        Ty::Named(name, args) => Ty::Named(
            name.clone(),
            args.iter().map(|arg| substitute(arg, subst)).collect(),
        ),
        Ty::Fn(params, ret) => Ty::Fn(
            params
                .iter()
                .map(|param| substitute(param, subst))
                .collect(),
            Box::new(substitute(ret, subst)),
        ),
        Ty::Closure(params, ret) => Ty::Closure(
            params
                .iter()
                .map(|param| substitute(param, subst))
                .collect(),
            Box::new(substitute(ret, subst)),
        ),
        _ => ty.clone(),
    }
}

fn format_variants(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!(".{name}"))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn is_reserved_name(name: &str) -> bool {
    matches!(
        name,
        "print" | "println" | "format" | "abs" | "min" | "max" | "clamp" | "mod"
    )
}

fn builtin_type_name(name: &str) -> bool {
    primitive_type(name).is_some()
        || matches!(name, "option" | "result" | "table" | "table-entry" | "type")
}

fn primitive_type(name: &str) -> Option<Ty> {
    Some(match name {
        "void" => Ty::Void,
        "bool" => Ty::Bool,
        "i8" => Ty::Int(Int::I8),
        "i16" => Ty::Int(Int::I16),
        "i32" => Ty::Int(Int::I32),
        "i64" => Ty::Int(Int::I64),
        "u8" => Ty::Int(Int::U8),
        "u16" => Ty::Int(Int::U16),
        "u32" => Ty::Int(Int::U32),
        "u64" => Ty::Int(Int::U64),
        "f32" => Ty::Float(Float::F32),
        "f64" => Ty::Float(Float::F64),
        _ => return None,
    })
}

fn sig_value_ty(sig: &FnSig) -> Ty {
    if !sig.type_params.is_empty() {
        return Ty::Unknown;
    }
    let params = sig
        .params
        .iter()
        .filter_map(|param| match param {
            ParamTy::Value(ty) => Some(ty.clone()),
            ParamTy::Type(_) => None,
        })
        .collect();
    Ty::Fn(params, Box::new(sig.ret.clone()))
}
