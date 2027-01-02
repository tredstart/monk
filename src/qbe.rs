use std::collections::{HashMap, HashSet, VecDeque};

use crate::ast::*;
use crate::check::{CallInfo, Checked, Float, Int, ParamTy, Ty, TypeDef, TypeShape};
use crate::span::Span;

mod body;
mod clone;
mod trace;
mod frame;

use frame::{Frames, Size};

pub fn lower(program: &Program, checked: &Checked) -> Result<String, String> {
    lower_entry(program, checked, "main")
}

pub fn lower_entry(program: &Program, checked: &Checked, entry: &str) -> Result<String, String> {
    Lowerer::new(program, checked, entry)?.run()
}

pub(crate) fn at_span<T>(span: Span, result: Result<T, String>) -> Result<T, String> {
    result.map_err(|message| {
        if message.contains(" at line ") {
            message
        } else {
            format!(
                "{message} at line {}, column {}",
                span.line, span.column
            )
        }
    })
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    size: u64,
    align: u64,
}

fn align_up(v: u64, a: u64) -> u64 {
    let a = a.max(1);
    (v + a - 1) & !(a - 1)
}

fn scalar_layout(ty: &Ty) -> Option<Layout> {
    match ty {
        Ty::Bool => Some(Layout { size: 1, align: 1 }),
        Ty::Int(Int::I8 | Int::U8) => Some(Layout { size: 1, align: 1 }),
        Ty::Int(Int::I16 | Int::U16) => Some(Layout { size: 2, align: 2 }),
        Ty::Int(Int::I32 | Int::U32) | Ty::IntLit => Some(Layout { size: 4, align: 4 }),
        Ty::Int(Int::I64 | Int::U64) => Some(Layout { size: 8, align: 8 }),
        Ty::Float(Float::F32) => Some(Layout { size: 4, align: 4 }),
        Ty::Float(Float::F64) => Some(Layout { size: 8, align: 8 }),
        Ty::Ptr => Some(Layout { size: 8, align: 8 }),
        _ => None,
    }
}

fn is_scalar(ty: &Ty) -> bool {
    scalar_layout(ty).is_some()
}

fn is_signed_int(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Int(Int::I8 | Int::I16 | Int::I32 | Int::I64) | Ty::IntLit
    )
}

fn is_unsigned_int(ty: &Ty) -> bool {
    matches!(ty, Ty::Int(Int::U8 | Int::U16 | Int::U32 | Int::U64))
}

fn int_bits(ty: &Ty) -> u32 {
    match ty {
        Ty::Int(Int::I8 | Int::U8) => 8,
        Ty::Int(Int::I16 | Int::U16) => 16,
        Ty::Int(Int::I32 | Int::U32) => 32,
        Ty::Int(Int::I64 | Int::U64) => 64,
        Ty::IntLit => 32,
        _ => 32,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QTy {
    W,
    L,
    S,
    D,
    Handle,
}

impl QTy {
    fn as_str(self) -> &'static str {
        match self {
            QTy::W => "w",
            QTy::L => "l",
            QTy::S => "s",
            QTy::D => "d",
            QTy::Handle => ":bamm_handle",
        }
    }
}

pub(crate) fn is_slice_like(ty: &Ty) -> bool {
    matches!(ty, Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..))
}

fn scalar_qty(ty: &Ty) -> Option<QTy> {
    match ty {
        Ty::Bool | Ty::IntLit => Some(QTy::W),
        Ty::Int(Int::I8 | Int::I16 | Int::I32 | Int::U8 | Int::U16 | Int::U32) => Some(QTy::W),
        Ty::Int(Int::I64 | Int::U64) | Ty::Ptr => Some(QTy::L),
        Ty::Float(Float::F32) => Some(QTy::S),
        Ty::Float(Float::F64) => Some(QTy::D),
        _ => None,
    }
}

