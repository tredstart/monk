use std::cell::RefCell;
use std::rc::Rc;

use monk::ast::*;
use monk::check::{Float, Int, Ty};

#[derive(Clone, Copy, Debug)]
pub struct IntVal {
    pub v: i128,
    pub signed: bool,
    pub bits: u32,
}

impl IntVal {
    pub fn new(v: i128, signed: bool, bits: u32) -> Self {
        Self {
            v: normalize(v, signed, bits),
            signed,
            bits,
        }
    }

    pub fn lit(v: i64) -> Self {
        Self::new(v as i128, true, 32)
    }

    pub fn from_ty(ty: &Ty, v: i128) -> Self {
        match ty {
            Ty::Int(Int::I8) => Self::new(v, true, 8),
            Ty::Int(Int::I16) => Self::new(v, true, 16),
            Ty::Int(Int::I32) | Ty::IntLit => Self::new(v, true, 32),
            Ty::Int(Int::I64) => Self::new(v, true, 64),
            Ty::Int(Int::U8) => Self::new(v, false, 8),
            Ty::Int(Int::U16) => Self::new(v, false, 16),
            Ty::Int(Int::U32) => Self::new(v, false, 32),
            Ty::Int(Int::U64) => Self::new(v, false, 64),
            _ => Self::new(v, true, 32),
        }
    }
}

fn normalize(v: i128, signed: bool, bits: u32) -> i128 {
    let mask = if bits >= 128 { u128::MAX } else { (1u128 << bits) - 1 };
    let raw = (v as u128) & mask;
    if signed && bits > 0 && (raw & (1u128 << (bits - 1))) != 0 {
        (raw as i128) - (1i128 << bits)
    } else {
        raw as i128
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FloatVal {
    pub v: f64,
    pub is_f32: bool,
}

impl FloatVal {
    pub fn new(v: f64, is_f32: bool) -> Self {
        let v = if is_f32 { v as f32 as f64 } else { v };
        Self { v, is_f32 }
    }

    pub fn from_ty(ty: &Ty, v: f64) -> Self {
        let is_f32 = matches!(ty, Ty::Float(Float::F32));
        Self::new(v, is_f32)
    }
}

#[derive(Clone)]
pub struct ClosureVal {
    pub params: Vec<Param>,
    pub body: Block,
    pub captured: Vec<(String, Val)>,
    pub ty: Ty,
}

#[derive(Clone)]
pub enum Val {
    Void,
    Bool(bool),
    Int(IntVal),
    Float(FloatVal),
    Seq {
        items: Rc<RefCell<Vec<Val>>>,
        start: usize,
        len: usize,
    },
    Grow(Rc<RefCell<Vec<Val>>>),
    Product {
        name: String,
        args: Vec<Ty>,
        fields: Rc<RefCell<Vec<Val>>>,
    },
    Variant {
        name: String,
        payload: Option<Box<Val>>,
    },
    Table(Rc<RefCell<Vec<(Val, Val)>>>),
    FnRef(String),
    Closure(Rc<ClosureVal>),
}

impl Val {
    pub fn seq(vals: Vec<Val>) -> Val {
        let len = vals.len();
        Val::Seq {
            items: Rc::new(RefCell::new(vals)),
            start: 0,
            len,
        }
    }

    pub fn grow(vals: Vec<Val>) -> Val {
        Val::Grow(Rc::new(RefCell::new(vals)))
    }

    pub fn bool(v: bool) -> Val {
        Val::Bool(v)
    }

    pub fn is_void(&self) -> bool {
        matches!(self, Val::Void)
    }

    pub fn as_bool(&self) -> bool {
        match self {
            Val::Bool(v) => *v,
            Val::Int(i) => i.v != 0,
            Val::Float(f) => f.v != 0.0,
            _ => false,
        }
    }

    pub fn as_int(&self) -> IntVal {
        match self {
            Val::Int(i) => *i,
            Val::Bool(v) => IntVal::new(*v as i128, false, 1),
            _ => IntVal::lit(0),
        }
    }
}

pub fn copy_val(v: &Val) -> Val {
    match v {
        Val::Product { name, args, fields } => Val::Product {
            name: name.clone(),
            args: args.clone(),
            fields: Rc::new(RefCell::new(fields.borrow().clone())),
        },
        Val::Variant { name, payload } => Val::Variant {
            name: name.clone(),
            payload: payload.as_ref().map(|p| Box::new((**p).clone())),
        },
        Val::Table(entries) => Val::Table(Rc::new(RefCell::new(entries.borrow().clone()))),
        other => other.clone(),
    }
}

pub fn clone_shallow(v: &Val) -> Val {
    v.clone()
}

pub fn clone_deep(v: &Val) -> Val {
    match v {
        Val::Void => Val::Void,
        Val::Bool(b) => Val::Bool(*b),
        Val::Int(i) => Val::Int(*i),
        Val::Float(f) => Val::Float(*f),
        Val::Seq { items, start, len } => {
            let vals: Vec<Val> = items.borrow()[*start..*start + *len]
                .iter()
                .map(clone_deep)
                .collect();
            Val::seq(vals)
        }
        Val::Grow(items) => {
            let vals: Vec<Val> = items.borrow().iter().map(clone_deep).collect();
            Val::grow(vals)
        }
        Val::Product { name, args, fields } => Val::Product {
            name: name.clone(),
            args: args.clone(),
            fields: Rc::new(RefCell::new(
                fields.borrow().iter().map(clone_deep).collect(),
            )),
        },
        Val::Variant { name, payload } => Val::Variant {
            name: name.clone(),
            payload: payload
                .as_ref()
                .map(|p| Box::new(clone_deep(p))),
        },
        Val::Table(entries) => {
            let vals: Vec<(Val, Val)> = entries
                .borrow()
                .iter()
                .map(|(k, v)| (clone_deep(k), clone_deep(v)))
                .collect();
            Val::Table(Rc::new(RefCell::new(vals)))
        }
        Val::FnRef(name) => Val::FnRef(name.clone()),
        Val::Closure(c) => Val::Closure(c.clone()),
    }
}

pub fn seq_len(v: &Val) -> usize {
    match v {
        Val::Seq { len, .. } => *len,
        Val::Grow(items) => items.borrow().len(),
        _ => 0,
    }
}

pub fn seq_get(v: &Val, index: usize) -> Val {
    match v {
        Val::Seq { items, start, len } => {
            if index < *len {
                items.borrow()[*start + index].clone()
            } else {
                Val::Void
            }
        }
        Val::Grow(items) => {
            let b = items.borrow();
            b.get(index).cloned().unwrap_or(Val::Void)
        }
        _ => Val::Void,
    }
}

pub fn seq_set(v: &Val, index: usize, value: Val) {
    match v {
        Val::Seq { items, start, len } => {
            if index < *len {
                items.borrow_mut()[*start + index] = value;
            }
        }
        Val::Grow(items) => {
            let mut b = items.borrow_mut();
            if index < b.len() {
                b[index] = value;
            }
        }
        _ => {}
    }
}

pub fn seq_append(v: &Val, value: Val) {
    if let Val::Grow(items) = v {
        items.borrow_mut().push(value);
    }
}

pub fn key_eq(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Bool(x), Val::Bool(y)) => x == y,
        (Val::Int(x), Val::Int(y)) => x.v == y.v,
        (Val::Float(x), Val::Float(y)) => x.v == y.v,
        (Val::Seq { .. }, Val::Seq { .. })
        | (Val::Grow(_), Val::Grow(_)) => {
            let n = seq_len(a);
            if n != seq_len(b) {
                return false;
            }
            (0..n).all(|i| key_eq(&seq_get(a, i), &seq_get(b, i)))
        }
        (Val::Seq { .. }, Val::Grow(_))
        | (Val::Grow(_), Val::Seq { .. }) => {
            let n = seq_len(a);
            if n != seq_len(b) {
                return false;
            }
            (0..n).all(|i| key_eq(&seq_get(a, i), &seq_get(b, i)))
        }
        _ => false,
    }
}

