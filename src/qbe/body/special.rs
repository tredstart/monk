use std::collections::HashSet;

use super::super::*;
use super::FnBuilder;
use crate::check::{Float, Int, Ty};
use crate::template::{parse_template, TemplatePart};

enum FormatPiece {
    Static(String, u64),
    Value(Ty, Val),
}

impl<'m, 'a> FnBuilder<'m, 'a> {
    pub(super) fn lower_call(
        &mut self,
        expr: &Expr,
        callee: &Expr,
        args: &[Expr],
    ) -> Result<Val, String> {
        if matches!(callee.kind, ExprKind::Type(_)) {
            let ty = self.expr_ty(expr.span)?;
            return self.lower_array_constructor(expr, args, &ty);
        }
        if let ExprKind::Name(name) = &callee.kind {
            match name.as_str() {
                "new" => return self.lower_new(expr, args),
                "print" => return self.lower_print(false, args),
                "println" => return self.lower_print(true, args),
                "format" => return self.lower_format(args),
                "abs" | "min" | "max" | "clamp" | "mod" => {
                    return self.lower_numeric_builtin(expr, name, args)
                }
                "copy" => return self.lower_copy(args),
                "clone" => return self.lower_clone(args),
                "transmute" => return self.lower_transmute(args),
                "transmute/deep" => return self.lower_transmute_deep(args),
                "cstr" => return self.lower_cstr(args),
                "ffi-copy" => return self.lower_ffi_copy(args),
                "invalidate" => return self.lower_invalidate(args),
                "escape" => return self.lower_escape(args),
                "append" => return self.lower_append(args),
                "map" => return self.lower_map(expr, args),
                "table-entries" => return self.lower_table_entries(args),
                "as" => return self.lower_as(expr, args),
                "len" => return self.lower_len(args),
                "+" | "-" | "*" | "/" | "%" => return self.lower_arith(name, args),
                "<" | "<=" | ">" | ">=" => return self.lower_compare(name, args),
                "=" | "not=" => return self.lower_equality(name, args),
                "and" | "or" => return self.lower_bool_op(name, args),
                "not" => return self.lower_not(args),
                _ => {}
            }
            let shadowed = self.lookup_local(name).is_some() || self.lookup_capture(name).is_some();
            if !shadowed {
                if self.md.fn_items.contains_key(name) {
                    return self.lower_direct_call(expr, name, args);
                }
                if let Some(def) = self.md.checked.types.get(name) {
                    if matches!(def.shape, TypeShape::Product(_)) {
                        let ty = self.expr_ty(expr.span)?;
                        return self.lower_product(name, args, &ty);
                    }
                }
            }
        }
        let info = self.call_info(expr.span)?;
        let callee_ty = info.callee.clone();
        let callee_val = self.lower_expr(callee)?;
        self.lower_indirect_call(callee_val, &callee_ty, &info, args)
    }

    fn lower_direct_call(&mut self, expr: &Expr, name: &str, args: &[Expr]) -> Result<Val, String> {
        let info = self.call_info(expr.span)?;
        let sig = self
            .md
            .checked
            .values
            .get(name)
            .and_then(|v| v.sig.clone())
            .ok_or_else(|| format!("missing signature for `{name}`"))?;
        let mut subst = TypeSubst::default();
        for (param, ty) in &info.type_args {
            subst.params.insert(param.clone(), ty.clone());
        }
        for (id, ty) in &info.generic_args {
            subst.generics.insert(*id, ty.clone());
        }
        let symbol = self.md.ensure_top_fn(name, subst, &sig)?;
        let mut value_args = Vec::new();
        let mut value_index = 0usize;
        for (param, arg) in sig.params.iter().zip(args.iter()) {
            match param {
                ParamTy::Type(_) => {}
                ParamTy::Value(_) => {
                    let expected = info
                        .params
                        .get(value_index)
                        .cloned()
                        .ok_or_else(|| format!("missing argument type for `{name}`"))?;
                    let actual = self.expr_ty(arg.span)?;
                    let val = self.lower_expr(arg)?;
                    let val = self.coerce_to(val, &actual, &expected)?;
                    value_args.push(self.call_arg(&expected, &val));
                    value_index += 1;
                }
            }
        }
        let mut call_args = Vec::new();
        let out_slot = if is_slice_like(&info.ret) {
            let slot = self.alloc_slot(32);
            call_args.push(format!("l {slot}"));
            Some(slot)
        } else {
            None
        };
        for region in sig.required_regions.iter() {
            let id = self.region_id(region)?;
            call_args.push(format!("l {id}"));
        }
        let target = self.target_id();
        call_args.push(format!("l {target}"));
        call_args.extend(value_args);
        let ret_qty = self.call_ret_qty(&info.ret);
        let result = self.emit_call_raw(&symbol, &call_args, ret_qty);
        self.finish_call_result(result, &info.ret, out_slot)
    }

    fn lower_indirect_call(
        &mut self,
        callee_val: Val,
        callee_ty: &Ty,
        info: &CallInfo,
        args: &[Expr],
    ) -> Result<Val, String> {
        let mut call_args = Vec::new();
        let code = match callee_ty {
            Ty::Closure(..) => {
                let record = self.ptr_reg(callee_val.str());
                let code = self.load_raw_l(&record, 0);
                let env = self.load_raw_l(&record, 8);
                call_args.push(format!("env {env}"));
                self.ptr_reg(&code)
            }
            Ty::Fn(..) => self.ptr_reg(callee_val.str()),
            Ty::Named(..) if self.md.fn_alias(callee_ty).is_some() => {
                self.ptr_reg(callee_val.str())
            }
            other => {
                return Err(format!("{other} is not a callable function value"));
            }
        };
        let out_slot = if is_slice_like(&info.ret) {
            let slot = self.alloc_slot(32);
            call_args.push(format!("l {slot}"));
            Some(slot)
        } else {
            None
        };
        let target = self.target_id();
        call_args.push(format!("l {target}"));
        for (index, arg) in args.iter().enumerate() {
            let expected = info
                .params
                .get(index)
                .cloned()
                .ok_or_else(|| "missing argument type for function value".to_string())?;
            let actual = self.expr_ty(arg.span)?;
            let val = self.lower_expr(arg)?;
            let val = self.coerce_to(val, &actual, &expected)?;
            call_args.push(self.call_arg(&expected, &val));
        }
        let ret_qty = self.call_ret_qty(&info.ret);
        let result = self.emit_call_raw(&code, &call_args, ret_qty);
        self.finish_call_result(result, &info.ret, out_slot)
    }

    fn call_arg(&mut self, ty: &Ty, val: &Val) -> String {
        if let Some(q) = scalar_qty(ty) {
            format!("{} {}", q.as_str(), val.str())
        } else if matches!(ty, Ty::Void) {
            String::new()
        } else if self.md.is_runtime_handle(ty) {
            self.handle_arg(val.str())
        } else {
            format!("l {}", val.str())
        }
    }

    fn call_ret_qty(&self, ty: &Ty) -> Option<QTy> {
        if matches!(ty, Ty::Void) || is_slice_like(ty) {
            None
        } else if let Some(q) = scalar_qty(ty) {
            Some(q)
        } else if self.md.is_runtime_handle(ty) {
            Some(QTy::Handle)
        } else {
            Some(QTy::L)
        }
    }

    fn finish_call_result(
        &mut self,
        result: Option<String>,
        ret_ty: &Ty,
        out_slot: Option<String>,
    ) -> Result<Val, String> {
        if matches!(ret_ty, Ty::Void) {
            return Ok(Val::Void);
        }
        if is_slice_like(ret_ty) {
            let slot = out_slot.ok_or_else(|| "missing slice return slot".to_string())?;
            return Ok(Val::Slice(slot));
        }
        let temp = result.ok_or_else(|| "missing call result".to_string())?;
        if let Some(q) = scalar_qty(ret_ty) {
            Ok(Val::typed_qty(&temp, q))
        } else if self.md.is_runtime_handle(ret_ty) {
            Ok(Val::Handle(temp))
        } else {
            Ok(Val::Long(temp))
        }
    }

    fn lower_product(&mut self, name: &str, args: &[Expr], ty: &Ty) -> Result<Val, String> {
        let info = self
            .md
            .agg_info(ty)
            .ok_or_else(|| format!("`{name}` is not a product type"))?;
        if info.fields.len() != args.len() {
            return Err(format!(
                "`{name}` takes {} fields, not {}",
                info.fields.len(),
                args.len()
            ));
        }
        let mut values = Vec::with_capacity(args.len());
        for ((_, _, field_ty), arg) in info.fields.iter().zip(args.iter()) {
            let actual = self.expr_ty(arg.span)?;
            let val = self.lower_expr(arg)?;
            let val = self.coerce_to(val, &actual, field_ty)?;
            values.push((field_ty.clone(), val));
        }
        let handle = self.stack_handle(info.layout.size, info.layout.align);
        let buf = self.alloc_slot(info.layout.size);
        for ((_, offset, _), (field_ty, val)) in info.fields.iter().zip(values.iter()) {
            self.store_to_ptr(&buf, *offset, field_ty, val)?;
        }
        self.write_bytes_to_handle(&handle, 0, &buf, info.layout.size);
        Ok(Val::Handle(handle))
    }

    fn lower_array_constructor(
        &mut self,
        _expr: &Expr,
        args: &[Expr],
        ty: &Ty,
    ) -> Result<Val, String> {
        let Ty::Array(len, item) = ty else {
            return Err(format!("type constructor did not produce a fixed array, found {ty}"));
        };
        if args.is_empty() {
            let mut active = HashSet::new();
            active.insert(type_key(ty));
            return self.stack_array_blank(*len, item, &mut active);
        }
        if args.len() != 1 {
            return Err("fixed array constructor takes at most one value list".to_string());
        }
        let ExprKind::List(values) = &args[0].kind else {
            return Err("fixed array constructor needs a value list".to_string());
        };
        self.lower_slice_literal(values, item, None)
    }

