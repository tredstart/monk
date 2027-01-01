use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

use crate::ast::*;
use crate::span::{Error, Span};
use crate::summary::{Origin, Summary};
use crate::template::{parse_template, TemplatePart};

mod allocations;
mod body;
mod builtins;
mod calls;
mod collect;
mod control;
mod escape;
mod movement;
mod mutation;
mod regions;
mod storage;
mod typing;
mod values;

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
    pub warnings: Vec<Error>,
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
}

#[derive(Clone, Debug)]
pub enum ParamTy {
    Value(Ty),
    Type(String),
}

type RegionId = usize;
const MAIN_REGION: RegionId = 0;
const CALL_REGION: RegionId = 1;
const CLOSURE_PARAM_ORIGIN: &str = "\0closure-param:";

#[derive(Clone, Debug, Default)]
struct OriginSplit {
    fresh: BTreeSet<Origin>,
    region: BTreeSet<Origin>,
}

impl OriginSplit {
    fn union(&mut self, other: &OriginSplit) {
        self.fresh.extend(other.fresh.iter().copied());
        self.region.extend(other.region.iter().copied());
    }

    fn all(&self) -> BTreeSet<Origin> {
        self.fresh.union(&self.region).copied().collect()
    }

    fn region_only(&self) -> OriginSplit {
        OriginSplit {
            fresh: BTreeSet::new(),
            region: self.fresh.union(&self.region).copied().collect(),
        }
    }
}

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
    children: Vec<String>,
    elem_places: Vec<RegionId>,
    sources: Vec<String>,
    handle_param: bool,
    handle_origin: Option<String>,
    handle_loaded: bool,
    callee_alloc: bool,
    origins: Vec<String>,
    origin_exact: bool,
    summary_origins: OriginSplit,
    invalidated: bool,
    self_ref: bool,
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
    summary_origins: OriginSplit,
    return_origins: OriginSplit,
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
    Block,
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
    escape_block: Option<RegionId>,
}

#[derive(Clone, Default)]
struct CallbackEffects {
    borrowed: Vec<String>,
    captures: BTreeSet<RegionId>,
    summary: Summary,
}

struct ClosureFrame {
    params: Vec<String>,
    effects: CallbackEffects,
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
    lifetime_stack: Vec<RegionId>,
    region_names: Vec<(String, RegionId)>,
    subregions: Vec<SubregionFrame>,
    closure_frames: Vec<ClosureFrame>,
    callbacks: HashMap<Span, CallbackEffects>,
    early_returns: Vec<Vec<HashMap<String, Var>>>,
    declared_regions: HashSet<String>,
    item_declared: Vec<HashSet<String>>,
    required_nodes: HashMap<String, RegionId>,
    call_graph: HashMap<String, HashSet<String>>,
    deep_escapes: Vec<(String, Span)>,
    current_fn: Option<String>,
    current_fn_params: HashSet<String>,
    fn_requirements: BTreeSet<String>,
    local_types: Vec<(Span, String, Ty)>,
    generalized: Vec<u32>,
    last_regions: Vec<RegionId>,
    last_origins: Vec<String>,
    last_origins_exact: bool,
    last_summary_origins: OriginSplit,
    last_return_origins: OriginSplit,
    returning_expr: bool,
    dest: Option<Vec<RegionId>>,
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
            ],
            region_stack: vec![MAIN_REGION],
            lifetime_stack: vec![MAIN_REGION],
            region_names: vec![("main".to_string(), MAIN_REGION)],
            subregions: Vec::new(),
            closure_frames: Vec::new(),
            callbacks: HashMap::new(),
            early_returns: Vec::new(),
            declared_regions: HashSet::new(),
            item_declared: Vec::new(),
            required_nodes: HashMap::new(),
            call_graph: HashMap::new(),
            deep_escapes: Vec::new(),
            current_fn: None,
            current_fn_params: HashSet::new(),
            fn_requirements: BTreeSet::new(),
            local_types: Vec::new(),
            generalized: Vec::new(),
            last_regions: vec![MAIN_REGION],
            last_origins: Vec::new(),
            last_origins_exact: false,
            last_summary_origins: OriginSplit::default(),
            last_return_origins: OriginSplit::default(),
            returning_expr: false,
            dest: None,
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
        self.warn_recursive_escapes();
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
        "print" | "println" | "format" | "assert" | "abs" | "min" | "max" | "clamp" | "mod"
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
