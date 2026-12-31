use super::super::*;
use super::FnBuilder;
use crate::check::{Float, Int, Ty};

impl<'m, 'a> FnBuilder<'m, 'a> {
    pub(super) fn lower_expr(&mut self, expr: &Expr) -> Result<Val, String> {
        self.lower_typed(expr, None)
    }

    // Implicit wrappers (e.g. T -> option T) must use the same destination
    // as explicit constructors, including when returning from a branch.
    pub(super) fn lower_typed(&mut self, expr: &Expr, expected: Option<&Ty>) -> Result<Val, String> {
        let result = self.lower_typed_inner(expr, expected);
        at_span(expr.span, result)
    }

    fn lower_typed_inner(&mut self, expr: &Expr, expected: Option<&Ty>) -> Result<Val, String> {
        let saved = self.storage.returning;
        self.storage.returning = self.storage.results.contains(&expr.span);
        let value = self.lower_expr_inner(expr)?;
        let value = match expected {
            Some(ty) if !matches!(value, Val::Void) && !matches!(ty, Ty::Void) => {
                let actual = self.value_ty(expr)?;
                self.coerce_to(value, &actual, ty)?
            }
            _ => value,
        };
        self.storage.returning = saved;
        Ok(value)
    }

    fn lower_expr_inner(&mut self, expr: &Expr) -> Result<Val, String> {
        let ty = self.expr_ty(expr.span)?;
        match &expr.kind {
            ExprKind::Int(value) => self.lower_int(*value, &ty),
            ExprKind::Float(value) => self.lower_float(*value, &ty),
            ExprKind::Str(value) => self.lower_string(value),
            ExprKind::Char(value) => Ok(Val::Word(format!("{}", *value as u32))),
            ExprKind::Bool(value) => Ok(Val::Word(if *value { "1" } else { "0" }.to_string())),
            ExprKind::Null => Ok(Val::Long("0".to_string())),
            ExprKind::Name(name) => self.lower_name(name),
            ExprKind::Field { target, name } => self.lower_field(target, name),
            ExprKind::Variant { name, payload } => self.lower_variant(name, payload, &ty),
            ExprKind::Call { callee, args } => self.lower_call(expr, callee, args),
            ExprKind::ExternCall { name, args } => self.lower_extern_call(name, args),
            ExprKind::Index { target, index } => self.lower_index(target, index),
            ExprKind::Slice { target, start, end } => self.lower_slice(target, start, end),
            ExprKind::Or { value, fallback } => self.lower_or(value, fallback, &ty),
            ExprKind::Fail => Err("`fail` is only valid as `or fail`".to_string()),
            ExprKind::If {
                branches,
                otherwise,
            } => self.lower_if(branches, otherwise.as_ref(), &ty),
            ExprKind::While { cond, body } => self.lower_while(cond, body),
            ExprKind::Match { value, arms } => self.lower_match(value, arms, &ty),
            ExprKind::Region { name, body } => self.lower_region(name.as_deref(), body),
            ExprKind::Subregion { name, body } => self.lower_subregion(name.as_deref(), body, &ty),
            ExprKind::Using { target, body } => self.lower_using(target, body, &ty),
            ExprKind::Fn { params, body } => self.lower_closure_expr(expr, params, body, &ty),
            ExprKind::Type(_) => Err("a type is not a value".to_string()),
            ExprKind::NamedFields(_) => {
                Err("named fields are only valid as a `new` initializer".to_string())
            }
            ExprKind::List(values) => {
                let (Ty::Slice(item) | Ty::Growable(item) | Ty::Array(_, item)) = &ty else {
                    return Err("list literal needs a slice or array type".to_string());
                };
                if matches!(ty, Ty::Growable(_)) {
                    return Err("growable `[..]T` values must be created with `new`".to_string());
                }
                self.lower_slice_literal(values, item.as_ref(), None)
            }
        }
    }

    fn lower_int(&mut self, value: i64, ty: &Ty) -> Result<Val, String> {
        if let Some(q) = scalar_qty(ty) {
            match q {
                QTy::S => return Ok(Val::Single(format!("s_{value}"))),
                QTy::D => return Ok(Val::Double(format!("d_{value}"))),
                QTy::L => return Ok(Val::Long(value.to_string())),
                QTy::W => return Ok(Val::Word(value.to_string())),
                QTy::Handle => unreachable!("handles are not scalar ints"),
            }
        }
        Ok(Val::Word(value.to_string()))
    }

    fn lower_float(&mut self, value: f64, ty: &Ty) -> Result<Val, String> {
        match ty {
            Ty::Float(Float::F32) => Ok(Val::Single(format!("s_{value}"))),
            Ty::Float(Float::F64) => Ok(Val::Double(format!("d_{value}"))),
            _ => Ok(Val::Double(format!("d_{value}"))),
        }
    }