    fn stack_array_blank(
        &mut self,
        len: u64,
        elem_ty: &Ty,
        active: &mut HashSet<String>,
    ) -> Result<Val, String> {
        let elem_lay = self.md.value_layout(elem_ty);
        let elem_size = elem_lay.size.max(1);
        let align = elem_lay.align.max(1);
        let bytes = len.saturating_mul(elem_size);
        let (ptr, handle) = self.stack_storage(bytes, align);
        if !self.needs_blank_init(elem_ty) {
            let mut off = 0;
            while off < bytes {
                let p = self.temp_ptr_offset(&ptr, off);
                self.b.emit(format!("storel 0, {p}"));
                off += 8;
            }
        } else {
            let i_slot = self.alloc_slot(8);
            self.b.emit(format!("storel 0, {i_slot}"));
            let loop_lbl = self.b.label("stack_array_blank_loop");
            let body_lbl = self.b.label("stack_array_blank_body");
            let done_lbl = self.b.label("stack_array_blank_done");
            self.b.start_label(&loop_lbl);
            let i = self.load_raw_l(&i_slot, 0);
            let more = self.b.temp();
            self.b.emit(format!("{more} =w csltl {i}, {len}"));
            self.b.branch(&more, &body_lbl, &done_lbl);
            self.b.start_label(&body_lbl);
            let val = self.stack_blank_value(elem_ty, active)?;
            let offset = self.b.temp();
            self.b.emit(format!("{offset} =l mul {i}, {elem_size}"));
            self.write_to_handle_at(&handle, &offset, elem_ty, &val)?;
            let next = self.b.temp();
            self.b.emit(format!("{next} =l add {i}, 1"));
            let i_ptr = self.ptr_reg(&i_slot);
            self.b.emit(format!("storel {next}, {i_ptr}"));
            self.b.jump(&loop_lbl);
            self.b.start_label(&done_lbl);
        }
        let out = self.make_slice_header(&handle, "0", &len.to_string());
        Ok(Val::Slice(out))
    }

    fn stack_blank_value(
        &mut self,
        ty: &Ty,
        active: &mut HashSet<String>,
    ) -> Result<Val, String> {
        if self.md.is_unboxed_option(ty) {
            return Ok(self.zero_handle_val());
        }
        if let Some(info) = self.md.agg_info(ty) {
            let handle = self.stack_handle(info.layout.size, info.layout.align);
            let key = type_key(ty);
            if !active.insert(key.clone()) {
                return Ok(Val::Handle(handle));
            }
            let buf = self.alloc_slot(info.layout.size);
            for (_, offset, field_ty) in &info.fields {
                let val = self.stack_blank_value(field_ty, active)?;
                self.store_to_ptr(&buf, *offset, field_ty, &val)?;
            }
            if let Some((_, Some(payload_ty))) = info.variants.first() {
                let val = self.stack_blank_value(payload_ty, active)?;
                self.store_to_ptr(&buf, info.payload_offset, payload_ty, &val)?;
            }
            active.remove(&key);
            self.write_bytes_to_handle(&handle, 0, &buf, info.layout.size);
            return Ok(Val::Handle(handle));
        }
        match ty {
            Ty::Slice(item) | Ty::Growable(item) => {
                let item_lay = self.md.value_layout(item);
                let _ = item_lay;
                let (_ptr, storage) = self.stack_storage(0, 1);
                let slot = self.make_slice_header(&storage, "0", "0");
                Ok(Val::Slice(slot))
            }
            Ty::Array(len, item) => self.stack_array_blank(*len, item, active),
            Ty::Bool | Ty::Int(_) | Ty::IntLit => Ok(Val::Word("0".to_string())),
            Ty::Float(crate::check::Float::F32) => Ok(Val::Single("s_0".to_string())),
            Ty::Float(crate::check::Float::F64) => Ok(Val::Double("d_0".to_string())),
            Ty::Fn(..) | Ty::Closure(..) => Ok(Val::Long("0".to_string())),
            Ty::Named(..) => Ok(Val::Long("0".to_string())),
            other => Err(format!("cannot initialize blank stack value {other}")),
        }
    }

    fn lower_new(&mut self, expr: &Expr, args: &[Expr]) -> Result<Val, String> {
        if args.is_empty() {
            return Err("`new` needs a type".to_string());
        }
        let ty = self.expr_ty(expr.span)?;
        let target = self.target_id();
        if let Ty::Array(_, _) = &ty {
            return Err("`new` cannot allocate a fixed array".to_string());
        }
        if matches!(
            ty,
            Ty::Bool | Ty::Int(_) | Ty::IntLit | Ty::Float(_) | Ty::Ptr
        ) {
            if args.len() > 2 {
                return Err("`new` scalar initializer takes at most one value".to_string());
            }
            let lay = self.md.value_layout(&ty);
            let size = lay.size.max(1);
            let align = lay.align.max(1);
            let alloc = self.call_handle(
                "$bamm_alloc_in",
                &[
                    format!("l {target}"),
                    format!("l {size}"),
                    format!("l {align}"),
                ],
            );
            let val = if args.len() == 2 {
                let val = self.lower_expr(&args[1])?;
                let actual = self.expr_ty(args[1].span)?;
                self.coerce_to(val, &actual, &ty)?
            } else {
                match &ty {
                    Ty::Bool | Ty::Int(_) | Ty::IntLit => Val::Word("0".to_string()),
                    Ty::Float(crate::check::Float::F32) => Val::Single("s_0".to_string()),
                    Ty::Float(crate::check::Float::F64) => Val::Double("d_0".to_string()),
                    Ty::Ptr => Val::Long("0".to_string()),
                    _ => Val::Long("0".to_string()),
                }
            };
            let slot = self.alloc_slot(size);
            self.store_to_ptr(&slot, 0, &ty, &val)?;
            self.write_bytes_to_handle(&alloc, 0, &slot, lay.size);
            return Ok(val);
        }
        if args.len() == 1 {
            let mut active = HashSet::new();
            return self.blank_value(&ty, &target, &mut active);
        }
        let (Ty::Slice(item) | Ty::Growable(item)) = &ty else {
            return self.lower_new_aggregate(&ty, args, &target);
        };
        if args.len() != 2 {
            return Err("`new` slice initializer takes one size or list".to_string());
        }
        let elem_ty = (**item).clone();
        if matches!(args[1].kind, ExprKind::Str(_)) && matches!(elem_ty, Ty::Int(Int::U8)) {
            let val = self.lower_expr(&args[1])?;
            let actual = self.expr_ty(args[1].span)?;
            let val = self.coerce_to(val, &actual, &ty)?;
            let src_slot = match &val {
                Val::Slice(p) => self.ptr_reg(p),
                _ => return Err("string initializer did not produce a slice".to_string()),
            };
            let len = self.load_raw_l(&src_slot, 24);
            let storage = self.call_handle(
                "$bamm_alloc_in",
                &[format!("l {target}"), format!("l {len}"), "l 1".to_string()],
            );
            let out = self.alloc_slot(32);
            let harg = self.handle_arg(&storage);
            self.call_void(
                "$bamm_slice_all",
                &[
                    harg,
                    "l 1".to_string(),
                    format!("l {out}"),
                ],
            );
            self.call_void(
                "$bamm_slice_copy",
                &[
                    format!("l {out}"),
                    format!("l {src_slot}"),
                    "l 1".to_string(),
                ],
            );
            return Ok(Val::Slice(out));
        }
        if let ExprKind::List(values) = &args[1].kind {
            return self.lower_slice_literal(values, &elem_ty, Some(&target));
        }
        let elem_size = self.md.value_layout(&elem_ty).size.max(1);
        let align = self.md.value_layout(&elem_ty).align.max(1);
        let count_val = self.lower_expr(&args[1])?;
        let count_ty = self.expr_ty(args[1].span)?;
        let count = self.to_size_l(count_val, &count_ty)?;
        let bytes = self.b.temp();
        self.b.emit(format!("{bytes} =l mul {count}, {elem_size}"));
        let storage = self.call_handle(
            "$bamm_alloc_in",
            &[
                format!("l {target}"),
                format!("l {bytes}"),
                format!("l {align}"),
            ],
        );
        let out = self.alloc_slot(32);
        let harg = self.handle_arg(&storage);
        self.call_void(
            "$bamm_slice_all",
            &[
                harg,
                format!("l {elem_size}"),
                format!("l {out}"),
            ],
        );
        if self.needs_blank_init(&elem_ty) {
            let i_slot = self.alloc_slot(8);
            self.b.emit(format!("storel 0, {i_slot}"));
            let loop_lbl = self.b.label("blank_loop");
            let body_lbl = self.b.label("blank_body");
            let done_lbl = self.b.label("blank_done");
            self.b.start_label(&loop_lbl);
            let i = self.load_raw_l(&i_slot, 0);
            let more = self.b.temp();
            self.b.emit(format!("{more} =w csltl {i}, {count}"));
            self.b.branch(&more, &body_lbl, &done_lbl);
            self.b.start_label(&body_lbl);
            let mut active = HashSet::new();
            let val = self.blank_value(&elem_ty, &target, &mut active)?;
            let offset = self.b.temp();
            self.b.emit(format!("{offset} =l mul {i}, {elem_size}"));
            self.write_to_handle_at(&storage, &offset, &elem_ty, &val)?;
            let next = self.b.temp();
            self.b.emit(format!("{next} =l add {i}, 1"));
            let i_ptr = self.ptr_reg(&i_slot);
            self.b.emit(format!("storel {next}, {i_ptr}"));
            self.b.jump(&loop_lbl);
            self.b.start_label(&done_lbl);
        }
        Ok(Val::Slice(out))
    }

    fn blank_array_value(
        &mut self,
        len: u64,
        elem_ty: &Ty,
        target: &str,
    ) -> Result<Val, String> {
        let elem_lay = self.md.value_layout(elem_ty);
        let elem_size = elem_lay.size.max(1);
        let align = elem_lay.align.max(1);
        let bytes = len.saturating_mul(elem_size);
        let storage = self.call_handle(
            "$bamm_alloc_in",
            &[
                format!("l {target}"),
                format!("l {bytes}"),
                format!("l {align}"),
            ],
        );
        let out = self.alloc_slot(32);
        let harg = self.handle_arg(&storage);
        self.call_void(
            "$bamm_slice_all",
            &[
                harg,
                format!("l {elem_size}"),
                format!("l {out}"),
            ],
        );
        if self.needs_blank_init(elem_ty) {
            let i_slot = self.alloc_slot(8);
            self.b.emit(format!("storel 0, {i_slot}"));
            let loop_lbl = self.b.label("array_blank_loop");
            let body_lbl = self.b.label("array_blank_body");
            let done_lbl = self.b.label("array_blank_done");
            self.b.start_label(&loop_lbl);
            let i = self.load_raw_l(&i_slot, 0);
            let more = self.b.temp();
            self.b.emit(format!("{more} =w csltl {i}, {len}"));
            self.b.branch(&more, &body_lbl, &done_lbl);
            self.b.start_label(&body_lbl);
            let mut active = HashSet::new();
            let val = self.blank_value(elem_ty, target, &mut active)?;
            let offset = self.b.temp();
            self.b.emit(format!("{offset} =l mul {i}, {elem_size}"));
            self.write_to_handle_at(&storage, &offset, elem_ty, &val)?;
            let next = self.b.temp();
            self.b.emit(format!("{next} =l add {i}, 1"));
            let i_ptr = self.ptr_reg(&i_slot);
            self.b.emit(format!("storel {next}, {i_ptr}"));
            self.b.jump(&loop_lbl);
            self.b.start_label(&done_lbl);
        }
        Ok(Val::Slice(out))
    }