fn escape_ident(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() {
            out.push(b as char);
        } else {
            out.push_str(&format!("_{:02X}", b));
        }
    }
    out
}

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn type_key(ty: &Ty) -> String {
    match ty {
        Ty::Unknown => "unknown".to_string(),
        Ty::Void => "void".to_string(),
        Ty::Bool => "bool".to_string(),
        Ty::Int(i) => format!("i{:?}", i),
        Ty::IntLit => "i32".to_string(),
        Ty::Float(f) => format!("f{:?}", f),
        Ty::Ptr => "ptr".to_string(),
        Ty::Slice(t) => format!("s_{}", type_key(t)),
        Ty::Growable(t) => format!("g_{}", type_key(t)),
        Ty::Array(len, t) => format!("a{}_{}", len, type_key(t)),
        Ty::Option(t) => format!("o_{}", type_key(t)),
        Ty::Result(a, b) => format!("r_{}_{}", type_key(a), type_key(b)),
        Ty::Named(n, args) if args.is_empty() => format!("n_{}", escape_ident(n)),
        Ty::Named(n, args) => {
            let mut out = format!("n_{}", escape_ident(n));
            for a in args {
                out.push('_');
                out.push_str(&type_key(a));
            }
            out
        }
        Ty::Fn(ps, r) => {
            let mut out = "fn".to_string();
            for p in ps {
                out.push('_');
                out.push_str(&type_key(p));
            }
            out.push_str("__");
            out.push_str(&type_key(r));
            out
        }
        Ty::Closure(ps, r) => {
            let mut out = "cl".to_string();
            for p in ps {
                out.push('_');
                out.push_str(&type_key(p));
            }
            out.push_str("__");
            out.push_str(&type_key(r));
            out
        }
        Ty::Param(n) => format!("p_{}", escape_ident(n)),
        Ty::Generic(id) => format!("g{}", id),
        Ty::Infer(id) => format!("u{}", id),
    }
}

fn substitute(ty: &Ty, params: &HashMap<String, Ty>, generics: &HashMap<u32, Ty>) -> Ty {
    match ty {
        Ty::Param(name) => params
            .get(name)
            .map(|t| substitute(t, params, generics))
            .unwrap_or_else(|| ty.clone()),
        Ty::Generic(id) => generics
            .get(id)
            .map(|t| substitute(t, params, generics))
            .unwrap_or_else(|| ty.clone()),
        Ty::Slice(item) => Ty::Slice(Box::new(substitute(item, params, generics))),
        Ty::Growable(item) => Ty::Growable(Box::new(substitute(item, params, generics))),
        Ty::Array(len, item) => {
            Ty::Array(*len, Box::new(substitute(item, params, generics)))
        }
        Ty::Option(item) => Ty::Option(Box::new(substitute(item, params, generics))),
        Ty::Result(ok, err) => Ty::Result(
            Box::new(substitute(ok, params, generics)),
            Box::new(substitute(err, params, generics)),
        ),
        Ty::Named(name, args) => Ty::Named(
            name.clone(),
            args.iter()
                .map(|a| substitute(a, params, generics))
                .collect(),
        ),
        Ty::Fn(ps, ret) => Ty::Fn(
            ps.iter().map(|p| substitute(p, params, generics)).collect(),
            Box::new(substitute(ret, params, generics)),
        ),
        Ty::Closure(ps, ret) => Ty::Closure(
            ps.iter().map(|p| substitute(p, params, generics)).collect(),
            Box::new(substitute(ret, params, generics)),
        ),
        _ => ty.clone(),
    }
}

#[derive(Clone, Default, Debug)]
struct TypeSubst {
    params: HashMap<String, Ty>,
    generics: HashMap<u32, Ty>,
}

impl TypeSubst {
    fn resolve(&self, ty: &Ty) -> Ty {
        let t = substitute(ty, &self.params, &self.generics);
        match t {
            Ty::IntLit => Ty::Int(Int::I32),
            Ty::Slice(item) => Ty::Slice(Box::new(self.resolve(&item))),
            Ty::Growable(item) => Ty::Growable(Box::new(self.resolve(&item))),
            Ty::Array(len, item) => Ty::Array(len, Box::new(self.resolve(&item))),
            Ty::Option(item) => Ty::Option(Box::new(self.resolve(&item))),
            Ty::Result(ok, err) => {
                Ty::Result(Box::new(self.resolve(&ok)), Box::new(self.resolve(&err)))
            }
            Ty::Named(name, args) => {
                Ty::Named(name, args.iter().map(|a| self.resolve(a)).collect())
            }
            Ty::Fn(ps, ret) => Ty::Fn(
                ps.iter().map(|p| self.resolve(p)).collect(),
                Box::new(self.resolve(&ret)),
            ),
            Ty::Closure(ps, ret) => Ty::Closure(
                ps.iter().map(|p| self.resolve(p)).collect(),
                Box::new(self.resolve(&ret)),
            ),
            other => other,
        }
    }

    fn key(&self) -> String {
        let mut out = String::new();
        let mut ps: Vec<_> = self.params.iter().collect();
        ps.sort_by(|a, b| a.0.cmp(b.0));
        for (name, ty) in ps {
            out.push_str(&format!("p:{}={};", name, type_key(ty)));
        }
        let mut gs: Vec<_> = self.generics.iter().collect();
        gs.sort_by_key(|(id, _)| **id);
        for (id, ty) in gs {
            out.push_str(&format!("g{}={};", id, type_key(ty)));
        }
        out
    }
}

#[derive(Clone, Debug)]
enum Val {
    Void,
    Word(String),
    Long(String),
    Single(String),
    Double(String),
    Slice(String),
    Handle(String),
}