    pub(super) fn lower_string(&mut self, value: &str) -> Result<Val, String> {
        let label = self.md.intern_string(value);
        let len = value.len() as u64;
        let handle = self.stack_handle(len, 1)?;
        if len > 0 {
            let src = self.ptr_reg(&label);
            let harg = self.handle_arg(&handle);
            let args = vec![
                harg,
                "l 0".to_string(),
                format!("l {src}"),
                format!("l {len}"),
            ];
            self.call_void("$bamm_handle_write", &args);
        }
        let slot = self.make_slice_header(&handle, "0", &len.to_string());
        Ok(Val::Slice(slot))
    }

    fn lower_name(&mut self, name: &str) -> Result<Val, String> {
        if let Some(v) = self.load_name(name)? {
            return Ok(v);
        }
        if let Some(ty) = self.md.global_types.get(name).cloned() {
            let ty = self.resolve_ty(&ty)?;
            let sym = self.md.global_syms[name].clone();
            let ptr = self.ptr_reg(&sym);
            return self.load_from_ptr(&ptr, 0, &ty);
        }
        if self.md.fn_items.contains_key(name) {
            let sym = self.md.ensure_top_fn(name, self.subst.clone());
            let t = self.b.temp();
            self.b.emit(format!("{t} =l copy {sym}"));
            return Ok(Val::Long(t));
        }
        Err(format!("unknown name `{name}` at lowering"))
    }

    fn lower_field(&mut self, target: &Expr, name: &str) -> Result<Val, String> {
        let target_ty = self.expr_ty(target.span)?;
        let val = self.lower_expr(target)?;
        let handle = self.ptr_reg(val.str());
        let (offset, field_ty) = self
            .md
            .field_type_offset(&target_ty, name)
            .ok_or_else(|| format!("no field `{name}` on {target_ty}"))?;
        self.read_from_handle(&handle, offset, &field_ty)
    }

    fn lower_index(&mut self, target: &Expr, index: &Expr) -> Result<Val, String> {
        let target_ty = self.expr_ty(target.span)?;
        if self.md.table_args(&target_ty).is_some() {
            return self.lower_table_index(target, index);
        }
        let elem_ty = match target_ty {
            Ty::Slice(item) | Ty::Growable(item) | Ty::Array(_, item) => *item,
            other => return Err(format!("cannot index {other}")),
        };
        let slice_val = self.lower_expr(target)?;
        let index_val = self.lower_expr(index)?;
        let index_ty = self.expr_ty(index.span)?;
        let index_l = self.to_size_l(index_val, &index_ty)?;
        let ptr = self.slice_at_pointer(&slice_val, &elem_ty, &index_l)?;
        self.load_from_ptr(&ptr, 0, &elem_ty)
    }