    pub(super) fn lower_slice_literal(
        &mut self,
        values: &[Expr],
        elem_ty: &Ty,
        target: Option<&str>,
    ) -> Result<Val, String> {
        let elem_size = self.md.value_layout(elem_ty).size.max(1);
        let align = self.md.value_layout(elem_ty).align.max(1);
        let bytes = (values.len() as u64).saturating_mul(elem_size);
        let (buf, storage, in_region) = if let Some(target) = target {
            let storage = self.call_handle(
                "$bamm_alloc_in",
                &[
                    format!("l {target}"),
                    format!("l {bytes}"),
                    format!("l {align}"),
                ],
            );
            (self.alloc_slot(bytes.max(1)), storage, true)
        } else {
            let (ptr, storage) = self.stack_storage(bytes, align);
            let buf = if bytes > 0 { ptr } else { self.alloc_slot(1) };
            (buf, storage, false)
        };
        for (index, value) in values.iter().enumerate() {
            let actual = self.expr_ty(value.span)?;
            let val = self.lower_expr(value)?;
            let val = self.coerce_to(val, &actual, elem_ty)?;
            let offset = (index as u64) * elem_size;
            self.store_to_ptr(&buf, offset, elem_ty, &val)?;
        }
        if in_region {
            self.write_bytes_to_handle(&storage, 0, &buf, bytes);
        }
        let out = self.make_slice_header(&storage, "0", &values.len().to_string());
        Ok(Val::Slice(out))
    }

    fn lower_new_aggregate(&mut self, ty: &Ty, args: &[Expr], target: &str) -> Result<Val, String> {
        let info = self
            .md
            .agg_info(ty)
            .ok_or_else(|| format!("`new` initializer needs a product type, found {ty}"))?;
        let mut provided: Vec<Option<&Expr>> = vec![None; info.fields.len()];
        let named = args.len() == 2 && matches!(args[1].kind, ExprKind::NamedFields(_));
        if named {
            let ExprKind::NamedFields(fields) = &args[1].kind else {
                unreachable!();
            };
            for (name, value) in fields {
                let index = info
                    .fields
                    .iter()
                    .position(|(field, _, _)| field == name)
                    .ok_or_else(|| format!("type {ty} has no field `{name}`"))?;
                if provided[index].is_some() {
                    return Err(format!("field `{name}` is initialized more than once"));
                }
                provided[index] = Some(value);
            }
        } else {
            if args[1..]
                .iter()
                .any(|arg| matches!(arg.kind, ExprKind::NamedFields(_)))
            {
                return Err("named fields cannot be mixed with positional values".to_string());
            }
            if args.len() - 1 > info.fields.len() {
                return Err(format!(
                    "`new` initializes {} values for {ty}, which has {} fields",
                    args.len() - 1,
                    info.fields.len()
                ));
            }
            let mut mapped = Vec::new();
            let mut by_name = !args[1..].is_empty();
            for arg in &args[1..] {
                let ExprKind::Name(name) = &arg.kind else {
                    by_name = false;
                    break;
                };
                let Some(index) = info.fields.iter().position(|(field, _, _)| field == name) else {
                    by_name = false;
                    break;
                };
                if mapped.contains(&index) {
                    by_name = false;
                    break;
                }
                mapped.push(index);
            }
            if by_name {
                for (arg, index) in args[1..].iter().zip(mapped) {
                    provided[index] = Some(arg);
                }
            } else {
                for (index, arg) in args[1..].iter().enumerate() {
                    provided[index] = Some(arg);
                }
            }
        }
        let alloc = if info.owning {
            "$bamm_alloc_owner_in"
        } else {
            "$bamm_alloc_in"
        };
        let handle = self.call_handle(
            alloc,
            &[
                format!("l {target}"),
                format!("l {}", info.layout.size),
                format!("l {}", info.layout.align),
            ],
        );
        let child_target = if info.owning {
            let harg = self.handle_arg(&handle);
            self.call_l("$bamm_owner_storage", &[harg])
        } else {
            target.to_string()
        };
        let key = type_key(ty);
        let mut active = HashSet::new();
        active.insert(key.clone());
        let buf = self.alloc_slot(info.layout.size);
        for (index, (_, offset, field_ty)) in info.fields.iter().enumerate() {
            let val = if let Some(arg) = provided[index] {
                let actual = self.expr_ty(arg.span)?;
                let val = self.lower_expr(arg)?;
                self.coerce_to(val, &actual, field_ty)?
            } else {
                self.blank_value(field_ty, &child_target, &mut active)?
            };
            self.store_to_ptr(&buf, *offset, field_ty, &val)?;
        }
        active.remove(&key);
        self.write_bytes_to_handle(&handle, 0, &buf, info.layout.size);
        Ok(Val::Handle(handle))
    }