impl Val {
    fn str(&self) -> &str {
        match self {
            Val::Word(s)
            | Val::Long(s)
            | Val::Single(s)
            | Val::Double(s)
            | Val::Slice(s)
            | Val::Handle(s) => s,
            Val::Void => "0",
        }
    }

    fn qty(&self) -> Option<QTy> {
        match self {
            Val::Word(_) => Some(QTy::W),
            Val::Long(_) => Some(QTy::L),
            Val::Single(_) => Some(QTy::S),
            Val::Double(_) => Some(QTy::D),
            Val::Slice(_) => Some(QTy::L),
            Val::Handle(_) => Some(QTy::Handle),
            Val::Void => None,
        }
    }

    fn typed_qty(v: &str, q: QTy) -> Val {
        match q {
            QTy::W => Val::Word(v.to_string()),
            QTy::L => Val::Long(v.to_string()),
            QTy::S => Val::Single(v.to_string()),
            QTy::D => Val::Double(v.to_string()),
            QTy::Handle => Val::Handle(v.to_string()),
        }
    }
}

#[derive(Clone)]
struct Local {
    slot: String,
    value: Option<Val>,
    ty: Ty,
}

#[derive(Clone)]
struct Capture {
    name: String,
    ty: Ty,
    offset: u64,
}

#[derive(Clone)]
enum RegionRef {
    Slot(String),
    Temp(String),
}

#[derive(Clone)]
enum Cleanup {
    Arena {
        id_slot: String,
        prev_target_slot: String,
    },
    Subarena {
        id_slot: String,
        escaped_slot: String,
        prev_target_slot: String,
    },
    UsingOwner {
        prev_target_slot: String,
    },
}

// Keep layout-dependent operands typed until all callees are known.
enum Line {
    Text(String),
    Slot(String, Size),
    Offset(String, Size),
    Region(String, String, Size),
    Poison(String, Size),
}

impl Line {
    fn render(self, sizes: &[u64]) -> String {
        match self {
            Self::Text(text) => text,
            Self::Slot(slot, size) => match size.get(sizes) {
                0 => format!("  {slot} =l copy 0"),
                n => format!("  {slot} =l alloc8 {n}"),
            },
            Self::Offset(ptr, offset) => format!("  {ptr} =l add %backing, {}", offset.get(sizes)),
            Self::Region(dest, handle, size) => match size.get(sizes) {
                0 => format!("  {dest} =l copy 0"),
                _ => format!("  {dest} =l call $bamm_handle_region({handle})"),
            },
            Self::Poison(slot, size) => match size.get(sizes) {
                0 => String::new(),
                n => format!("  call $bamm_poison(l {slot}, l {n})"),
            },
        }
    }
}

enum Output {
    Function(String, Builder),
    Static(String, Size),
}

impl Output {
    fn write(self, text: &mut String, sizes: &[u64]) {
        match self {
            Self::Function(header, body) => {
                text.push_str(&header);
                text.push_str("@start\n");
                for line in body.allocs.into_iter().chain(body.lines) {
                    text.push_str(&line.render(sizes));
                    text.push('\n');
                }
                text.push_str("}\n");
            }
            Self::Static(name, size) => {
                let bytes = size.get(sizes).max(1);
                text.push_str(&format!("data {name} = align 8 {{ z {bytes} }}\n"));
            }
        }
        text.push('\n');
    }
}

struct Builder {
    allocs: Vec<Line>,
    lines: Vec<Line>,
    temp_id: usize,
    label_id: usize,
    slot_id: usize,
    open: bool,
}

impl Builder {
    fn new() -> Self {
        Self {
            allocs: Vec::new(),
            lines: Vec::new(),
            temp_id: 0,
            label_id: 0,
            slot_id: 0,
            open: true,
        }
    }

    fn temp(&mut self) -> String {
        let t = format!("%t{}", self.temp_id);
        self.temp_id += 1;
        t
    }

    fn label(&mut self, prefix: &str) -> String {
        let l = format!("@L{}_{}", prefix, self.label_id);
        self.label_id += 1;
        l
    }

    fn alloc_slot(&mut self, size: u64) -> String {
        self.reserve_slot(Size::Fixed(align_up(size.max(1), 8)))
    }

    fn reserve_slot(&mut self, size: Size) -> String {
        let s = format!("%s{}", self.slot_id);
        self.slot_id += 1;
        self.allocs.push(Line::Slot(s.clone(), size));
        s
    }

    fn emit(&mut self, line: impl Into<String>) {
        self.raw(format!("  {}", line.into()));
    }

    fn raw(&mut self, line: impl Into<String>) {
        self.lines.push(Line::Text(line.into()));
    }