    fn lower_table_index(&mut self, target: &Expr, index: &Expr) -> Result<Val, String> {
        let table_ty = self.expr_ty(target.span)?;
        let (key_ty, val_ty) = self
            .md
            .table_args(&table_ty)
            .ok_or_else(|| format!("{table_ty} is not a table"))?;
        let (keys_off, keys_ty) = self
            .md
            .field_type_offset(&table_ty, "keys")
            .ok_or_else(|| format!("missing keys field on {table_ty}"))?;
        let (values_off, values_ty) = self
            .md
            .field_type_offset(&table_ty, "values")
            .ok_or_else(|| format!("missing values field on {table_ty}"))?;
        let table_val = self.lower_expr(target)?;
        let handle = self.ptr_reg(table_val.str());
        let key_val = self.lower_expr(index)?;
        let key_actual = self.expr_ty(index.span)?;
        let key_val = self.coerce_to(key_val, &key_actual, &key_ty)?;
        let keys = self.read_from_handle(&handle, keys_off, &keys_ty)?;
        let values = self.read_from_handle(&handle, values_off, &values_ty)?;
        let keys_ptr = match &keys {
            Val::Slice(p) => self.ptr_reg(p),
            _ => return Err("table keys is not a slice".to_string()),
        };
        let values_ptr = match &values {
            Val::Slice(p) => self.ptr_reg(p),
            _ => return Err("table values is not a slice".to_string()),
        };
        let key_lay = self.md.value_layout(&key_ty);
        let key_size = key_lay.size.max(1);
        let (key_ptr, key_kind) = if is_slice_like(&key_ty) {
            match &key_val {
                Val::Slice(p) => (self.ptr_reg(p), 1),
                _ => return Err("expected slice table key".to_string()),
            }
        } else {
            let slot = self.alloc_slot(key_size);
            self.store_to_ptr(&slot, 0, &key_ty, &key_val)?;
            (self.ptr_reg(&slot), 0)
        };
        let idx = self.call_l(
            "$bamm_table_find",
            &[
                format!("l {keys_ptr}"),
                format!("l {key_size}"),
                format!("w {key_kind}"),
                format!("l {key_ptr}"),
            ],
        );
        let keys_len = self.load_raw_l(&keys_ptr, 24);
        let found = self.b.temp();
        self.b.emit(format!("{found} =w csltl {idx}, {keys_len}"));
        let option_ty = Ty::Option(Box::new(val_ty.clone()));
        let info = self
            .md
            .agg_info(&option_ty)
            .ok_or_else(|| format!("missing option layout for {option_ty}"))?;
        let val_lay = self.md.value_layout(&val_ty);
        let val_size = val_lay.size.max(1);
        let some = self.b.label("table_some");
        let done = self.b.label("table_read_done");
        if self.md.is_unboxed_option(&option_ty) {
            let out_slot = self.alloc_slot(16);
            self.zero_slot(&out_slot, 16);
            self.b.branch(&found, &some, &done);
            self.b.start_label(&some);
            let elem_ptr = self.call_l(
                "$bamm_slice_at",
                &[
                    format!("l {values_ptr}"),
                    format!("l {val_size}"),
                    format!("l {idx}"),
                ],
            );
            let v = self.load_from_ptr(&elem_ptr, 0, &val_ty)?;
            self.store_to_ptr(&out_slot, 0, &option_ty, &v)?;
            self.b.jump(&done);
            self.b.start_label(&done);
            return self.load_from_ptr(&out_slot, 0, &option_ty);
        }
        let out_handle = self.stack_handle(info.layout.size, info.layout.align)?;
        let buf = self.alloc_slot(info.layout.size);
        self.zero_slot(&buf, info.layout.size);
        self.b.branch(&found, &some, &done);
        self.b.start_label(&some);
        let elem_ptr = self.call_l(
            "$bamm_slice_at",
            &[
                format!("l {values_ptr}"),
                format!("l {val_size}"),
                format!("l {idx}"),
            ],
        );
        let v = self.load_from_ptr(&elem_ptr, 0, &val_ty)?;
        self.store_to_ptr(
            &buf,
            info.tag_offset,
            &Ty::Int(Int::U32),
            &Val::Word("1".to_string()),
        )?;
        self.store_to_ptr(&buf, info.payload_offset, &val_ty, &v)?;
        self.b.jump(&done);
        self.b.start_label(&done);
        self.write_bytes_to_handle(&out_handle, 0, &buf, info.layout.size);
        Ok(Val::Handle(out_handle))
    }

    fn lower_slice(
        &mut self,
        target: &Expr,
        start: &Option<Box<Expr>>,
        end: &Option<Box<Expr>>,
    ) -> Result<Val, String> {
        let slice_val = self.lower_expr(target)?;
        let slice_ptr = match &slice_val {
            Val::Slice(p) => self.ptr_reg(p),
            _ => return Err("cannot slice non-slice".to_string()),
        };
        let start_l = if let Some(expr) = start {
            let val = self.lower_expr(expr)?;
            let ty = self.expr_ty(expr.span)?;
            self.to_size_l(val, &ty)?
        } else {
            "0".to_string()
        };
        let end_l = if let Some(expr) = end {
            let val = self.lower_expr(expr)?;
            let ty = self.expr_ty(expr.span)?;
            self.to_size_l(val, &ty)?
        } else {
            self.load_raw_l(&slice_ptr, 24)
        };
        let out = self.alloc_slot(32);
        let args = vec![
            format!("l {slice_ptr}"),
            format!("l {start_l}"),
            format!("l {end_l}"),
            format!("l {out}"),
        ];
        self.call_void("$bamm_slice_sub", &args);
        Ok(Val::Slice(out))
    }

    fn lower_variant(&mut self, name: &str, payload: &[Expr], ty: &Ty) -> Result<Val, String> {
        if self.md.is_unboxed_option(ty) {
            let Ty::Option(item) = ty else {
                unreachable!();
            };
            return match name {
                "none" => Ok(self.zero_handle_val()),
                "some" => {
                    let expr = payload
                        .first()
                        .ok_or_else(|| "`.some` needs a payload".to_string())?;
                    let val = self.lower_expr(expr)?;
                    let vt = self.expr_ty(expr.span)?;
                    self.coerce_to(val, &vt, item)
                }
                other => Err(format!("type {ty} has no variant `.{other}`")),
            };
        }
        let info = self
            .md
            .agg_info(ty)
            .ok_or_else(|| format!("{ty} is not a union or enum"))?;
        let idx = info
            .variants
            .iter()
            .position(|(n, _)| n == name)
            .ok_or_else(|| format!("type {ty} has no variant `.{name}`"))?;
        let payload_ty = info.variants[idx].1.clone();
        let payload_val = if let (Some(pt), Some(expr)) = (payload_ty.clone(), payload.first()) {
            let val = self.lower_expr(expr)?;
            let vt = self.expr_ty(expr.span)?;
            Some(self.coerce_to(val, &vt, &pt)?)
        } else {
            None
        };
        let handle = self.stack_handle(info.layout.size, info.layout.align)?;
        let buf = self.alloc_slot(info.layout.size);
        let tag_val = Val::Word(format!("{idx}"));
        self.store_to_ptr(&buf, info.tag_offset, &Ty::Int(Int::U32), &tag_val)?;
        if let (Some(pt), Some(pv)) = (payload_ty, payload_val) {
            self.store_to_ptr(&buf, info.payload_offset, &pt, &pv)?;
        }
        self.write_bytes_to_handle(&handle, 0, &buf, info.layout.size);
        Ok(Val::Handle(handle))
    }