    fn needs_blank_init(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) | Ty::Option(_) | Ty::Result(..) => {
                true
            }
            Ty::Named(..) => self.md.agg_info(ty).is_some(),
            _ => false,
        }
    }

    fn blank_value(
        &mut self,
        ty: &Ty,
        target: &str,
        active: &mut HashSet<String>,
    ) -> Result<Val, String> {
        if self.md.is_unboxed_option(ty) {
            return Ok(self.zero_handle_val());
        }
        if let Some(info) = self.md.agg_info(ty) {
            let alloc = if info.owning {
                "$bamm_alloc_owner_in"
            } else {
                "$bamm_alloc_in"
            };
            let handle = self.call_handle(
                alloc,
                &[
                    format!("l {target}"),
                    format!("l {}", info.layout.size),
                    format!("l {}", info.layout.align),
                ],
            );
            let key = type_key(ty);
            if !active.insert(key.clone()) {
                return Ok(Val::Handle(handle));
            }
            let child_target = if info.owning {
                let harg = self.handle_arg(&handle);
                self.call_l("$bamm_owner_storage", &[harg])
            } else {
                target.to_string()
            };
            for (_, offset, field_ty) in &info.fields {
                let val = match self.blank_value(field_ty, &child_target, active) {
                    Ok(val) => val,
                    Err(error) => {
                        active.remove(&key);
                        return Err(error);
                    }
                };
                if let Err(error) = self.write_to_handle(&handle, *offset, field_ty, &val) {
                    active.remove(&key);
                    return Err(error);
                }
            }
            if let Some((_, Some(payload_ty))) = info.variants.first() {
                let val = match self.blank_value(payload_ty, &child_target, active) {
                    Ok(val) => val,
                    Err(error) => {
                        active.remove(&key);
                        return Err(error);
                    }
                };
                if let Err(error) =
                    self.write_to_handle(&handle, info.payload_offset, payload_ty, &val)
                {
                    active.remove(&key);
                    return Err(error);
                }
            }
            active.remove(&key);
            return Ok(Val::Handle(handle));
        }
        match ty {
            Ty::Slice(item) | Ty::Growable(item) => {
                let item_layout = self.md.value_layout(item);
                let elem_size = item_layout.size.max(1);
                let align = item_layout.align.max(1);
                let storage = self.call_handle(
                    "$bamm_alloc_in",
                    &[
                        format!("l {target}"),
                        "l 0".to_string(),
                        format!("l {align}"),
                    ],
                );
                let slot = self.alloc_slot(32);
                let harg = self.handle_arg(&storage);
                self.call_void(
                    "$bamm_slice_all",
                    &[
                        harg,
                        format!("l {elem_size}"),
                        format!("l {slot}"),
                    ],
                );
                Ok(Val::Slice(slot))
            }
            Ty::Array(len, item) => self.blank_array_value(*len, item, target),
            Ty::Bool | Ty::Int(_) | Ty::IntLit => Ok(Val::Word("0".to_string())),
            Ty::Float(crate::check::Float::F32) => Ok(Val::Single("s_0".to_string())),
            Ty::Float(crate::check::Float::F64) => Ok(Val::Double("d_0".to_string())),
            Ty::Fn(..) | Ty::Closure(..) => Ok(Val::Long("0".to_string())),
            Ty::Named(..) => Ok(Val::Long("0".to_string())),
            other => Err(format!("cannot allocate a blank {other}")),
        }
    }

    fn region_arg(&mut self, expr: &Expr) -> Result<String, String> {
        match &expr.kind {
            ExprKind::Name(name) => self.region_id(name),
            _ => Err("destination must be a region name".to_string()),
        }
    }

    fn movement_dest(&mut self, dest_expr: &Expr, dest: String) -> Result<String, String> {
        let ExprKind::Name(name) = &dest_expr.kind else {
            return Ok(dest);
        };
        let innermost = self
            .subregion_names
            .last()
            .and_then(|name| name.as_deref());
        let crossing = !self.subregion_names.is_empty() && innermost != Some(name.as_str());
        if crossing {
            Ok(self.call_l("$bamm_outer_arena", &[format!("l {dest}")]))
        } else {
            Ok(dest)
        }
    }

    fn lower_copy(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 2 {
            return Err("`copy` takes a value and a destination region".to_string());
        }
        let src_ty = self.expr_ty(args[0].span)?;
        let src = self.lower_expr(&args[0])?;
        let raw_dest = self.region_arg(&args[1])?;
        let dest = self.movement_dest(&args[1], raw_dest)?;
        if is_slice_like(&src_ty) {
            let slot = self.alloc_slot(32);
            match &src {
                Val::Slice(ptr) => self.copy_slice_bytes(&slot, 0, ptr, 0),
                _ => return Err("expected slice value for copy".to_string()),
            }
            return Ok(Val::Slice(slot));
        }
        if self.md.is_unboxed_option(&src_ty) {
            return self.option_handle_result(&src_ty, &src, |this, handle| {
                let harg = this.handle_arg(handle);
                let out = this.call_handle("$bamm_copy", &[harg, format!("l {dest}")]);
                Ok(Val::Handle(out))
            });
        }
        if self.md.is_runtime_handle(&src_ty) {
            let handle = self.ptr_reg(src.str());
            let harg = self.handle_arg(&handle);
            let out = self.call_handle("$bamm_copy", &[harg, format!("l {dest}")]);
            return Ok(Val::Handle(out));
        }
        Ok(src)
    }

    fn lower_clone(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 2 {
            return Err("`clone` takes a value and a destination region".to_string());
        }
        let src_ty = self.expr_ty(args[0].span)?;
        let src = self.lower_expr(&args[0])?;
        let raw_dest = self.region_arg(&args[1])?;
        let dest = self.movement_dest(&args[1], raw_dest)?;
        if is_slice_like(&src_ty) {
            let symbol = self.md.ensure_clone_slice(&src_ty);
            let src_ptr = match &src {
                Val::Slice(ptr) => self.ptr_reg(ptr),
                _ => return Err("expected slice value for clone".to_string()),
            };
            let map = self.call_l("$bamm_clone_map_new", &[]);
            let out = self.alloc_slot(32);
            self.call_void(
                &symbol,
                &[
                    format!("l {src_ptr}"),
                    format!("l {dest}"),
                    format!("l {out}"),
                    format!("l {map}"),
                ],
            );
            self.call_void("$bamm_clone_map_free", &[format!("l {map}")]);
            return Ok(Val::Slice(out));
        }
        if self.md.is_runtime_handle(&src_ty) {
            let symbol = self.md.ensure_clone_handle(&src_ty);
            let handle = self.ptr_reg(src.str());
            let harg = self.handle_arg(&handle);
            let map = self.call_l("$bamm_clone_map_new", &[]);
            let out = self.call_handle(
                &symbol,
                &[harg, format!("l {dest}"), format!("l {map}")],
            );
            self.call_void("$bamm_clone_map_free", &[format!("l {map}")]);
            return Ok(Val::Handle(out));
        }
        Ok(src)
    }

    fn lower_transmute(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 2 {
            return Err("`transmute` takes a value and a destination region".to_string());
        }
        let src_ty = self.expr_ty(args[0].span)?;
        let src = self.lower_expr(&args[0])?;
        let raw_dest = self.region_arg(&args[1])?;
        let dest = self.movement_dest(&args[1], raw_dest)?;
        if is_slice_like(&src_ty) {
            let src_ptr = match &src {
                Val::Slice(ptr) => self.ptr_reg(ptr),
                _ => return Err("expected slice value for transmute".to_string()),
            };
            let harg = self.handle_arg(&src_ptr);
            let moved = self.call_handle(
                "$bamm_transmute",
                &[harg, format!("l {dest}")],
            );
            let out = self.alloc_slot(32);
            self.copy_slice_bytes(&out, 0, &src_ptr, 0);
            self.copy_handle_bytes(&out, 0, &moved, 0);
            return Ok(Val::Slice(out));
        }
        if self.md.is_unboxed_option(&src_ty) {
            return self.option_handle_result(&src_ty, &src, |this, handle| {
                let harg = this.handle_arg(handle);
                let out = this.call_handle(
                    "$bamm_transmute",
                    &[harg, format!("l {dest}")],
                );
                Ok(Val::Handle(out))
            });
        }
        if self.md.is_runtime_handle(&src_ty) {
            let handle = self.ptr_reg(src.str());
            let harg = self.handle_arg(&handle);
            let out = self.call_handle(
                "$bamm_transmute",
                &[harg, format!("l {dest}")],
            );
            return Ok(Val::Handle(out));
        }
        Ok(src)
    }

    fn lower_transmute_deep(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 2 {
            return Err("`transmute/deep` takes a value and a destination region".to_string());
        }
        let src_ty = self.expr_ty(args[0].span)?;
        let src = self.lower_expr(&args[0])?;
        let raw_dest = self.region_arg(&args[1])?;
        let dest = self.movement_dest(&args[1], raw_dest)?;
        if is_slice_like(&src_ty) {
            let symbol = self.md.ensure_clone_slice(&src_ty);
            let src_ptr = match &src {
                Val::Slice(ptr) => self.ptr_reg(ptr),
                _ => {
                    return Err("expected slice value for transmute/deep".to_string());
                }
            };
            let map = self.call_l("$bamm_clone_map_new", &[]);
            let out = self.alloc_slot(32);
            self.call_void(
                &symbol,
                &[
                    format!("l {src_ptr}"),
                    format!("l {dest}"),
                    format!("l {out}"),
                    format!("l {map}"),
                ],
            );
            self.call_void(
                "$bamm_clone_map_invalidate_sources",
                &[format!("l {map}")],
            );
            return Ok(Val::Slice(out));
        }
        if self.md.is_unboxed_option(&src_ty) {
            let symbol = self.md.ensure_clone_handle(&src_ty);
            return self.option_handle_result(&src_ty, &src, |this, handle| {
                let harg = this.handle_arg(handle);
                let map = this.call_l("$bamm_clone_map_new", &[]);
                let out = this.call_handle(
                    &symbol,
                    &[harg, format!("l {dest}"), format!("l {map}")],
                );
                this.call_void(
                    "$bamm_clone_map_invalidate_sources",
                    &[format!("l {map}")],
                );
                Ok(Val::Handle(out))
            });
        }
        if self.md.is_runtime_handle(&src_ty) {
            let symbol = self.md.ensure_clone_handle(&src_ty);
            let old = self.ptr_reg(src.str());
            let harg = self.handle_arg(&old);
            let map = self.call_l("$bamm_clone_map_new", &[]);
            let out = self.call_handle(
                &symbol,
                &[harg, format!("l {dest}"), format!("l {map}")],
            );
            self.call_void(
                "$bamm_clone_map_invalidate_sources",
                &[format!("l {map}")],
            );
            return Ok(Val::Handle(out));
        }
        Ok(src)
    }

    fn lower_invalidate(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 1 {
            return Err("`invalidate` takes 1 argument".to_string());
        }
        let src_ty = self.expr_ty(args[0].span)?;
        let src = self.lower_expr(&args[0])?;
        if is_slice_like(&src_ty) {
            let ptr = match &src {
                Val::Slice(ptr) => self.ptr_reg(ptr),
                _ => return Err("expected slice value for invalidate".to_string()),
            };
            let harg = self.handle_arg(&ptr);
            self.call_void("$bamm_invalidate", &[harg]);
        } else if self.md.is_unboxed_option(&src_ty) {
            self.if_option_handle_some(&src, |this, handle| {
                let harg = this.handle_arg(handle);
                this.call_void("$bamm_invalidate", &[harg]);
                Ok(())
            })?;
        } else if self.md.is_runtime_handle(&src_ty) {
            let handle = self.ptr_reg(src.str());
            let harg = self.handle_arg(&handle);
            self.call_void("$bamm_invalidate", &[harg]);
        }
        Ok(Val::Void)
    }

    fn lower_escape(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 1 {
            return Err("`escape` takes 1 argument".to_string());
        }
        let src_ty = self.expr_ty(args[0].span)?;
        let src = self.lower_expr(&args[0])?;
        let result = if is_slice_like(&src_ty) {
            let slice_ptr = match &src {
                Val::Slice(ptr) => self.ptr_reg(ptr),
                _ => return Err("expected slice value for `escape`".to_string()),
            };
            let harg = self.handle_arg(&slice_ptr);
            let moved = self.call_handle("$bamm_escape", &[harg]);
            let out = self.alloc_slot(32);
            self.copy_slice_bytes(&out, 0, &slice_ptr, 0);
            self.copy_handle_bytes(&out, 0, &moved, 0);
            Val::Slice(out)
        } else if self.md.is_unboxed_option(&src_ty) {
            self.option_handle_result(&src_ty, &src, |this, handle| {
                let harg = this.handle_arg(handle);
                let out = this.call_handle("$bamm_escape", &[harg]);
                Ok(Val::Handle(out))
            })?
        } else {
            let handle = self.ptr_reg(src.str());
            let harg = self.handle_arg(&handle);
            let out = self.call_handle("$bamm_escape", &[harg]);
            Val::Handle(out)
        };
        let escaped_slot = self
            .subregion_escapes
            .last()
            .cloned()
            .ok_or_else(|| "`escape` is not inside a subregion".to_string())?;
        let p = self.ptr_reg(&escaped_slot);
        self.b.emit(format!("storel 1, {p}"));
        let prev = self
            .cleanups
            .iter()
            .rev()
            .find_map(|cleanup| match cleanup {
                Cleanup::Subarena {
                    prev_target_slot, ..
                } => Some(prev_target_slot.clone()),
                _ => None,
            });
        if let Some(prev_slot) = prev {
            let target = self.load_raw_l(&prev_slot, 0);
            let target_slot = self.ensure_target_slot();
            let target_ptr = self.ptr_reg(&target_slot);
            self.b.emit(format!("storel {target}, {target_ptr}"));
        }
        Ok(result)
    }

    fn lower_map(&mut self, expr: &Expr, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 2 {
            return Err("`map` takes a function and a slice".to_string());
        }
        let result_ty = self.expr_ty(expr.span)?;
        let (Ty::Slice(out_item) | Ty::Growable(out_item)) = result_ty else {
            return Err("`map` must return a slice".to_string());
        };
        let out_elem = *out_item;
        let slice_ty = self.expr_ty(args[1].span)?;
        let (Ty::Slice(elem_ty) | Ty::Growable(elem_ty)) = slice_ty else {
            return Err("`map` needs a slice".to_string());
        };
        let elem_ty = *elem_ty;
        let callee_ty = self.expr_ty(args[0].span)?;
        let callee_val = self.lower_expr(&args[0])?;
        let (params, _ret) = self
            .md
            .fn_alias(&callee_ty)
            .ok_or_else(|| format!("`map` needs a function, found {callee_ty}"))?;
        let param_ty = params
            .first()
            .cloned()
            .ok_or_else(|| "`map` function must take one argument".to_string())?;
        let (code, env) = match &callee_ty {
            Ty::Closure(..) => {
                let record = self.ptr_reg(callee_val.str());
                let code = self.load_raw_l(&record, 0);
                let env = self.load_raw_l(&record, 8);
                (self.ptr_reg(&code), Some(env))
            }
            Ty::Fn(..) => (self.ptr_reg(callee_val.str()), None),
            Ty::Named(..) if self.md.fn_alias(&callee_ty).is_some() => {
                (self.ptr_reg(callee_val.str()), None)
            }
            other => return Err(format!("{other} is not a function")),
        };
        let slice_val = self.lower_expr(&args[1])?;
        let slice_ptr = match &slice_val {
            Val::Slice(ptr) => self.ptr_reg(ptr),
            _ => return Err("`map` needs a slice".to_string()),
        };
        let len = self.call_l("$bamm_slice_len", &[format!("l {slice_ptr}")]);
        let out_layout = self.md.value_layout(&out_elem);
        let out_size = out_layout.size.max(1);
        let out_align = out_layout.align.max(1);
        let bytes = self.b.temp();
        self.b.emit(format!("{bytes} =l mul {len}, {out_size}"));
        let target = self.target_id();
        let storage = self.call_handle(
            "$bamm_alloc_in",
            &[
                format!("l {target}"),
                format!("l {bytes}"),
                format!("l {out_align}"),
            ],
        );
        let out_slot = self.alloc_slot(32);
        let harg = self.handle_arg(&storage);
        self.call_void(
            "$bamm_slice_all",
            &[
                harg,
                format!("l {out_size}"),
                format!("l {out_slot}"),
            ],
        );
        let i_slot = self.alloc_slot(8);
        self.b.emit(format!("storel 0, {i_slot}"));
        let loop_lbl = self.b.label("map_loop");
        let body_lbl = self.b.label("map_body");
        let done_lbl = self.b.label("map_done");
        self.b.start_label(&loop_lbl);
        let i = self.load_raw_l(&i_slot, 0);
        let more = self.b.temp();
        self.b
            .emit(format!("{more} =w csltl {i}, {len}"));
        self.b.branch(&more, &body_lbl, &done_lbl);
        self.b.start_label(&body_lbl);
        let src_ptr = self.slice_at_pointer(&slice_val, &elem_ty, &i)?;
        let raw_elem = self.load_from_ptr(&src_ptr, 0, &elem_ty)?;
        let arg_val = self.coerce_to(raw_elem, &elem_ty, &param_ty)?;
        let mut call_args = Vec::new();
        if let Some(env) = &env {
            call_args.push(format!("env {env}"));
        }
        let ret_out_slot = if is_slice_like(&out_elem) {
            let slot = self.alloc_slot(32);
            call_args.push(format!("l {slot}"));
            Some(slot)
        } else {
            None
        };
        let call_target = self.target_id();
        call_args.push(format!("l {call_target}"));
        call_args.push(self.call_arg(&param_ty, &arg_val));
        let ret_qty = self.call_ret_qty(&out_elem);
        let raw_ret = self.emit_call_raw(&code, &call_args, ret_qty);
        let ret_val = self.finish_call_result(raw_ret, &out_elem, ret_out_slot)?;
        let out_val = Val::Slice(out_slot.clone());
        let out_ptr = self.slice_at_pointer(&out_val, &out_elem, &i)?;
        self.store_to_ptr(&out_ptr, 0, &out_elem, &ret_val)?;
        let next = self.b.temp();
        self.b.emit(format!("{next} =l add {i}, 1"));
        let i_ptr = self.ptr_reg(&i_slot);
        self.b.emit(format!("storel {next}, {i_ptr}"));
        self.b.jump(&loop_lbl);
        self.b.start_label(&done_lbl);
        Ok(out_val)
    }

    fn lower_table_entries(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 1 {
            return Err("`table-entries` takes 1 argument".to_string());
        }
        let table_ty = self.expr_ty(args[0].span)?;
        let (key_ty, val_ty) = self
            .md
            .table_args(&table_ty)
            .ok_or_else(|| format!("`table-entries` needs a table, found {table_ty}"))?;
        let (keys_off, keys_ty) = self
            .md
            .field_type_offset(&table_ty, "keys")
            .ok_or_else(|| format!("missing keys field on {table_ty}"))?;
        let (values_off, values_ty) = self
            .md
            .field_type_offset(&table_ty, "values")
            .ok_or_else(|| format!("missing values field on {table_ty}"))?;
        let table_val = self.lower_expr(&args[0])?;
        let handle = self.ptr_reg(table_val.str());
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
        let len = self.call_l("$bamm_slice_len", &[format!("l {keys_ptr}")]);
        let entry_ty = Ty::Named(
            "table-entry".to_string(),
            vec![key_ty.clone(), val_ty.clone()],
        );
        let entry_info = self
            .md
            .agg_info(&entry_ty)
            .ok_or_else(|| format!("missing layout for {entry_ty}"))?;
        let (key_off, key_field_ty) = self
            .md
            .field_type_offset(&entry_ty, "key")
            .ok_or_else(|| format!("missing key field on {entry_ty}"))?;
        let (value_off, value_field_ty) = self
            .md
            .field_type_offset(&entry_ty, "value")
            .ok_or_else(|| format!("missing value field on {entry_ty}"))?;
        let entry_lay = self.md.value_layout(&entry_ty);
        let entry_size = entry_lay.size.max(1);
        let entry_align = entry_lay.align.max(1);
        let key_lay = self.md.value_layout(&key_ty);
        let key_size = key_lay.size.max(1);
        let val_lay = self.md.value_layout(&val_ty);
        let val_size = val_lay.size.max(1);
        let bytes = self.b.temp();
        self.b.emit(format!("{bytes} =l mul {len}, {entry_size}"));
        let target = self.target_id();
        let storage = self.call_handle(
            "$bamm_alloc_in",
            &[
                format!("l {target}"),
                format!("l {bytes}"),
                format!("l {entry_align}"),
            ],
        );
        let out_slot = self.alloc_slot(32);
        let harg = self.handle_arg(&storage);
        self.call_void(
            "$bamm_slice_all",
            &[
                harg,
                format!("l {entry_size}"),
                format!("l {out_slot}"),
            ],
        );
        let out_val = Val::Slice(out_slot);
        let i_slot = self.alloc_slot(8);
        self.b.emit(format!("storel 0, {i_slot}"));
        let loop_lbl = self.b.label("table_entries_loop");
        let body_lbl = self.b.label("table_entries_body");
        let done_lbl = self.b.label("table_entries_done");
        self.b.start_label(&loop_lbl);
        let i = self.load_raw_l(&i_slot, 0);
        let more = self.b.temp();
        self.b.emit(format!("{more} =w csltl {i}, {len}"));
        self.b.branch(&more, &body_lbl, &done_lbl);
        self.b.start_label(&body_lbl);
        let entry_target = self.target_id();
        let entry_handle = self.call_handle(
            "$bamm_alloc_in",
            &[
                format!("l {entry_target}"),
                format!("l {}", entry_info.layout.size),
                format!("l {}", entry_info.layout.align),
            ],
        );
        let key_ptr = self.call_l(
            "$bamm_slice_at",
            &[
                format!("l {keys_ptr}"),
                format!("l {key_size}"),
                format!("l {i}"),
            ],
        );
        let key_val = self.load_from_ptr(&key_ptr, 0, &key_ty)?;
        self.write_to_handle(&entry_handle, key_off, &key_field_ty, &key_val)?;
        let val_ptr = self.call_l(
            "$bamm_slice_at",
            &[
                format!("l {values_ptr}"),
                format!("l {val_size}"),
                format!("l {i}"),
            ],
        );
        let val_val = self.load_from_ptr(&val_ptr, 0, &val_ty)?;
        self.write_to_handle(&entry_handle, value_off, &value_field_ty, &val_val)?;
        let out_ptr = self.slice_at_pointer(&out_val, &entry_ty, &i)?;
        self.store_to_ptr(&out_ptr, 0, &entry_ty, &Val::Handle(entry_handle))?;
        let next = self.b.temp();
        self.b.emit(format!("{next} =l add {i}, 1"));
        let i_ptr = self.ptr_reg(&i_slot);
        self.b.emit(format!("storel {next}, {i_ptr}"));
        self.b.jump(&loop_lbl);
        self.b.start_label(&done_lbl);
        Ok(out_val)
    }

    fn lower_append(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 2 {
            return Err("`append` takes a slice and an element".to_string());
        }
        let target = &args[0];
        let slice_ty = self.expr_ty(target.span)?;
        let Ty::Growable(item_ty) = slice_ty.clone() else {
            return Err(format!("`append` needs a growable slice, found {slice_ty}"));
        };
        let elem_ty = *item_ty;

        enum Place {
            Local(String),
            Capture { env: String, offset: u64 },
            Field { base: String, offset: u64, ty: Ty },
            Index {
                outer: String,
                elem_ty: Ty,
                index: String,
            },
        }
        let place = match &target.kind {
            ExprKind::Name(name) => {
                if let Some(local) = self.lookup_local(name) {
                    let Some(slot) = self.local_slot(&local) else {
                        return Err(format!("cannot append to immutable `{name}`"));
                    };
                    Place::Local(slot)
                } else if let Some(cap) = self.lookup_capture(name) {
                    let env = self.env_reg.clone().ok_or_else(|| {
                        format!("capture `{name}` used without closure environment")
                    })?;
                    Place::Capture {
                        env,
                        offset: cap.offset,
                    }
                } else {
                    return Err(format!("cannot append to `{name}`: not a local"));
                }
            }
            ExprKind::Field { target: base, name } => {
                let base_ty = self.expr_ty(base.span)?;
                let base_val = self.lower_expr(base)?;
                let base_handle = self.ptr_reg(base_val.str());
                let (offset, field_ty) = self
                    .md
                    .field_type_offset(&base_ty, name)
                    .ok_or_else(|| format!("no field `{name}` on {base_ty}"))?;
                Place::Field {
                    base: base_handle,
                    offset,
                    ty: field_ty,
                }
            }
            ExprKind::Index { target: base, index } => {
                let base_ty = self.expr_ty(base.span)?;
                let (Ty::Slice(outer_item) | Ty::Growable(outer_item)) = base_ty else {
                    return Err(format!("cannot index {base_ty}"));
                };
                let outer_elem = *outer_item;
                let base_val = self.lower_expr(base)?;
                let base_slice = match &base_val {
                    Val::Slice(slot) => slot.clone(),
                    _ => return Err("`append` needs a slice".to_string()),
                };
                let outer = self.alloc_slot(32);
                self.copy_slice_bytes(&outer, 0, &base_slice, 0);
                let index_val = self.lower_expr(index)?;
                let index_ty = self.expr_ty(index.span)?;
                let index_l = self.to_size_l(index_val, &index_ty)?;
                Place::Index {
                    outer,
                    elem_ty: outer_elem,
                    index: index_l,
                }
            }
            _ => return Err("`append` needs a mutable slice lvalue".to_string()),
        };

        let actual = self.expr_ty(args[1].span)?;
        let value = self.lower_expr(&args[1])?;
        let value = self.coerce_to(value, &actual, &elem_ty)?;
        let layout = self.md.value_layout(&elem_ty);
        let elem_size = layout.size.max(1);
        let elem_align = layout.align.max(1);
        let value_slot = self.alloc_slot(elem_size);
        self.store_to_ptr(&value_slot, 0, &elem_ty, &value)?;
        let value_ptr = self.ptr_reg(&value_slot);

        let current = match &place {
            Place::Local(slot) => {
                let current = self.alloc_slot(32);
                self.copy_slice_bytes(&current, 0, slot, 0);
                current
            }
            Place::Capture { env, offset } => {
                let current = self.alloc_slot(32);
                self.copy_slice_bytes(&current, 0, env, *offset);
                current
            }
            Place::Field { base, offset, ty } => {
                let val = self.read_from_handle(base, *offset, ty)?;
                match val {
                    Val::Slice(slot) => slot,
                    _ => return Err("`append` needs a slice".to_string()),
                }
            }
            Place::Index {
                outer,
                elem_ty,
                index,
            } => {
                let ptr = self.slice_at_pointer(&Val::Slice(outer.clone()), elem_ty, index)?;
                let current = self.alloc_slot(32);
                self.copy_slice_bytes(&current, 0, &ptr, 0);
                current
            }
        };
        let updated = self.alloc_slot(32);
        let current_ptr = self.ptr_reg(&current);
        let updated_ptr = self.ptr_reg(&updated);
        self.call_void(
            "$bamm_slice_append",
            &[
                format!("l {current_ptr}"),
                format!("l {value_ptr}"),
                format!("l {elem_size}"),
                format!("l {elem_align}"),
                format!("l {updated_ptr}"),
            ],
        );
        match &place {
            Place::Local(slot) => {
                self.copy_slice_bytes(slot, 0, &updated, 0);
            }
            Place::Capture { env, offset } => {
                self.copy_slice_bytes(env, *offset, &updated, 0);
            }
            Place::Field { base, offset, ty } => {
                self.write_to_handle(base, *offset, ty, &Val::Slice(updated.clone()))?;
            }
            Place::Index {
                outer,
                elem_ty,
                index,
            } => {
                let ptr = self.slice_at_pointer(&Val::Slice(outer.clone()), elem_ty, index)?;
                self.copy_slice_bytes(&ptr, 0, &updated, 0);
            }
        }
        Ok(Val::Void)
    }

    fn lower_as(&mut self, expr: &Expr, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 2 {
            return Err("`as` takes a type and a value".to_string());
        }
        let target = self.expr_ty(expr.span)?;
        let source_ty = self.expr_ty(args[1].span)?;
        let value = self.lower_expr(&args[1])?;
        self.convert_scalar(value, &source_ty, &target)
    }

    fn lower_cstr(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 1 {
            return Err("`cstr` takes 1 argument".to_string());
        }
        let slice_ty = Ty::Slice(Box::new(Ty::Int(Int::U8)));
        let actual = self.expr_ty(args[0].span)?;
        let val = self.lower_expr(&args[0])?;
        let val = self.coerce_to(val, &actual, &slice_ty)?;
        let slice_ptr = match val {
            Val::Slice(slot) => self.ptr_reg(&slot),
            _ => return Err("`cstr` needs a byte slice".to_string()),
        };
        let target = self.target_id();
        let out = self.call_l(
            "$bamm_slice_cstr",
            &[format!("l {slice_ptr}"), format!("l {target}")],
        );
        Ok(Val::Long(out))
    }

    fn lower_ffi_copy(&mut self, args: &[Expr]) -> Result<Val, String> {
        if args.len() != 2 {
            return Err("`ffi-copy` takes a pointer and a length".to_string());
        }
        let ptr_ty = self.expr_ty(args[0].span)?;
        let ptr_val = self.lower_expr(&args[0])?;
        let ptr_val = self.coerce_to(ptr_val, &ptr_ty, &Ty::Ptr)?;
        let ptr = if ptr_val.str().starts_with('%') {
            ptr_val.str().to_string()
        } else {
            let t = self.b.temp();
            self.b.emit(format!("{t} =l copy {}", ptr_val.str()));
            t
        };
        let len_ty = self.expr_ty(args[1].span)?;
        let len_val = self.lower_expr(&args[1])?;
        let len_val = self.coerce_to(len_val, &len_ty, &Ty::Int(Int::U64))?;
        let len = self.to_size_l(len_val, &Ty::Int(Int::U64))?;
        let target = self.target_id();
        let storage = self.call_handle(
            "$bamm_alloc_in",
            &[format!("l {target}"), format!("l {len}"), "l 1".to_string()],
        );
        let harg = self.handle_arg(&storage);
        self.call_void(
            "$bamm_handle_write",
            &[
                harg,
                "l 0".to_string(),
                format!("l {ptr}"),
                format!("l {len}"),
            ],
        );
        let out = self.alloc_slot(32);
        let harg = self.handle_arg(&storage);
        self.call_void(
            "$bamm_slice_all",
            &[
                harg,
                "l 1".to_string(),
                format!("l {out}"),
            ],
        );
        Ok(Val::Slice(out))
    }

    pub(super) fn lower_extern_call(
        &mut self,
        name: &str,
        args: &[Expr],
    ) -> Result<Val, String> {
        let def = self
            .md
            .checked
            .externs
            .get(name)
            .cloned()
            .ok_or_else(|| format!("unknown extern `{name}`"))?;
        if args.len() != def.params.len() {
            return Err(format!(
                "extern `{}` takes {} arguments, not {}",
                def.symbol,
                def.params.len(),
                args.len()
            ));
        }
        let mut call_args = Vec::new();
        for (arg, param) in args.iter().zip(def.params.iter()) {
            let param = self.resolve_ty(param)?;
            let actual = self.expr_ty(arg.span)?;
            let val = self.lower_expr(arg)?;
            let val = self.coerce_to(val, &actual, &param)?;
            if let Some(abity) = extern_abity(&param) {
                if matches!(param, Ty::Bool) {
                    let w = self.ensure_word(&val);
                    call_args.push(format!("{abity} {w}"));
                } else {
                    call_args.push(format!("{abity} {}", val.str()));
                }
            } else if matches!(param, Ty::Named(..)) {
                let layout = extern_c_layout(&param, self.md)
                    .ok_or_else(|| format!("missing C layout for extern argument {param}"))?;
                let slot = self.alloc_slot(layout.size);
                let h = self.ptr_reg(val.str());
                let harg = self.handle_arg(&h);
                self.call_void(
                    "$bamm_handle_read",
                    &[
                        harg,
                        "l 0".to_string(),
                        format!("l {slot}"),
                        format!("l {}", layout.size),
                    ],
                );
                call_args.push(format!("{} {slot}", qbe_type_name(&param)));
            } else {
                return Err(format!("unsupported extern argument type {param}"));
            }
        }
        let symbol = format!("${}", def.symbol);
        let arglist = call_args.join(", ");
        let ret = self.resolve_ty(&def.ret)?;
        match ret {
            Ty::Void => {
                self.b.emit(format!("call {symbol}({arglist})"));
                Ok(Val::Void)
            }
            Ty::Named(..) => {
                let layout = extern_c_layout(&ret, self.md)
                    .ok_or_else(|| format!("missing C layout for extern return {ret}"))?;
                let result = self.b.temp();
                self.b.emit(format!(
                    "{result} ={} call {symbol}({arglist})",
                    qbe_type_name(&ret)
                ));
                let handle = self.stack_handle(layout.size, layout.align);
                self.write_bytes_to_handle(&handle, 0, &result, layout.size);
                Ok(Val::Handle(handle))
            }
            _ => {
                let abity = extern_abity(&ret)
                    .ok_or_else(|| format!("unsupported extern return type {ret}"))?;
                let temp = self.b.temp();
                self.b
                    .emit(format!("{temp} ={abity} call {symbol}({arglist})"));
                self.extern_scalar_result(temp, &ret)
            }
        }
    }

    fn extern_scalar_result(&mut self, temp: String, ty: &Ty) -> Result<Val, String> {
        match ty {
            Ty::Bool => {
                let u = self.b.temp();
                self.b.emit(format!("{u} =w extub {temp}"));
                let c = self.b.temp();
                self.b.emit(format!("{c} =w cnew {u}, 0"));
                Ok(Val::Word(c))
            }
            Ty::Int(Int::I8) => {
                let t = self.b.temp();
                self.b.emit(format!("{t} =w extsb {temp}"));
                Ok(Val::Word(t))
            }
            Ty::Int(Int::U8) => {
                let t = self.b.temp();
                self.b.emit(format!("{t} =w extub {temp}"));
                Ok(Val::Word(t))
            }
            Ty::Int(Int::I16) => {
                let t = self.b.temp();
                self.b.emit(format!("{t} =w extsh {temp}"));
                Ok(Val::Word(t))
            }
            Ty::Int(Int::U16) => {
                let t = self.b.temp();
                self.b.emit(format!("{t} =w extuh {temp}"));
                Ok(Val::Word(t))
            }
            Ty::Int(Int::I32 | Int::U32) | Ty::IntLit => Ok(Val::Word(temp)),
            Ty::Int(Int::I64 | Int::U64) | Ty::Ptr => Ok(Val::Long(temp)),
            Ty::Float(Float::F32) => Ok(Val::Single(temp)),
            Ty::Float(Float::F64) => Ok(Val::Double(temp)),
            other => Err(format!("unsupported extern return type {other}")),
        }
    }

    pub(super) fn lower_closure_expr(
        &mut self,
        _expr: &Expr,
        params: &[Param],
        body: &Block,
        ty: &Ty,
    ) -> Result<Val, String> {
        let (param_tys, ret_ty, capturing) = match ty {
            Ty::Fn(ps, ret) => (ps.clone(), (**ret).clone(), false),
            Ty::Closure(ps, ret) => (ps.clone(), (**ret).clone(), true),
            other => {
                return Err(format!("expected a function type, found {other}"));
            }
        };
        if param_tys.len() != params.len() {
            return Err("closure parameter count mismatch".to_string());
        }
        let mut candidates = Vec::new();
        collect_free_names(params, body, &mut candidates);
        let mut captures = Vec::new();
        let mut offset = 0u64;
        for name in candidates {
            let ty = if let Some(local) = self.lookup_local(&name) {
                local.ty
            } else if let Some(capture) = self.lookup_capture(&name) {
                capture.ty
            } else {
                continue;
            };
            let lay = self.md.value_layout(&ty);
            offset = align_up(offset, lay.align);
            captures.push(Capture { name, ty, offset });
            offset += lay.size;
        }
        if !capturing && !captures.is_empty() {
            return Err(
                "closure captures outer bindings but its type is a plain function".to_string(),
            );
        }
        let env_size = align_up(offset, 8);
        let symbol = format!("$monk_cl_{}", self.md.closure_id);
        self.md.closure_id += 1;
        let fn_params = params
            .iter()
            .zip(param_tys.iter())
            .map(|(param, ty)| FnParam {
                name: param.name.clone(),
                ty: ty.clone(),
            })
            .collect();
        self.md.enqueue_work(Work::Closure(ClosureWork {
            symbol: symbol.clone(),
            params: fn_params,
            body: body.clone(),
            subst: self.subst.clone(),
            ret: ret_ty,
            captures: captures.clone(),
            capturing,
        }));
        if !capturing {
            let t = self.b.temp();
            self.b.emit(format!("{t} =l copy {symbol}"));
            return Ok(Val::Long(t));
        }
        let env_slot = self.alloc_slot(env_size);
        for capture in &captures {
            let val = self
                .load_name(&capture.name)?
                .ok_or_else(|| format!("missing capture `{}`", capture.name))?;
            self.store_to_ptr(&env_slot, capture.offset, &capture.ty, &val)?;
        }
        let record = self.alloc_slot(16);
        let code = self.b.temp();
        self.b.emit(format!("{code} =l copy {symbol}"));
        let code_ptr = self.temp_ptr_offset(&record, 0);
        self.b.emit(format!("storel {code}, {code_ptr}"));
        let env_ptr = self.temp_ptr_offset(&record, 8);
        self.b.emit(format!("storel {env_slot}, {env_ptr}"));
        Ok(Val::Long(record))
    }

    fn lower_print(&mut self, newline: bool, args: &[Expr]) -> Result<Val, String> {
        let pieces = self.build_format_pieces(args)?;
        let (piece_slot, count) = self.store_format_pieces(pieces)?;
        let id = self.call_l("$bamm_subarena_open", &["l 0".to_string()]);
        let id_slot = self.alloc_slot(8);
        self.b.emit(format!("storel {id}, {id_slot}"));
        let dest = self.load_raw_l(&id_slot, 0);
        let out = self.alloc_slot(32);
        let pieces_ptr = if count == 0 {
            "0".to_string()
        } else {
            self.ptr_reg(&piece_slot)
        };
        let out_ptr = self.ptr_reg(&out);
        self.call_void(
            "$bamm_format",
            &[
                format!("l {dest}"),
                format!("l {pieces_ptr}"),
                format!("l {count}"),
                format!("l {out_ptr}"),
            ],
        );
        let out_ptr = self.ptr_reg(&out);
        let nl = if newline { "w 1" } else { "w 0" };
        self.call_void(
            "$bamm_write_stdout",
            &[format!("l {out_ptr}"), nl.to_string()],
        );
        let close_id = self.load_raw_l(&id_slot, 0);
        self.call_void("$bamm_subarena_close", &[format!("l {close_id}")]);
        Ok(Val::Void)
    }

    fn lower_format(&mut self, args: &[Expr]) -> Result<Val, String> {
        let pieces = self.build_format_pieces(args)?;
        let (piece_slot, count) = self.store_format_pieces(pieces)?;
        let target = self.target_id();
        let out = self.alloc_slot(32);
        let pieces_ptr = if count == 0 {
            "0".to_string()
        } else {
            self.ptr_reg(&piece_slot)
        };
        let out_ptr = self.ptr_reg(&out);
        self.call_void(
            "$bamm_format",
            &[
                format!("l {target}"),
                format!("l {pieces_ptr}"),
                format!("l {count}"),
                format!("l {out_ptr}"),
            ],
        );
        Ok(Val::Slice(out))
    }

    fn build_format_pieces(&mut self, args: &[Expr]) -> Result<Vec<FormatPiece>, String> {
        if args.is_empty() {
            return Err("format requires at least one argument".to_string());
        }
        if let ExprKind::Str(template) = &args[0].kind {
            let parts = parse_template(template)?;
            let mut values = Vec::with_capacity(args.len().saturating_sub(1));
            for arg in &args[1..] {
                let ty = self.expr_ty(arg.span)?;
                let val = self.lower_expr(arg)?;
                values.push((ty, val));
            }
            let mut pieces = Vec::new();
            let mut next = 0usize;
            for part in parts {
                match part {
                    TemplatePart::Literal(text) => {
                        let len = text.len() as u64;
                        if len == 0 {
                            continue;
                        }
                        let label = self.md.intern_string(&text);
                        pieces.push(FormatPiece::Static(label, len));
                    }
                    TemplatePart::Placeholder => {
                        let Some((ty, val)) = values.get(next).cloned() else {
                            return Err(
                                "format template has more placeholders than arguments".to_string()
                            );
                        };
                        pieces.push(FormatPiece::Value(ty, val));
                        next += 1;
                    }
                }
            }
            if next != values.len() {
                return Err("format template has fewer placeholders than arguments".to_string());
            }
            Ok(pieces)
        } else {
            if args.len() != 1 {
                return Err(
                    "format template must be a string literal when multiple arguments are given"
                        .to_string(),
                );
            }
            let ty = self.expr_ty(args[0].span)?;
            let val = self.lower_expr(&args[0])?;
            Ok(vec![FormatPiece::Value(ty, val)])
        }
    }

    fn store_format_pieces(
        &mut self,
        pieces: Vec<FormatPiece>,
    ) -> Result<(String, u64), String> {
        let count = pieces.len() as u64;
        let slot = self.alloc_slot(count.saturating_mul(40));
        for (index, piece) in pieces.into_iter().enumerate() {
            let off = (index as u64) * 40;
            match piece {
                FormatPiece::Static(label, len) => {
                    let ptr = self.ptr_reg(&label);
                    self.store_piece_l(&slot, off, "0");
                    self.store_piece_l(&slot, off + 8, "0");
                    self.store_piece_l(&slot, off + 16, "0");
                    self.store_piece_l(&slot, off + 24, &ptr);
                    self.store_piece_l(&slot, off + 32, &len.to_string());
                }
                FormatPiece::Value(ty, val) => {
                    self.store_value_piece(&slot, off, &ty, &val)?;
                }
            }
        }
        Ok((slot, count))
    }

    fn store_piece_l(&mut self, base: &str, offset: u64, value: &str) {
        let p = self.temp_ptr_offset(base, offset);
        self.b.emit(format!("storel {value}, {p}"));
    }

    fn store_value_piece(
        &mut self,
        base: &str,
        off: u64,
        ty: &Ty,
        val: &Val,
    ) -> Result<(), String> {
        let zero_storage = |this: &mut Self, base: &str, off: u64| {
            this.store_piece_l(base, off + 8, "0");
            this.store_piece_l(base, off + 16, "0");
        };
        match ty {
            Ty::Bool => {
                let w = self.ensure_word(val);
                let norm = self.b.temp();
                self.b.emit(format!("{norm} =w cnew {w}, 0"));
                let bits = self.b.temp();
                self.b.emit(format!("{bits} =l extuw {norm}"));
                self.store_piece_l(base, off, "6");
                zero_storage(self, base, off);
                self.store_piece_l(base, off + 24, &bits);
                self.store_piece_l(base, off + 32, "0");
                Ok(())
            }
            _ if is_signed_int(ty) => {
                let v = self.coerce_to(val.clone(), ty, &Ty::Int(Int::I64))?;
                self.store_piece_l(base, off, "2");
                zero_storage(self, base, off);
                self.store_piece_l(base, off + 24, v.str());
                self.store_piece_l(base, off + 32, "0");
                Ok(())
            }
            _ if is_unsigned_int(ty) => {
                let v = self.coerce_to(val.clone(), ty, &Ty::Int(Int::U64))?;
                self.store_piece_l(base, off, "3");
                zero_storage(self, base, off);
                self.store_piece_l(base, off + 24, v.str());
                self.store_piece_l(base, off + 32, "0");
                Ok(())
            }
            Ty::Float(Float::F32) => {
                let slot = self.alloc_slot(4);
                self.store_to_ptr(&slot, 0, ty, val)?;
                let ptr = self.ptr_reg(&slot);
                self.store_piece_l(base, off, "4");
                zero_storage(self, base, off);
                self.store_piece_l(base, off + 24, &ptr);
                self.store_piece_l(base, off + 32, "0");
                Ok(())
            }
            Ty::Float(Float::F64) => {
                let slot = self.alloc_slot(8);
                self.store_to_ptr(&slot, 0, ty, val)?;
                let ptr = self.ptr_reg(&slot);
                self.store_piece_l(base, off, "5");
                zero_storage(self, base, off);
                self.store_piece_l(base, off + 24, &ptr);
                self.store_piece_l(base, off + 32, "0");
                Ok(())
            }
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) => {
                let src = match val {
                    Val::Slice(slot) => slot.clone(),
                    _ => return Err(format!("expected slice value for {ty}")),
                };
                let offset = self.load_raw_l(&src, 16);
                let len = self.load_raw_l(&src, 24);
                self.store_piece_l(base, off, "1");
                self.copy_handle_bytes(base, off + 8, &src, 0);
                self.store_piece_l(base, off + 24, &offset);
                self.store_piece_l(base, off + 32, &len);
                Ok(())
            }
            other => Err(format!("cannot format value of type {other}")),
        }
    }

    fn scalar_zero(ty: &Ty) -> Val {
        match ty {
            Ty::Float(Float::F32) => Val::Single("s_0.0".to_string()),
            Ty::Float(Float::F64) => Val::Double("d_0.0".to_string()),
            Ty::Int(Int::I64 | Int::U64) | Ty::Ptr => Val::Long("0".to_string()),
            _ => Val::Word("0".to_string()),
        }
    }

    fn emit_numeric_binary(
        &mut self,
        instr: &str,
        left: &Val,
        right: &Val,
        ty: &Ty,
    ) -> Result<Val, String> {
        let q = scalar_qty(ty).ok_or_else(|| format!("non-numeric {ty}"))?;
        let t = self.b.temp();
        self.b.emit(format!(
            "{t} ={} {instr} {}, {}",
            q.as_str(),
            left.str(),
            right.str()
        ));
        let val = Val::typed_qty(&t, q);
        if matches!(ty, Ty::Float(_)) {
            Ok(val)
        } else {
            Ok(self.canonicalize_int_val(val, ty))
        }
    }

    fn lower_numeric_builtin(
        &mut self,
        expr: &Expr,
        name: &str,
        args: &[Expr],
    ) -> Result<Val, String> {
        let arity = match name {
            "abs" => 1,
            "min" | "max" | "mod" => 2,
            "clamp" => 3,
            _ => return Err(format!("unknown numeric builtin `{name}`")),
        };
        if args.len() != arity {
            return Err(format!("`{name}` takes {arity} argument(s), not {}", args.len()));
        }
        let result_ty = self.expr_ty(expr.span)?;
        let mut vals = Vec::with_capacity(args.len());
        for arg in args {
            let actual = self.expr_ty(arg.span)?;
            let val = self.lower_expr(arg)?;
            let val = self.coerce_to(val, &actual, &result_ty)?;
            vals.push(val);
        }
        match name {
            "abs" => self.lower_abs(&vals[0], &result_ty),
            "min" => self.lower_minmax(false, &vals[0], &vals[1], &result_ty),
            "max" => self.lower_minmax(true, &vals[0], &vals[1], &result_ty),
            "clamp" => {
                let inner = self.lower_minmax(false, &vals[2], &vals[0], &result_ty)?;
                self.lower_minmax(true, &vals[1], &inner, &result_ty)
            }
            "mod" => self.lower_mod(&vals[0], &vals[1], &result_ty),
            _ => unreachable!(),
        }
    }

    fn lower_abs(&mut self, val: &Val, ty: &Ty) -> Result<Val, String> {
        let zero = Self::scalar_zero(ty);
        let cmp = self.emit_compare("<", val.clone(), zero.clone(), ty)?;
        let cond = self.ensure_word(&cmp);
        let size = self.md.value_layout(ty).size.max(1);
        let slot = self.alloc_slot(size);
        self.store_to_ptr(&slot, 0, ty, val)?;
        let neg_lbl = self.b.label("abs_neg");
        let done_lbl = self.b.label("abs_done");
        self.b.branch(&cond, &neg_lbl, &done_lbl);
        self.b.start_label(&neg_lbl);
        let neg = self.emit_numeric_binary("sub", &zero, val, ty)?;
        self.store_to_ptr(&slot, 0, ty, &neg)?;
        self.b.jump(&done_lbl);
        self.b.start_label(&done_lbl);
        self.load_from_ptr(&slot, 0, ty)
    }

    fn lower_minmax(
        &mut self,
        is_max: bool,
        left: &Val,
        right: &Val,
        ty: &Ty,
    ) -> Result<Val, String> {
        let op = if is_max { ">" } else { "<" };
        let cmp = self.emit_compare(op, left.clone(), right.clone(), ty)?;
        let cond = self.ensure_word(&cmp);
        let size = self.md.value_layout(ty).size.max(1);
        let slot = self.alloc_slot(size);
        self.store_to_ptr(&slot, 0, ty, right)?;
        let pick_left = self
            .b
            .label(if is_max { "max_left" } else { "min_left" });
        let done_lbl = self
            .b
            .label(if is_max { "max_done" } else { "min_done" });
        self.b.branch(&cond, &pick_left, &done_lbl);
        self.b.start_label(&pick_left);
        self.store_to_ptr(&slot, 0, ty, left)?;
        self.b.jump(&done_lbl);
        self.b.start_label(&done_lbl);
        self.load_from_ptr(&slot, 0, ty)
    }

    fn lower_mod(&mut self, left: &Val, right: &Val, ty: &Ty) -> Result<Val, String> {
        if is_unsigned_int(ty) {
            return self.emit_numeric_binary("urem", left, right, ty);
        }
        let rem = self.emit_numeric_binary("rem", left, right, ty)?;
        let zero = Self::scalar_zero(ty);
        let nonzero_cmp = self.emit_compare("not=", rem.clone(), zero.clone(), ty)?;
        let nonzero = self.ensure_word(&nonzero_cmp);
        let q = scalar_qty(ty).ok_or_else(|| format!("non-numeric {ty}"))?;
        let x = self.b.temp();
        self.b.emit(format!(
            "{x} ={} xor {}, {}",
            q.as_str(),
            rem.str(),
            right.str()
        ));
        let x_val = self.canonicalize_int_val(Val::typed_qty(&x, q), ty);
        let sign_cmp = self.emit_compare("<", x_val, zero, ty)?;
        let signs = self.ensure_word(&sign_cmp);
        let cond = self.b.temp();
        self.b.emit(format!("{cond} =w and {nonzero}, {signs}"));
        let size = self.md.value_layout(ty).size.max(1);
        let slot = self.alloc_slot(size);
        self.store_to_ptr(&slot, 0, ty, &rem)?;
        let fix_lbl = self.b.label("mod_fix");
        let done_lbl = self.b.label("mod_done");
        self.b.branch(&cond, &fix_lbl, &done_lbl);
        self.b.start_label(&fix_lbl);
        let fixed = self.emit_numeric_binary("add", &rem, right, ty)?;
        self.store_to_ptr(&slot, 0, ty, &fixed)?;
        self.b.jump(&done_lbl);
        self.b.start_label(&done_lbl);
        self.load_from_ptr(&slot, 0, ty)
    }
}