    fn jump(&mut self, label: &str) {
        self.emit(format!("jmp {label}"));
        self.open = false;
    }

    fn branch(&mut self, cond: &str, yes: &str, no: &str) {
        self.emit(format!("jnz {cond}, {yes}, {no}"));
        self.open = false;
    }

    fn start_label(&mut self, label: &str) {
        if self.open {
            self.emit(format!("jmp {label}"));
        }
        self.raw(label.to_string());
        self.open = true;
    }

    fn ret(&mut self, value: Option<&str>) {
        match value {
            Some(v) => self.emit(format!("ret {v}")),
            None => self.emit("ret"),
        }
        self.open = false;
    }
}

#[derive(Clone)]
struct AggInfo {
    layout: Layout,
    tag_offset: u64,
    payload_offset: u64,
    owning: bool,
    fields: Vec<(String, u64, Ty)>,
    variants: Vec<(String, Option<Ty>)>,
}

fn def_args(def: &TypeDef, args: &[Ty]) -> HashMap<String, Ty> {
    let mut map = HashMap::new();
    for (param, arg) in def.params.iter().zip(args.iter()) {
        map.insert(param.clone(), arg.clone());
    }
    map
}

fn subst_params(ty: &Ty, map: &HashMap<String, Ty>) -> Ty {
    substitute(ty, map, &HashMap::new())
}

#[derive(Clone, Debug)]
struct FnParam {
    name: String,
    ty: Ty,
}

#[derive(Clone)]
struct TopFnWork {
    key: String,
    name: String,
    symbol: String,
    subst: TypeSubst,
}

#[derive(Clone)]
struct ClosureWork {
    symbol: String,
    params: Vec<FnParam>,
    body: Block,
    subst: TypeSubst,
    ret: Ty,
    captures: Vec<Capture>,
    capturing: bool,
}

#[derive(Clone)]
enum Work {
    InitGlobals,
    TopFn(TopFnWork),
    Closure(ClosureWork),
    CloneHandle { ty: Ty, symbol: String },
    CloneSlice { ty: Ty, symbol: String },
    Trace { ty: Ty, symbol: String, moving: bool },
}

// An unused initializer may still call code or trap. Only discard values
// built from literals, names and fixed-array constructors.
fn pure_initializer(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Bool(_)
        | ExprKind::Char(_)
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Null
        | ExprKind::Name(_) => true,
        ExprKind::List(items) => items.iter().all(pure_initializer),
        ExprKind::Call { callee, args } if matches!(callee.kind, ExprKind::Type(_)) => {
            args.iter().all(pure_initializer)
        }
        _ => false,
    }
}

fn reachable_values<'a>(program: &'a Program, entry: &'a str) -> HashSet<&'a str> {
    let mut defs = HashMap::new();
    let mut pending = vec![entry];
    for item in &program.items {
        match &item.kind {
            ItemKind::Let { name, value } => {
                defs.insert(name.as_str(), item);
                if !pure_initializer(value) {
                    pending.push(name);
                }
            }
            ItemKind::Fn { name, .. } => {
                defs.insert(name.as_str(), item);
            }
            _ => {}
        }
    }
    let mut seen = HashSet::new();
    while let Some(name) = pending.pop() {
        if !seen.insert(name) {
            continue;
        }
        if let Some(&item) = defs.get(name) {
            crate::analysis::walk_item_nodes(
                item,
                &mut |expr| {
                    if let ExprKind::Name(n) = &expr.kind {
                        pending.push(n);
                    }
                },
                &mut |_| {},
            );
        }
    }
    seen
}

struct Lowerer<'a> {
    program: &'a Program,
    checked: &'a Checked,
    entry: String,
    global_types: HashMap<String, Ty>,
    global_order: Vec<String>,
    global_syms: HashMap<String, String>,
    fn_items: HashMap<String, usize>,
    fn_syms: HashMap<String, String>,
    queued: HashSet<String>,
    queue: VecDeque<Work>,
    strings: HashMap<String, String>,
    string_order: Vec<(String, String)>,
    cstrings: HashMap<String, String>,
    cstring_order: Vec<(String, String)>,
    clone_handles: HashMap<String, String>,
    clone_slices: HashMap<String, String>,
    frames: Frames,
    outputs: Vec<Output>,
    closure_id: usize,
    extern_type_defs: Vec<String>,
}