    pub(super) fn coerce_to(&mut self, val: Val, from: &Ty, to: &Ty) -> Result<Val, String> {
        if matches!(from, Ty::Void) || matches!(to, Ty::Void) {
            return Ok(val);
        }
        if from == to {
            return Ok(val);
        }
        if self.md.is_unboxed_option(to) {
            if let Ty::Option(inner) = to {
                if !matches!(from, Ty::Option(_)) {
                    return self.coerce_to(val, from, inner);
                }
            }
        }
        if let Ty::Option(inner) = to {
            if !matches!(from, Ty::Option(_)) {
                let payload = self.coerce_to(val, from, inner)?;
                let info = self
                    .md
                    .agg_info(to)
                    .ok_or_else(|| format!("missing option layout for {to}"))?;
                let handle = self.stack_handle(info.layout.size, info.layout.align)?;
                let buf = self.alloc_slot(info.layout.size);
                let tag = Val::Word("1".to_string());
                self.store_to_ptr(&buf, info.tag_offset, &Ty::Int(Int::U32), &tag)?;
                self.store_to_ptr(&buf, info.payload_offset, inner, &payload)?;
                self.write_bytes_to_handle(&handle, 0, &buf, info.layout.size);
                return Ok(Val::Handle(handle));
            }
        }
        if is_scalar(from) && is_scalar(to) {
            return self.convert_scalar(val, from, to);
        }
        Ok(val)
    }

    pub(super) fn to_size_l(&mut self, val: Val, ty: &Ty) -> Result<String, String> {
        let v = self.coerce_to(val, ty, &Ty::Int(Int::U64))?;
        match v {
            Val::Long(s) => Ok(s),
            Val::Word(s) => {
                let l = self.b.temp();
                if is_unsigned_int(ty) || matches!(ty, Ty::Bool) {
                    self.b.emit(format!("{l} =l extuw {s}"));
                } else {
                    self.b.emit(format!("{l} =l extsw {s}"));
                }
                Ok(l)
            }
            _ => Err(format!("expected integer for size, found {ty}")),
        }
    }

    pub(super) fn ensure_word(&mut self, val: &Val) -> String {
        match val {
            Val::Word(s) => {
                if s.starts_with('%') {
                    s.clone()
                } else {
                    let t = self.b.temp();
                    self.b.emit(format!("{t} =w copy {s}"));
                    t
                }
            }
            Val::Long(s) => {
                let t = self.b.temp();
                self.b.emit(format!("{t} =w copy {s}"));
                t
            }
            _ => val.str().to_string(),
        }
    }

    fn canonicalize_word(&mut self, word: String, ty: &Ty) -> String {
        if !matches!(ty, Ty::Int(_)) {
            return word;
        }
        if int_bits(ty) >= 32 {
            return word;
        }
        let op = match ty {
            Ty::Int(Int::I8) => "extsb",
            Ty::Int(Int::U8) => "extub",
            Ty::Int(Int::I16) => "extsh",
            Ty::Int(Int::U16) => "extuh",
            _ => return word,
        };
        let t = self.b.temp();
        self.b.emit(format!("{t} =w {op} {word}"));
        t
    }

    fn extend_word_to_32(&mut self, word: String, from: &Ty) -> String {
        match from {
            Ty::Int(Int::I8) => {
                let t = self.b.temp();
                self.b.emit(format!("{t} =w extsb {word}"));
                t
            }
            Ty::Int(Int::U8) => {
                let t = self.b.temp();
                self.b.emit(format!("{t} =w extub {word}"));
                t
            }
            Ty::Int(Int::I16) => {
                let t = self.b.temp();
                self.b.emit(format!("{t} =w extsh {word}"));
                t
            }
            Ty::Int(Int::U16) => {
                let t = self.b.temp();
                self.b.emit(format!("{t} =w extuh {word}"));
                t
            }
            _ => word,
        }
    }

    fn extend_word_to_long(&mut self, word: String, signed: bool) -> String {
        let t = self.b.temp();
        if signed {
            self.b.emit(format!("{t} =l extsw {word}"));
        } else {
            self.b.emit(format!("{t} =l extuw {word}"));
        }
        t
    }