fn collect_free_names(params: &[Param], body: &Block, out: &mut Vec<String>) {
    let mut bound: Vec<HashSet<String>> = Vec::new();
    let mut param_scope = HashSet::new();
    for param in params {
        param_scope.insert(param.name.clone());
    }
    bound.push(param_scope);
    walk_block(body, &mut bound, out);
}

fn note_name(name: &str, bound: &[HashSet<String>], out: &mut Vec<String>) {
    if bound.iter().any(|scope| scope.contains(name)) {
        return;
    }
    if !out.iter().any(|existing| existing == name) {
        out.push(name.to_string());
    }
}

fn walk_block(block: &Block, bound: &mut Vec<HashSet<String>>, out: &mut Vec<String>) {
    bound.push(HashSet::new());
    for stmt in &block.stmts {
        match &stmt.kind {
            StmtKind::Let { name, value, .. } => {
                walk_expr(value, bound, out);
                if let Some(scope) = bound.last_mut() {
                    scope.insert(name.clone());
                }
            }
            StmtKind::Assign { target, value } => {
                walk_expr(target, bound, out);
                walk_expr(value, bound, out);
            }
            StmtKind::Expr(expr) => walk_expr(expr, bound, out),
        }
    }
    bound.pop();
}

fn walk_pattern(pattern: &Pattern, bound: &mut [HashSet<String>]) {
    match &pattern.kind {
        PatternKind::Wildcard => {}
        PatternKind::Bind(name) => {
            if let Some(scope) = bound.last_mut() {
                scope.insert(name.clone());
            }
        }
        PatternKind::Variant { fields, .. } => {
            for field in fields {
                walk_pattern(field, bound);
            }
        }
    }
}