impl<'a> Lowerer<'a> {
    fn new(program: &'a Program, checked: &'a Checked, entry: &str) -> Result<Self, String> {
        let mut lowerer = Lowerer {
            program,
            checked,
            entry: entry.to_string(),
            global_types: HashMap::new(),
            global_order: Vec::new(),
            global_syms: HashMap::new(),
            fn_items: HashMap::new(),
            fn_syms: HashMap::new(),
            queued: HashSet::new(),
            queue: VecDeque::new(),
            strings: HashMap::new(),
            string_order: Vec::new(),
            cstrings: HashMap::new(),
            cstring_order: Vec::new(),
            clone_handles: HashMap::new(),
            clone_slices: HashMap::new(),
            frames: Frames::default(),
            outputs: Vec::new(),
            closure_id: 0,
            extern_type_defs: Vec::new(),
        };
        let reachable = reachable_values(program, entry);
        for (index, item) in program.items.iter().enumerate() {
            match &item.kind {
                ItemKind::Let { name, .. } if reachable.contains(name.as_str()) => {
                    let mut ty = checked
                        .values
                        .get(name)
                        .map(|v| v.ty.clone())
                        .ok_or_else(|| format!("missing type for top-level value `{name}`"))?;
                    if matches!(ty, Ty::IntLit) {
                        ty = Ty::Int(Int::I32);
                    }
                    lowerer.global_types.insert(name.clone(), ty);
                    lowerer.global_order.push(name.clone());
                    let sym = format!("$monk_g_{}", escape_ident(name));
                    lowerer.global_syms.insert(name.clone(), sym);
                }
                ItemKind::Fn { name, .. } => {
                    lowerer.fn_items.insert(name.clone(), index);
                }
                _ => {}
            }
        }
        Ok(lowerer)
    }

    fn prepare_extern_types(&mut self) -> Result<(), String> {
        let mut types = Vec::new();
        for def in self.checked.externs.values() {
            types.extend(def.params.iter().cloned());
            types.push(def.ret.clone());
        }
        let mut emitted = HashSet::new();
        let mut defs = Vec::new();
        let mut stack = Vec::new();
        for ty in types {
            self.collect_extern_type(&ty, &mut emitted, &mut defs, &mut stack)?;
        }
        self.extern_type_defs = defs;
        Ok(())
    }

    fn collect_extern_type(
        &self,
        ty: &Ty,
        emitted: &mut HashSet<String>,
        defs: &mut Vec<String>,
        stack: &mut Vec<String>,
    ) -> Result<(), String> {
        match ty {
            Ty::Bool | Ty::Int(_) | Ty::IntLit | Ty::Float(_) | Ty::Ptr | Ty::Void => Ok(()),
            Ty::Named(name, args) => {
                let key = type_key(ty);
                if emitted.contains(&key) {
                    return Ok(());
                }
                if stack.contains(&key) {
                    return Err(format!("recursive extern type {ty}"));
                }
                let def = self
                    .checked
                    .types
                    .get(name)
                    .ok_or_else(|| format!("missing extern type `{name}`"))?;
                let TypeShape::Product(fields) = &def.shape else {
                    return Err(format!("extern type {ty} is not a product"));
                };
                let map = def_args(def, args);
                stack.push(key.clone());
                let mut members = Vec::new();
                for (_, field_ty) in fields {
                    let field_ty = subst_params(field_ty, &map);
                    if let Some(member) = extern_scalar_member(&field_ty) {
                        members.push(member.to_string());
                    } else if matches!(field_ty, Ty::Named(..)) {
                        self.collect_extern_type(&field_ty, emitted, defs, stack)?;
                        members.push(qbe_type_name(&field_ty));
                    } else {
                        return Err(format!(
                            "extern type {ty} has non-C-ABI field type {field_ty}"
                        ));
                    }
                }
                stack.pop();
                emitted.insert(key);
                defs.push(format!(
                    "type {} = {{ {} }}",
                    qbe_type_name(ty),
                    members.join(", ")
                ));
                Ok(())
            }
            other => Err(format!("type {other} is not C ABI compatible")),
        }
    }