    pub(super) fn convert_scalar(&mut self, val: Val, from: &Ty, to: &Ty) -> Result<Val, String> {
        let from = if matches!(from, Ty::IntLit) {
            &Ty::Int(Int::I32)
        } else {
            from
        };
        let to = if matches!(to, Ty::IntLit) {
            &Ty::Int(Int::I32)
        } else {
            to
        };
        let val_q = val.qty();
        if from == to && (val_q.is_none() || val_q == scalar_qty(to)) {
            return Ok(val);
        }
        if matches!(to, Ty::Bool) {
            if let Ty::Float(f) = from {
                let (zero, suffix) = match f {
                    Float::F32 => ("s_0.0", "s"),
                    Float::F64 => ("d_0.0", "d"),
                };
                let t = self.b.temp();
                self.b
                    .emit(format!("{t} =w cne{suffix} {}, {zero}", val.str()));
                return Ok(Val::Word(t));
            }
            let w = self.ensure_word(&val);
            let t = self.b.temp();
            self.b.emit(format!("{t} =w cnew {w}, 0"));
            return Ok(Val::Word(t));
        }
        if matches!(to, Ty::Float(_)) {
            let out_q = scalar_qty(to).unwrap();
            if let Ty::Float(_) = from {
                let from_q = scalar_qty(from).unwrap();
                match (from_q, out_q) {
                    (QTy::S, QTy::D) => {
                        let t = self.b.temp();
                        self.b.emit(format!("{t} =d exts {}", val.str()));
                        return Ok(Val::Double(t));
                    }
                    (QTy::D, QTy::S) => {
                        let t = self.b.temp();
                        self.b.emit(format!("{t} =s truncd {}", val.str()));
                        return Ok(Val::Single(t));
                    }
                    _ => return Ok(val),
                }
            }
            let is_unsigned = matches!(from, Ty::Bool) || is_unsigned_int(from);
            let src_q = scalar_qty(from).unwrap_or(QTy::W);
            let op = match (src_q, is_unsigned) {
                (QTy::W, true) => "uwtof",
                (QTy::W, false) => "swtof",
                (QTy::L, true) => "ultof",
                (QTy::L, false) => "sltof",
                _ => return Err(format!("cannot convert {from} to {to}")),
            };
            let t = self.b.temp();
            self.b
                .emit(format!("{t} ={} {op} {}", out_q.as_str(), val.str()));
            return Ok(Val::typed_qty(&t, out_q));
        }
        if let Some(out_q) = scalar_qty(to) {
            if let Ty::Float(f) = from {
                let signed = is_signed_int(to);
                let op = match (f, signed) {
                    (Float::F32, true) => "stosi",
                    (Float::F32, false) => "stoui",
                    (Float::F64, true) => "dtosi",
                    (Float::F64, false) => "dtoui",
                };
                let t = self.b.temp();
                self.b
                    .emit(format!("{t} ={} {op} {}", out_q.as_str(), val.str()));
                let out = Val::typed_qty(&t, out_q);
                if out_q == QTy::W && int_bits(to) < 32 {
                    let w = self.ensure_word(&out);
                    let c = self.canonicalize_word(w, to);
                    return Ok(Val::Word(c));
                }
                return Ok(out);
            }
            let from_q = val.qty().unwrap_or_else(|| scalar_qty(from).unwrap_or(QTy::W));
            let from_signed = matches!(from, Ty::Int(_)) && is_signed_int(from);
            if matches!(from, Ty::Bool) {
                let out = if out_q == QTy::L {
                    let w = self.ensure_word(&val);
                    Val::Long(self.extend_word_to_long(w, false))
                } else if out_q == QTy::W {
                    let w = self.ensure_word(&val);
                    if int_bits(to) < 32 {
                        let c = self.canonicalize_word(w, to);
                        Val::Word(c)
                    } else {
                        Val::Word(w)
                    }
                } else {
                    return Err(format!("cannot convert {from} to {to}"));
                };
                return Ok(out);
            }
            match (from_q, out_q) {
                (QTy::W, QTy::W) => {
                    let w = self.ensure_word(&val);
                    let w = if int_bits(from) < 32 {
                        self.extend_word_to_32(w, from)
                    } else {
                        w
                    };
                    if int_bits(to) < 32 {
                        let c = self.canonicalize_word(w, to);
                        Ok(Val::Word(c))
                    } else {
                        Ok(Val::Word(w))
                    }
                }
                (QTy::W, QTy::L) => {
                    if let Val::Word(s) = &val {
                        if !s.starts_with('%') && int_bits(from) == 32 {
                            return Ok(Val::Long(s.clone()));
                        }
                    }
                    let w = self.ensure_word(&val);
                    let w = if int_bits(from) < 32 {
                        self.extend_word_to_32(w, from)
                    } else {
                        w
                    };
                    let l = self.extend_word_to_long(w, from_signed);
                    Ok(Val::Long(l))
                }
                (QTy::L, QTy::W) => {
                    let s = match &val {
                        Val::Long(s) => s.clone(),
                        _ => val.str().to_string(),
                    };
                    let w = self.b.temp();
                    self.b.emit(format!("{w} =w copy {s}"));
                    if int_bits(to) < 32 {
                        let c = self.canonicalize_word(w, to);
                        Ok(Val::Word(c))
                    } else {
                        Ok(Val::Word(w))
                    }
                }
                (QTy::L, QTy::L) => Ok(val),
                _ => Err(format!("cannot convert {from} to {to}")),
            }
        } else {
            Err(format!("cannot convert {from} to {to}"))
        }
    }