fn walk_expr(expr: &Expr, bound: &mut Vec<HashSet<String>>, out: &mut Vec<String>) {
    match &expr.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Char(_)
        | ExprKind::Bool(_)
        | ExprKind::Null
        | ExprKind::Type(_)
        | ExprKind::Fail => {}
        ExprKind::List(values) => {
            for value in values {
                walk_expr(value, bound, out);
            }
        }
        ExprKind::NamedFields(fields) => {
            for (_, value) in fields {
                walk_expr(value, bound, out);
            }
        }
        ExprKind::Name(name) => note_name(name, bound, out),
        ExprKind::Field { target, .. } => walk_expr(target, bound, out),
        ExprKind::Variant { payload, .. } => {
            for arg in payload {
                walk_expr(arg, bound, out);
            }
        }
        ExprKind::Call { callee, args } => {
            walk_expr(callee, bound, out);
            for arg in args {
                walk_expr(arg, bound, out);
            }
        }
        ExprKind::ExternCall { args, .. } => {
            for arg in args {
                walk_expr(arg, bound, out);
            }
        }
        ExprKind::Index { target, index } => {
            walk_expr(target, bound, out);
            walk_expr(index, bound, out);
        }
        ExprKind::Slice { target, start, end } => {
            walk_expr(target, bound, out);
            if let Some(start) = start {
                walk_expr(start, bound, out);
            }
            if let Some(end) = end {
                walk_expr(end, bound, out);
            }
        }
        ExprKind::Or { value, fallback } => {
            walk_expr(value, bound, out);
            walk_expr(fallback, bound, out);
        }
        ExprKind::If {
            branches,
            otherwise,
        } => {
            for branch in branches {
                walk_expr(&branch.cond, bound, out);
                walk_block(&branch.body, bound, out);
            }
            if let Some(otherwise) = otherwise {
                walk_block(otherwise, bound, out);
            }
        }
        ExprKind::While { cond, body } => {
            walk_expr(cond, bound, out);
            walk_block(body, bound, out);
        }
        ExprKind::Match { value, arms } => {
            walk_expr(value, bound, out);
            for arm in arms {
                bound.push(HashSet::new());
                walk_pattern(&arm.pattern, bound);
                walk_block(&arm.body, bound, out);
                bound.pop();
            }
        }
        ExprKind::Region { body, .. } | ExprKind::Subregion { body, .. } => {
            walk_block(body, bound, out);
        }
        ExprKind::Using { target, body } => {
            walk_expr(target, bound, out);
            walk_block(body, bound, out);
        }
        ExprKind::Fn { params, body } => {
            bound.push(params.iter().map(|p| p.name.clone()).collect());
            walk_block(body, bound, out);
            bound.pop();
        }
    }
}