pub fn int_bits(v: &Val) -> Option<u128> {
    match v {
        Val::Int(i) => Some(i.v as u128),
        _ => None,
    }
}

pub fn format_float(v: f64) -> String {
    if v.is_nan() {
        return "nan".to_string();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf".to_string() } else { "inf".to_string() };
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0".to_string() } else { "0".to_string() };
    }
    // printf("%g", v) uses 6 significant digits and switches to exponent
    // form when the decimal exponent is < -4 or >= 6.
    let exp = v.abs().log10().floor() as i32;
    let use_exp = exp < -4 || exp >= 6;
    if use_exp {
        let text = format!("{:.*e}", 5, v);
        let (mant, e) = text.split_once('e').unwrap();
        let mant = if mant.contains('.') {
            mant.trim_end_matches('0').trim_end_matches('.')
        } else {
            mant
        };
        let e: i32 = e.parse().unwrap();
        format!("{mant}e{e:+03}")
    } else {
        let prec = (5 - exp).max(0) as usize;
        let mut text = format!("{:.*}", prec, v);
        if text.contains('.') {
            while text.ends_with('0') {
                text.pop();
            }
            if text.ends_with('.') {
                text.pop();
            }
        }
        text
    }
}

pub fn char_byte(ch: char) -> u8 {
    if ch.is_ascii() {
        ch as u8
    } else {
        let mut buf = [0u8; 4];
        let encoded = ch.encode_utf8(&mut buf);
        encoded.as_bytes()[0]
    }
}

pub fn type_expr_to_string(te: &TypeExpr) -> String {
    match &te.kind {
        TypeExprKind::Name(name) => name.clone(),
        TypeExprKind::Slice(inner) => format!("[]{}", type_expr_to_string(inner)),
        TypeExprKind::Growable(inner) => format!("[..]{}", type_expr_to_string(inner)),
        TypeExprKind::Fixed { len, elem } => {
            format!("[{len}]{}", type_expr_to_string(elem))
        }
        TypeExprKind::Apply { name, args } => {
            let mut out = format!("({name}");
            for arg in args {
                out.push(' ');
                out.push_str(&type_expr_to_string(arg));
            }
            out.push(')');
            out
        }
    }
}

pub fn is_byte_slice(ty: &Ty) -> bool {
    match ty {
        Ty::Slice(inner) | Ty::Growable(inner) | Ty::Array(_, inner) => {
            matches!(**inner, Ty::Int(Int::U8))
        }
        _ => false,
    }
}