    fn run(&mut self) -> Result<String, String> {
        self.prepare_extern_types()?;
        if !self.global_order.is_empty() {
            self.enqueue_work(Work::InitGlobals);
        }
        // Checking has already visited every definition. Emit only functions
        // reached from global initializers and main, including function values.
        let entry = self.entry.clone();
        if !self.fn_items.contains_key(&entry) {
            return Err(format!("program has no `{entry}`"));
        }
        let main_sig = self
            .checked
            .values
            .get(&entry)
            .and_then(|v| v.sig.clone())
            .ok_or_else(|| format!("missing signature for `{entry}`"))?;
        let main_symbol = self.ensure_top_fn(&entry, TypeSubst::default());

        while let Some(work) = self.queue.pop_front() {
            match work {
                Work::InitGlobals => {
                    let out = self.emit_init_globals()?;
                    self.outputs.push(out);
                }
                Work::TopFn(work) => {
                    let out = self.emit_top_fn(work)?;
                    self.outputs.push(out);
                }
                Work::Closure(work) => {
                    let out = self.emit_closure(work)?;
                    self.outputs.push(out);
                }
                Work::Trace { ty, symbol, moving } => {
                    let out = self.emit_trace(&ty, &symbol, moving)?;
                    self.outputs.push(out);
                }
                Work::CloneHandle { ty, symbol } => {
                    let out = self.emit_clone_handle(&ty, &symbol)?;
                    self.outputs.push(out);
                }
                Work::CloneSlice { ty, symbol } => {
                    let out = self.emit_clone_slice(&ty, &symbol)?;
                    self.outputs.push(out);
                }
            }
        }

        let wrapper = self.emit_wrapper(&main_symbol, &main_sig.ret)?;
        let mut text = String::new();
        text.push_str("# generated by monk --emit-qbe\n\n");
        text.push_str("type :bamm_handle = { l, l }\n\n");
        for def in &self.extern_type_defs {
            text.push_str(def);
            text.push('\n');
        }
        if !self.extern_type_defs.is_empty() {
            text.push('\n');
        }
        for (value, label) in &self.string_order {
            let bytes: Vec<u8> = value.as_bytes().to_vec();
            if bytes.is_empty() {
                text.push_str(&format!("data {label} = {{ z 1 }}\n"));
            } else {
                text.push_str(&format!("data {label} = {{ "));
                for (i, b) in bytes.iter().enumerate() {
                    if i != 0 {
                        text.push_str(", ");
                    }
                    text.push_str(&format!("b {b}"));
                }
                text.push_str(" }\n");
            }
        }
        for (value, label) in &self.cstring_order {
            let bytes: Vec<u8> = value.as_bytes().to_vec();
            if bytes.is_empty() {
                text.push_str(&format!("data {label} = {{ z 1 }}\n"));
            } else {
                text.push_str(&format!("data {label} = {{ "));
                for b in &bytes {
                    text.push_str(&format!("b {b}, "));
                }
                text.push_str("z 1 }\n");
            }
        }
        for name in &self.global_order {
            let ty = &self.global_types[name];
            let lay = self.value_layout(ty);
            let sym = &self.global_syms[name];
            let align = lay.align.max(1);
            text.push_str(&format!(
                "data {sym} = align {align} {{ z {} }}\n",
                lay.size.max(1)
            ));
        }
        text.push('\n');
        let sizes = self.frames.resolve()?;
        for out in self.outputs.drain(..).chain([wrapper]) {
            out.write(&mut text, &sizes);
        }
        Ok(text)
    }

    fn enqueue_work(&mut self, work: Work) {
        let key = match &work {
            Work::InitGlobals => "init".to_string(),
            Work::TopFn(w) => format!("top:{}", w.key),
            Work::Closure(w) => format!("closure:{}", w.symbol),
            Work::Trace { symbol, .. } => format!("trace:{symbol}"),
            Work::CloneHandle { symbol, .. } => format!("clone_h:{}", symbol),
            Work::CloneSlice { symbol, .. } => format!("clone_s:{}", symbol),
        };
        if self.queued.insert(key) {
            self.queue.push_back(work);
        }
    }

    fn ensure_top_fn(&mut self, name: &str, subst: TypeSubst) -> String {
        let key = format!("{name}\0{}", subst.key());
        if let Some(sym) = self.fn_syms.get(&key) {
            return sym.clone();
        }
        let hash = fnv1a(&key);
        let symbol = format!("$monk_fn_{}_{:016x}", escape_ident(name), hash);
        self.fn_syms.insert(key.clone(), symbol.clone());
        self.enqueue_work(Work::TopFn(TopFnWork {
            key,
            name: name.to_string(),
            symbol: symbol.clone(),
            subst,
        }));
        symbol
    }

    fn intern_string(&mut self, value: &str) -> String {
        if let Some(label) = self.strings.get(value) {
            return label.clone();
        }
        let label = format!("$monk_str_{}", self.strings.len());
        self.strings.insert(value.to_string(), label.clone());
        self.string_order.push((value.to_string(), label.clone()));
        label
    }

    fn intern_cstring(&mut self, value: &str) -> String {
        if let Some(label) = self.cstrings.get(value) {
            return label.clone();
        }
        let label = format!("$monk_cstr_{}", self.cstrings.len());
        self.cstrings.insert(value.to_string(), label.clone());
        self.cstring_order.push((value.to_string(), label.clone()));
        label
    }