    pub(super) fn canonicalize_int_val(&mut self, val: Val, ty: &Ty) -> Val {
        if let Some(QTy::W) = scalar_qty(ty) {
            if is_unsigned_int(ty) || is_signed_int(ty) {
                let w = self.ensure_word(&val);
                let c = self.canonicalize_word(w, ty);
                return Val::Word(c);
            }
        }
        val
    }

    pub(super) fn lower_arith(
        &mut self,
        expr: &Expr,
        name: &str,
        args: &[Expr],
    ) -> Result<Val, String> {
        if args.len() < 2 {
            return Err(format!("`{name}` takes at least 2 arguments"));
        }
        let arg_tys = args
            .iter()
            .map(|arg| self.value_ty(arg))
            .collect::<Result<Vec<_>, _>>()?;
        let result_ty = self.expr_ty(expr.span)?;
        let mut common = None;
        for ty in &arg_tys {
            if is_scalar(ty) {
                if matches!(ty, Ty::Float(_)) && common.is_none() {
                    common = Some(ty.clone());
                } else if !matches!(ty, Ty::Float(_)) {
                    if let Some(existing) = &common {
                        if matches!(existing, Ty::Float(_)) {
                            continue;
                        }
                        if let Ty::Int(a) = existing {
                            if let Ty::Int(b) = ty {
                                if b.bits() > a.bits() {
                                    common = Some(ty.clone());
                                }
                            }
                        }
                    } else {
                        common = Some(ty.clone());
                    }
                }
            }
        }
        let op_ty = match (&common, &result_ty) {
            (Some(Ty::Float(_)), _) => common.clone().unwrap(),
            (_, Ty::Float(_)) => result_ty.clone(),
            (Some(Ty::Int(a)), Ty::Int(b)) if b.bits() < a.bits() => Ty::Int(*a),
            (_, Ty::Int(_)) => result_ty.clone(),
            (Some(ty), _) => ty.clone(),
            (None, _) => Ty::Int(Int::I32),
        };
        let mut vals = Vec::with_capacity(args.len());
        for (arg, ty) in args.iter().zip(arg_tys.iter()) {
            let v = self.lower_expr(arg)?;
            vals.push(self.coerce_to(v, ty, &op_ty)?);
        }
        let q = scalar_qty(&op_ty).ok_or_else(|| format!("non-numeric {op_ty}"))?;
        let mut acc = vals.remove(0);
        let is_float = matches!(op_ty, Ty::Float(_));
        let unsigned = is_unsigned_int(&op_ty);
        for rhs in vals {
            let t = self.b.temp();
            let instr = match name {
                "+" => "add",
                "-" => "sub",
                "*" => "mul",
                "/" => {
                    if is_float {
                        "div"
                    } else if unsigned {
                        "udiv"
                    } else {
                        "div"
                    }
                }
                "%" => {
                    if is_float {
                        return Err("floating point remainder is not supported".to_string());
                    } else if unsigned {
                        "urem"
                    } else {
                        "rem"
                    }
                }
                _ => return Err(format!("unknown arithmetic `{name}`")),
            };
            self.b.emit(format!(
                "{t} ={} {instr} {}, {}",
                q.as_str(),
                acc.str(),
                rhs.str()
            ));
            acc = Val::typed_qty(&t, q);
            if !is_float {
                acc = self.canonicalize_int_val(acc, &op_ty);
            }
        }
        Ok(acc)
    }