    fn value_layout(&self, ty: &Ty) -> Layout {
        if let Some(lay) = scalar_layout(ty) {
            return lay;
        }
        if self.is_runtime_handle(ty) {
            return Layout { size: 16, align: 8 };
        }
        match ty {
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) => Layout { size: 32, align: 8 },
            Ty::Fn(..) | Ty::Closure(..) | Ty::Named(..) => Layout { size: 8, align: 8 },
            Ty::Void => Layout { size: 0, align: 1 },
            _ => Layout { size: 8, align: 8 },
        }
    }

    fn agg_info(&self, ty: &Ty) -> Option<AggInfo> {
        match ty {
            Ty::Option(item) => {
                let (layout, _) = union_payload_layout(&[None, Some((**item).clone())], self);
                Some(AggInfo {
                    layout,
                    tag_offset: 0,
                    payload_offset: 8,
                    owning: false,
                    fields: Vec::new(),
                    variants: vec![
                        ("none".to_string(), None),
                        ("some".to_string(), Some((**item).clone())),
                    ],
                })
            }
            Ty::Result(ok, err) => {
                let variants = vec![
                    ("ok".to_string(), Some((**ok).clone())),
                    ("err".to_string(), Some((**err).clone())),
                ];
                let payloads: Vec<Option<Ty>> = variants.iter().map(|(_, p)| p.clone()).collect();
                let (layout, _) = union_payload_layout(&payloads, self);
                Some(AggInfo {
                    layout,
                    tag_offset: 0,
                    payload_offset: 8,
                    owning: false,
                    fields: Vec::new(),
                    variants,
                })
            }
            Ty::Named(name, args) => {
                let def = self.checked.types.get(name)?;
                let map = def_args(def, args);
                match &def.shape {
                    TypeShape::Fn(_, _) => None,
                    TypeShape::Enum(variants) => Some(AggInfo {
                        layout: Layout { size: 4, align: 4 },
                        tag_offset: 0,
                        payload_offset: 0,
                        owning: def.owning,
                        fields: Vec::new(),
                        variants: variants.iter().map(|v| (v.clone(), None)).collect(),
                    }),
                    TypeShape::Union(variants) => {
                        let variants: Vec<(String, Option<Ty>)> = variants
                            .iter()
                            .map(|(n, p)| (n.clone(), p.as_ref().map(|t| subst_params(t, &map))))
                            .collect();
                        let payloads: Vec<Option<Ty>> =
                            variants.iter().map(|(_, p)| p.clone()).collect();
                        let (layout, _) = union_payload_layout(&payloads, self);
                        Some(AggInfo {
                            layout,
                            tag_offset: 0,
                            payload_offset: 8,
                            owning: def.owning,
                            fields: Vec::new(),
                            variants,
                        })
                    }
                    TypeShape::Product(fields) => {
                        let fields: Vec<(String, Ty)> = fields
                            .iter()
                            .map(|(n, t)| (n.clone(), subst_params(t, &map)))
                            .collect();
                        let (layout, offsets) = product_layout(&fields, self);
                        Some(AggInfo {
                            layout,
                            tag_offset: 0,
                            payload_offset: 0,
                            owning: def.owning,
                            fields: offsets,
                            variants: Vec::new(),
                        })
                    }
                }
            }
            _ => None,
        }
    }

    fn field_type_offset(&self, ty: &Ty, field: &str) -> Option<(u64, Ty)> {
        let info = self.agg_info(ty)?;
        info.fields
            .into_iter()
            .find(|(n, _, _)| n == field)
            .map(|(_, off, t)| (off, t))
    }

    pub(crate) fn table_args(&self, ty: &Ty) -> Option<(Ty, Ty)> {
        let Ty::Named(name, args) = ty else {
            return None;
        };
        if name != "table" || args.len() != 2 {
            return None;
        }
        Some((args[0].clone(), args[1].clone()))
    }

    fn fn_alias(&self, ty: &Ty) -> Option<(Vec<Ty>, Ty)> {
        match ty {
            Ty::Fn(ps, ret) | Ty::Closure(ps, ret) => Some((ps.clone(), (**ret).clone())),
            Ty::Named(name, args) => {
                let def = self.checked.types.get(name)?;
                let map = def_args(def, args);
                if let TypeShape::Fn(ps, ret) = &def.shape {
                    Some((
                        ps.iter().map(|p| subst_params(p, &map)).collect(),
                        subst_params(ret, &map),
                    ))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn needs_backing(&self, ty: &Ty) -> bool {
        is_slice_like(ty) || self.is_runtime_handle(ty)
    }

    fn is_runtime_handle(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Option(_) | Ty::Result(..) => true,
            Ty::Named(name, _) => self
                .checked
                .types
                .get(name)
                .map_or(false, |def| !matches!(def.shape, TypeShape::Fn(_, _))),
            _ => false,
        }
    }

    fn is_unboxed_option(&self, ty: &Ty) -> bool {
        let Ty::Option(item) = ty else {
            return false;
        };
        match &**item {
            Ty::Result(..) => true,
            Ty::Named(..) => self.is_runtime_handle(item),
            _ => false,
        }
    }

    fn is_owning(&self, ty: &Ty) -> bool {
        if let Ty::Named(name, _) = ty {
            self.checked.types.get(name).map_or(false, |def| def.owning)
        } else {
            false
        }
    }

    pub(crate) fn ensure_clone_handle(&mut self, ty: &Ty) -> String {
        let key = type_key(ty);
        if let Some(sym) = self.clone_handles.get(&key) {
            return sym.clone();
        }
        let hash = fnv1a(&format!("clone_h\0{key}"));
        let symbol = format!("$monk_clone_h_{}_{:016x}", escape_ident(&key), hash);
        self.clone_handles.insert(key, symbol.clone());
        self.enqueue_work(Work::CloneHandle {
            ty: ty.clone(),
            symbol: symbol.clone(),
        });
        symbol
    }

    pub(crate) fn ensure_clone_slice(&mut self, ty: &Ty) -> String {
        let key = type_key(ty);
        if let Some(sym) = self.clone_slices.get(&key) {
            return sym.clone();
        }
        let hash = fnv1a(&format!("clone_s\0{key}"));
        let symbol = format!("$monk_clone_s_{}_{:016x}", escape_ident(&key), hash);
        self.clone_slices.insert(key, symbol.clone());
        self.enqueue_work(Work::CloneSlice {
            ty: ty.clone(),
            symbol: symbol.clone(),
        });
        symbol
    }
}

fn qbe_type_name(ty: &Ty) -> String {
    format!(":m_{}", type_key(ty))
}

fn extern_scalar_member(ty: &Ty) -> Option<&'static str> {
    match ty {
        Ty::Bool | Ty::Int(Int::U8) => Some("b"),
        Ty::Int(Int::I8) => Some("b"),
        Ty::Int(Int::I16 | Int::U16) => Some("h"),
        Ty::Int(Int::I32 | Int::U32) | Ty::IntLit => Some("w"),
        Ty::Int(Int::I64 | Int::U64) | Ty::Ptr => Some("l"),
        Ty::Float(Float::F32) => Some("s"),
        Ty::Float(Float::F64) => Some("d"),
        _ => None,
    }
}

fn extern_abity(ty: &Ty) -> Option<&'static str> {
    match ty {
        Ty::Bool | Ty::Int(Int::U8) => Some("ub"),
        Ty::Int(Int::I8) => Some("sb"),
        Ty::Int(Int::I16) => Some("sh"),
        Ty::Int(Int::U16) => Some("uh"),
        Ty::Int(Int::I32 | Int::U32) | Ty::IntLit => Some("w"),
        Ty::Int(Int::I64 | Int::U64) | Ty::Ptr => Some("l"),
        Ty::Float(Float::F32) => Some("s"),
        Ty::Float(Float::F64) => Some("d"),
        _ => None,
    }
}