    fn comparison_rel(name: &str, unsigned: bool, floating: bool) -> &'static str {
        if floating {
            match name {
                "<" => "lt",
                "<=" => "le",
                ">" => "gt",
                ">=" => "ge",
                "=" => "eq",
                "not=" => "ne",
                _ => "eq",
            }
        } else if unsigned {
            match name {
                "<" => "ult",
                "<=" => "ule",
                ">" => "ugt",
                ">=" => "uge",
                "=" => "eq",
                "not=" => "ne",
                _ => "eq",
            }
        } else {
            match name {
                "<" => "slt",
                "<=" => "sle",
                ">" => "sgt",
                ">=" => "sge",
                "=" => "eq",
                "not=" => "ne",
                _ => "eq",
            }
        }
    }

    fn compare_type(&mut self, left: &Ty, right: &Ty) -> Result<Ty, String> {
        if matches!(left, Ty::Float(_)) || matches!(right, Ty::Float(_)) {
            if matches!(left, Ty::Float(_)) {
                return Ok(left.clone());
            }
            if matches!(right, Ty::Float(_)) {
                return Ok(right.clone());
            }
        }
        if let (Ty::Int(a), Ty::Int(b)) = (left, right) {
            if a.bits() > b.bits() {
                return Ok(left.clone());
            }
            if b.bits() > a.bits() {
                return Ok(right.clone());
            }
            return Ok(left.clone());
        }
        if matches!(left, Ty::IntLit) {
            if matches!(right, Ty::Int(_) | Ty::Float(_)) {
                return Ok(right.clone());
            }
        }
        if matches!(right, Ty::IntLit) {
            if matches!(left, Ty::Int(_) | Ty::Float(_)) {
                return Ok(left.clone());
            }
        }
        if left == right {
            return Ok(left.clone());
        }
        // Handles, strings, and other aggregates compare by their value.
        Ok(left.clone())
    }

    pub(super) fn emit_compare(&mut self, name: &str, left: Val, right: Val, ty: &Ty) -> Result<Val, String> {
        if let Some(q) = scalar_qty(ty) {
            if matches!(ty, Ty::Bool) {
                let a = self.ensure_word(&left);
                let b = self.ensure_word(&right);
                let rel = if name == "not=" { "ne" } else { "eq" };
                let t = self.b.temp();
                self.b.emit(format!("{t} =w c{rel}w {a}, {b}"));
                return Ok(Val::Word(t));
            }
            let floating = matches!(ty, Ty::Float(_));
            let unsigned = is_unsigned_int(ty);
            let rel = Self::comparison_rel(name, unsigned, floating);
            let t = self.b.temp();
            self.b.emit(format!(
                "{t} =w c{rel}{} {}, {}",
                q.as_str(),
                left.str(),
                right.str()
            ));
            return Ok(Val::Word(t));
        }
        if self.md.is_runtime_handle(ty) {
            let a = self.ptr_reg(left.str());
            let b = self.ptr_reg(right.str());
            let a0 = self.load_raw_l(&a, 0);
            let b0 = self.load_raw_l(&b, 0);
            let a1 = self.load_raw_l(&a, 8);
            let b1 = self.load_raw_l(&b, 8);
            let e0 = self.b.temp();
            self.b.emit(format!("{e0} =w ceql {a0}, {b0}"));
            let e1 = self.b.temp();
            self.b.emit(format!("{e1} =w ceql {a1}, {b1}"));
            let eq = self.b.temp();
            self.b.emit(format!("{eq} =w and {e0}, {e1}"));
            if name == "not=" {
                let ne = self.b.temp();
                self.b.emit(format!("{ne} =w xor {eq}, 1"));
                return Ok(Val::Word(ne));
            }
            return Ok(Val::Word(eq));
        }
        let a = self.ptr_reg(left.str());
        let b = self.ptr_reg(right.str());
        let rel = if name == "not=" { "ne" } else { "eq" };
        let t = self.b.temp();
        self.b.emit(format!("{t} =w c{rel}l {a}, {b}"));
        Ok(Val::Word(t))
    }

    pub(super) fn lower_compare(&mut self, name: &str, args: &[Expr]) -> Result<Val, String> {
        if args.len() < 2 {
            return Err(format!("`{name}` takes at least 2 arguments"));
        }
        if args.len() == 2 {
            let lt = self.value_ty(&args[0])?;
            let rt = self.value_ty(&args[1])?;
            let ct = self.compare_type(&lt, &rt)?;
            let lv = self.lower_expr(&args[0])?;
            let rv = self.lower_expr(&args[1])?;
            let lv = self.coerce_to(lv, &lt, &ct)?;
            let rv = self.coerce_to(rv, &rt, &ct)?;
            return self.emit_compare(name, lv, rv, &ct);
        }
        let mut prev_val = self.lower_expr(&args[0])?;
        let mut prev_ty = self.value_ty(&args[0])?;
        let mut result: Option<Val> = None;
        for arg in &args[1..] {
            let rt = self.value_ty(arg)?;
            let ct = self.compare_type(&prev_ty, &rt)?;
            let lv = self.coerce_to(prev_val.clone(), &prev_ty, &ct)?;
            let rv = self.lower_expr(arg)?;
            let rv_cmp = self.coerce_to(rv.clone(), &rt, &ct)?;
            let cmp = self.emit_compare(name, lv, rv_cmp, &ct)?;
            result = Some(match result {
                None => cmp,
                Some(acc) => {
                    let a = self.ensure_word(&acc);
                    let b = self.ensure_word(&cmp);
                    let t = self.b.temp();
                    self.b.emit(format!("{t} =w and {a}, {b}"));
                    Val::Word(t)
                }
            });
            prev_val = rv;
            prev_ty = rt;
        }
        Ok(result.unwrap())
    }

    pub(super) fn lower_equality(&mut self, name: &str, args: &[Expr]) -> Result<Val, String> {
        if args.len() < 2 {
            return Err(format!("`{name}` takes at least 2 arguments"));
        }
        let mut result: Option<Val> = None;
        let mut prev_val = self.lower_expr(&args[0])?;
        let mut prev_ty = self.value_ty(&args[0])?;
        for arg in &args[1..] {
            let rt = self.value_ty(arg)?;
            let ct = self.compare_type(&prev_ty, &rt)?;
            let lv = self.coerce_to(prev_val.clone(), &prev_ty, &ct)?;
            let rv = self.lower_expr(arg)?;
            let rv_cmp = self.coerce_to(rv.clone(), &rt, &ct)?;
            let cmp = self.emit_compare(name, lv, rv_cmp, &ct)?;
            result = Some(match result {
                None => cmp,
                Some(acc) => {
                    let a = self.ensure_word(&acc);
                    let b = self.ensure_word(&cmp);
                    let t = self.b.temp();
                    self.b.emit(format!("{t} =w and {a}, {b}"));
                    Val::Word(t)
                }
            });
            prev_val = rv;
            prev_ty = rt;
        }
        Ok(result.unwrap())
    }

    pub(super) fn lower_bool_op(&mut self, name: &str, args: &[Expr]) -> Result<Val, String> {
        if args.len() < 2 {
            return Err(format!("`{name}` takes at least 2 arguments"));
        }
        let result_slot = self.alloc_slot(8);
        let end = self.b.label("bool_end");
        let short = self.b.label("bool_short");
        for (i, arg) in args.iter().enumerate() {
            let val = self.lower_expr(arg)?;
            let w = self.ensure_word(&val);
            if i + 1 == args.len() {
                let result = if name == "and" {
                    w
                } else {
                    let t = self.b.temp();
                    self.b.emit(format!("{t} =w cnew {w}, 0"));
                    t
                };
                let t = self.b.temp();
                if name == "and" {
                    self.b.emit(format!("{t} =w cnew {result}, 0"));
                } else {
                    self.b.emit(format!("{t} =w copy {result}"));
                }
                self.b.emit(format!("storew {t}, {result_slot}"));
                self.b.jump(&end);
                if name == "and" {
                    // ensure final bool is normalized 0/1
                }
            } else {
                let next = self.b.label("bool_next");
                if name == "and" {
                    self.b.branch(&w, &next, &short);
                } else {
                    self.b.branch(&w, &short, &next);
                }
                self.b.start_label(&next);
            }
        }
        self.b.start_label(&short);
        let short_val = if name == "and" { "0" } else { "1" };
        self.b.emit(format!("storew {short_val}, {result_slot}"));
        self.b.jump(&end);
        self.b.start_label(&end);
        let t = self.b.temp();
        self.b.emit(format!("{t} =w loadw {result_slot}"));
        // normalize to 0/1
        let n = self.b.temp();
        self.b.emit(format!("{n} =w cnew {t}, 0"));
        Ok(Val::Word(n))
    }

    pub(super) fn lower_not(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 1 {
            return Err("`not` takes 1 argument".to_string());
        }
        let val = self.lower_expr(&args[0])?;
        let w = self.ensure_word(&val);
        let t = self.b.temp();
        self.b.emit(format!("{t} =w xor {w}, 1"));
        Ok(Val::Word(t))
    }

    pub(super) fn lower_len(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 1 {
            return Err("`len` takes 1 argument".to_string());
        }
        let arg_ty = self.expr_ty(args[0].span)?;
        let val = self.lower_expr(&args[0])?;
        if self.md.table_args(&arg_ty).is_some() {
            let handle = self.ptr_reg(val.str());
            let (keys_off, keys_ty) = self
                .md
                .field_type_offset(&arg_ty, "keys")
                .ok_or_else(|| format!("missing keys field on {arg_ty}"))?;
            let keys = self.read_from_handle(&handle, keys_off, &keys_ty)?;
            let ptr = match &keys {
                Val::Slice(p) => self.ptr_reg(p),
                _ => return Err("table keys is not a slice".to_string()),
            };
            let r = self.call_l("$bamm_slice_len", &[format!("l {ptr}")]);
            return Ok(Val::Long(r));
        }
        let ptr = match &val {
            Val::Slice(p) => self.ptr_reg(p),
            _ => return Err("`len` needs a slice".to_string()),
        };
        let r = self.call_l("$bamm_slice_len", &[format!("l {ptr}")]);
        Ok(Val::Long(r))
    }
}