fn extern_c_layout(ty: &Ty, lowerer: &Lowerer) -> Option<Layout> {
    if let Some(layout) = scalar_layout(ty) {
        return Some(layout);
    }
    let Ty::Named(name, args) = ty else {
        return None;
    };
    let def = lowerer.checked.types.get(name)?;
    let TypeShape::Product(fields) = &def.shape else {
        return None;
    };
    let map = def_args(def, args);
    let mut offset = 0u64;
    let mut align = 1u64;
    for (_, field_ty) in fields {
        let field_ty = subst_params(field_ty, &map);
        let layout = extern_c_layout(&field_ty, lowerer)?;
        offset = align_up(offset, layout.align);
        offset += layout.size;
        align = align.max(layout.align);
    }
    Some(Layout {
        size: align_up(offset, align),
        align,
    })
}

fn product_layout(fields: &[(String, Ty)], lowerer: &Lowerer) -> (Layout, Vec<(String, u64, Ty)>) {
    let mut offset = 0u64;
    let mut align = 1u64;
    let mut out = Vec::new();
    for (name, ty) in fields {
        let lay = lowerer.value_layout(ty);
        offset = align_up(offset, lay.align);
        out.push((name.clone(), offset, ty.clone()));
        offset += lay.size;
        align = align.max(lay.align);
    }
    (
        Layout {
            size: align_up(offset, align),
            align,
        },
        out,
    )
}

fn union_payload_layout(payloads: &[Option<Ty>], lowerer: &Lowerer) -> (Layout, u64) {
    let mut max_size = 0u64;
    let mut align = 4u64;
    for payload in payloads.iter().flatten() {
        let lay = lowerer.value_layout(payload);
        max_size = max_size.max(lay.size);
        align = align.max(lay.align);
    }
    let payload_offset = 8;
    let size = align_up(payload_offset + max_size, align);
    (
        Layout {
            size: size.max(8),
            align,
        },
        payload_offset,
    )
}
