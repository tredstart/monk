use super::super::*;
use super::FnBuilder;
use crate::check::{Int, Ty};

impl<'m, 'a> FnBuilder<'m, 'a> {
    pub(super) fn lower_if(
        &mut self,
        branches: &[IfBranch],
        otherwise: Option<&Block>,
        ty: &Ty,
    ) -> Result<Val, String> {
        let is_void = matches!(ty, Ty::Void);
        let result_slot = if is_void {
            None
        } else {
            Some(self.result_slot_for(ty))
        };
        let end = self.b.label("if_end");
        // Exclusive arms can share result space, including recursive tail calls.
        let mut high = self.storage.bytes;
        for branch in branches {
            let cond = self.lower_expr(&branch.cond)?;
            let cond_w = self.ensure_word(&cond);
            let body_lbl = self.b.label("if_body");
            let next_lbl = self.b.label("if_next");
            self.b.branch(&cond_w, &body_lbl, &next_lbl);
            self.b.start_label(&body_lbl);
            let base = self.storage.bytes;
            let value = self.lower_block(&branch.body, ty)?;
            high = self.md.frames.max(high, self.storage.bytes);
            self.storage.bytes = base;
            if self.b.open {
                if let Some(slot) = &result_slot {
                    if !matches!(value, Val::Void) {
                        self.store_result(slot, ty, &value)?;
                    }
                }
                self.b.jump(&end);
            }
            self.b.start_label(&next_lbl);
        }
        if let Some(otherwise) = otherwise {
            let value = self.lower_block(otherwise, ty)?;
            if self.b.open {
                if let Some(slot) = &result_slot {
                    if !matches!(value, Val::Void) {
                        self.store_result(slot, ty, &value)?;
                    }
                }
                self.b.jump(&end);
            }
        }
        self.storage.bytes = self.md.frames.max(self.storage.bytes, high);
        self.b.start_label(&end);
        match result_slot {
            Some(slot) => self.load_result(&slot, ty),
            None => Ok(Val::Void),
        }
    }

    pub(super) fn lower_while(&mut self, cond: &Expr, body: &Block) -> Result<Val, String> {
        let loop_lbl = self.b.label("while_loop");
        let body_lbl = self.b.label("while_body");
        let end_lbl = self.b.label("while_end");
        let outer = self.scope_slot();
        self.storage.outer_scopes.push(outer);
        self.storage.scope = None;
        self.b.start_label(&loop_lbl);
        let cond_val = self.lower_expr(cond)?;
        let cond_w = self.ensure_word(&cond_val);
        self.b.branch(&cond_w, &body_lbl, &end_lbl);
        self.b.start_label(&body_lbl);
        self.lower_block(body, &Ty::Void)?;
        let iteration = self.storage.scope.take();
        self.storage.scope = self.storage.outer_scopes.pop();
        if self.b.open {
            if let Some(slot) = &iteration {
                self.call_void("$bamm_scope_end", &[format!("l {slot}")]);
            }
            self.b.jump(&loop_lbl);
        }
        self.b.start_label(&end_lbl);
        if let Some(slot) = iteration {
            self.call_void("$bamm_scope_end", &[format!("l {slot}")]);
        }
        Ok(Val::Void)
    }

    pub(super) fn lower_match(
        &mut self,
        value: &Expr,
        arms: &[MatchArm],
        ty: &Ty,
    ) -> Result<Val, String> {
        let value_ty = self.expr_ty(value.span)?;
        let value_val = self.lower_expr(value)?;
        let val_slot = if self.md.is_unboxed_option(&value_ty) {
            let slot = self.alloc_slot(16);
            self.store_to_ptr(&slot, 0, &value_ty, &value_val)?;
            slot
        } else {
            let info = self
                .md
                .agg_info(&value_ty)
                .ok_or_else(|| format!("cannot match on non-sum type {value_ty}"))?;
            let handle = self.ptr_reg(value_val.str());
            let harg = self.handle_arg(&handle);
            let slot = self.alloc_slot(info.layout.size);
            let args = vec![
                harg,
                "l 0".to_string(),
                format!("l {slot}"),
                format!("l {}", info.layout.size.max(1)),
            ];
            self.call_void("$bamm_handle_read", &args);
            slot
        };
        let is_void = matches!(ty, Ty::Void);
        let result_slot = if is_void {
            None
        } else {
            Some(self.result_slot_for(ty))
        };
        let end = self.b.label("match_end");
        let base = self.storage.bytes;
        let mut high = base;
        for arm in arms {
            self.storage.bytes = base;
            let next = self.b.label("match_next");
            self.push_scope();
            self.lower_pattern(&arm.pattern, &val_slot, 0, &value_ty, &next)?;
            let body_val = self.lower_block(&arm.body, ty)?;
            high = self.md.frames.max(high, self.storage.bytes);
            if self.b.open {
                if let Some(slot) = &result_slot {
                    if !matches!(body_val, Val::Void) {
                        self.store_result(slot, ty, &body_val)?;
                    }
                }
                self.b.jump(&end);
            }
            self.pop_scope();
            self.b.start_label(&next);
        }
        self.storage.bytes = high;
        self.b.jump(&end);
        self.b.start_label(&end);
        match result_slot {
            Some(slot) => self.load_result(&slot, ty),
            None => Ok(Val::Void),
        }
    }

    fn lower_pattern_value(
        &mut self,
        pattern: &Pattern,
        val: Val,
        ty: &Ty,
        fail: &str,
    ) -> Result<(), String> {
        match &pattern.kind {
            PatternKind::Wildcard => Ok(()),
            PatternKind::Bind(name) => {
                self.bind_local(
                    name,
                    Local {
                        slot: String::new(),
                        value: Some(val),
                        ty: ty.clone(),
                    },
                );
                Ok(())
            }
            PatternKind::Variant { name, .. } => {
                if self.md.is_unboxed_option(ty) {
                    let slot = self.alloc_slot(16);
                    self.store_to_ptr(&slot, 0, ty, &val)?;
                    return self.lower_pattern(pattern, &slot, 0, ty, fail);
                }
                let info = self
                    .md
                    .agg_info(ty)
                    .ok_or_else(|| format!("cannot match `.{}` on non-variant type {ty}", name))?;
                let handle = self.ptr_reg(val.str());
                let harg = self.handle_arg(&handle);
                let slot = self.alloc_slot(info.layout.size);
                let args = vec![
                    harg,
                    "l 0".to_string(),
                    format!("l {slot}"),
                    format!("l {}", info.layout.size.max(1)),
                ];
                self.call_void("$bamm_handle_read", &args);
                self.lower_pattern(pattern, &slot, 0, ty, fail)
            }
        }
    }

    fn lower_pattern(
        &mut self,
        pattern: &Pattern,
        base: &str,
        offset: u64,
        ty: &Ty,
        fail: &str,
    ) -> Result<(), String> {
        match &pattern.kind {
            PatternKind::Wildcard => Ok(()),
            PatternKind::Bind(name) => {
                let val = self.load_from_ptr(base, offset, ty)?;
                self.bind_local(
                    name,
                    Local {
                        slot: String::new(),
                        value: Some(val),
                        ty: ty.clone(),
                    },
                );
                Ok(())
            }
            PatternKind::Variant { name, fields } => {
                if self.md.is_unboxed_option(ty) {
                    let Ty::Option(item) = ty else {
                        unreachable!();
                    };
                    let item = (**item).clone();
                    let raw = self.load_raw_l(base, offset);
                    let is_none = self.b.temp();
                    self.b.emit(format!("{is_none} =w ceql {raw}, 0"));
                    let hit = self.b.label("match_hit");
                    match name.as_str() {
                        "none" => {
                            self.b.branch(&is_none, &hit, fail);
                            self.b.start_label(&hit);
                            return Ok(());
                        }
                        "some" => {
                            self.b.branch(&is_none, fail, &hit);
                            self.b.start_label(&hit);
                            if let Some(field) = fields.first() {
                                let inner = self.load_from_ptr(base, offset, &item)?;
                                self.lower_pattern_value(
                                    field,
                                    inner,
                                    &item,
                                    fail,
                                )?;
                            }
                            return Ok(());
                        }
                        other => {
                            return Err(format!(
                                "type {ty} has no variant `.{other}`"
                            ));
                        }
                    }
                }
                let info = self
                    .md
                    .agg_info(ty)
                    .ok_or_else(|| format!("cannot match `.{}` on non-variant type {ty}", name))?;
                let idx = info
                    .variants
                    .iter()
                    .position(|(n, _)| n == name)
                    .ok_or_else(|| format!("type {ty} has no variant `.{name}`"))?;
                let payload_ty = info.variants[idx].1.clone();
                let tag_val =
                    self.load_from_ptr(base, offset + info.tag_offset, &Ty::Int(Int::U32))?;
                let tag_w = self.ensure_word(&tag_val);
                let hit = self.b.label("match_hit");
                let cmp = self.b.temp();
                self.b.emit(format!("{cmp} =w ceqw {tag_w}, {idx}"));
                self.b.branch(&cmp, &hit, fail);
                self.b.start_label(&hit);
                if let (Some(payload_ty), Some(field)) = (payload_ty, fields.first()) {
                    if matches!(field.kind, PatternKind::Variant { .. }) {
                        if self.md.is_unboxed_option(&payload_ty) {
                            self.lower_pattern(
                                field,
                                base,
                                offset + info.payload_offset,
                                &payload_ty,
                                fail,
                            )?;
                        } else {
                            let inner_info = self.md.agg_info(&payload_ty).ok_or_else(|| {
                                format!("cannot match nested `.{}` on {payload_ty}", name)
                            })?;
                            let inner_val = self.load_from_ptr(
                                base,
                                offset + info.payload_offset,
                                &payload_ty,
                            )?;
                            let inner_handle = self.ptr_reg(inner_val.str());
                            let harg = self.handle_arg(&inner_handle);
                            let inner_slot = self.alloc_slot(inner_info.layout.size);
                            let args = vec![
                                harg,
                                "l 0".to_string(),
                                format!("l {inner_slot}"),
                                format!("l {}", inner_info.layout.size.max(1)),
                            ];
                            self.call_void("$bamm_handle_read", &args);
                            self.lower_pattern(field, &inner_slot, 0, &payload_ty, fail)?;
                        }
                    } else {
                        self.lower_pattern(
                            field,
                            base,
                            offset + info.payload_offset,
                            &payload_ty,
                            fail,
                        )?;
                    }
                }
                Ok(())
            }
        }
    }

    pub(super) fn lower_or(
        &mut self,
        value: &Expr,
        fallback: &Expr,
        ty: &Ty,
    ) -> Result<Val, String> {
        let value_ty = self.expr_ty(value.span)?;
        let value_val = self.lower_expr(value)?;
        let handle = self.ptr_reg(value_val.str());
        let is_void = matches!(ty, Ty::Void);
        let result_slot = if is_void {
            None
        } else {
            Some(self.result_slot_for(ty))
        };
        let end = self.b.label("or_end");
        if self.md.is_unboxed_option(&value_ty) {
            let handle = self.ptr_reg(value_val.str());
            let some_lbl = self.b.label("or_some");
            let none_lbl = self.b.label("or_none");
            let is_none = self.handle_is_none(&handle);
            self.b.branch(&is_none, &none_lbl, &some_lbl);
            self.b.start_label(&some_lbl);
            let payload = Val::Handle(handle);
            if let Some(slot) = &result_slot {
                self.store_result(slot, ty, &payload)?;
            }
            self.b.jump(&end);
            self.b.start_label(&none_lbl);
            let fallback_val = self.lower_expr(fallback)?;
            let fallback_ty = self.expr_ty(fallback.span)?;
            let fallback_val = self.coerce_to(fallback_val, &fallback_ty, ty)?;
            if let Some(slot) = &result_slot {
                if !matches!(fallback_val, Val::Void) {
                    self.store_result(slot, ty, &fallback_val)?;
                }
            }
            self.b.jump(&end);
            self.b.start_label(&end);
            return match result_slot {
                Some(slot) => self.load_result(&slot, ty),
                None => Ok(Val::Void),
            };
        }
        match &value_ty {
            Ty::Option(item) => {
                let info = self
                    .md
                    .agg_info(&value_ty)
                    .ok_or_else(|| "missing option layout".to_string())?;
                let tag_val =
                    self.read_from_handle(&handle, info.tag_offset, &Ty::Int(Int::U32))?;
                let tag_w = self.ensure_word(&tag_val);
                let some_lbl = self.b.label("or_some");
                let none_lbl = self.b.label("or_none");
                let is_some = self.b.temp();
                self.b.emit(format!("{is_some} =w ceqw {tag_w}, 1"));
                self.b.branch(&is_some, &some_lbl, &none_lbl);
                self.b.start_label(&some_lbl);
                let payload = self.read_from_handle(&handle, info.payload_offset, item)?;
                if let Some(slot) = &result_slot {
                    if !matches!(payload, Val::Void) {
                        self.store_result(slot, ty, &payload)?;
                    }
                }
                self.b.jump(&end);
                self.b.start_label(&none_lbl);
                let fallback_val = self.lower_expr(fallback)?;
                let fallback_ty = self.expr_ty(fallback.span)?;
                let fallback_val = self.coerce_to(fallback_val, &fallback_ty, ty)?;
                if let Some(slot) = &result_slot {
                    if !matches!(fallback_val, Val::Void) {
                        self.store_result(slot, ty, &fallback_val)?;
                    }
                }
                self.b.jump(&end);
            }
            Ty::Result(ok, err) => {
                let info = self
                    .md
                    .agg_info(&value_ty)
                    .ok_or_else(|| "missing result layout".to_string())?;
                let tag_val =
                    self.read_from_handle(&handle, info.tag_offset, &Ty::Int(Int::U32))?;
                let tag_w = self.ensure_word(&tag_val);
                let ok_lbl = self.b.label("or_ok");
                let err_lbl = self.b.label("or_err");
                let is_ok = self.b.temp();
                self.b.emit(format!("{is_ok} =w ceqw {tag_w}, 0"));
                self.b.branch(&is_ok, &ok_lbl, &err_lbl);
                self.b.start_label(&ok_lbl);
                let payload = self.read_from_handle(&handle, info.payload_offset, ok)?;
                if let Some(slot) = &result_slot {
                    if !matches!(payload, Val::Void) {
                        self.store_result(slot, ty, &payload)?;
                    }
                }
                self.b.jump(&end);
                self.b.start_label(&err_lbl);
                let err_val = self.read_from_handle(&handle, info.payload_offset, err)?;
                self.lower_or_fail(err, err_val)?;
            }
            _ => {
                return Err(format!(
                    "`or` needs an option or result value, found {value_ty}"
                ));
            }
        }
        self.b.start_label(&end);
        match result_slot {
            Some(slot) => self.load_result(&slot, ty),
            None => Ok(Val::Void),
        }
    }

    fn lower_or_fail(&mut self, err_ty: &Ty, err_val: Val) -> Result<(), String> {
        let ret_ty = self.ret_ty.clone();
        let current_err = match &ret_ty {
            Ty::Result(_, err) => (**err).clone(),
            other => {
                return Err(format!(
                    "`or fail` needs a result return type, found {other}"
                ));
            }
        };
        self.emit_cleanups_for_return()?;
        self.storage.returning = true;
        let wrapped = if &current_err == err_ty {
            err_val
        } else {
            let info = self
                .md
                .agg_info(&current_err)
                .ok_or_else(|| format!("error type {err_ty} is not part of {current_err}"))?;
            let idx = info
                .variants
                .iter()
                .position(|(_, payload)| payload.as_ref() == Some(err_ty))
                .ok_or_else(|| format!("error type {err_ty} is not part of {current_err}"))?;
            let handle = self.stack_handle(info.layout.size, info.layout.align)?;
            let buf = self.alloc_slot(info.layout.size);
            self.store_to_ptr(
                &buf,
                info.tag_offset,
                &Ty::Int(Int::U32),
                &Val::Word(format!("{idx}")),
            )?;
            self.store_to_ptr(&buf, info.payload_offset, err_ty, &err_val)?;
            self.write_bytes_to_handle(&handle, 0, &buf, info.layout.size);
            Val::Handle(handle)
        };
        let ret_info = self
            .md
            .agg_info(&ret_ty)
            .ok_or_else(|| format!("missing result layout for {ret_ty}"))?;
        let handle = self.stack_handle(ret_info.layout.size, ret_info.layout.align)?;
        let buf = self.alloc_slot(ret_info.layout.size);
        self.store_to_ptr(
            &buf,
            ret_info.tag_offset,
            &Ty::Int(Int::U32),
            &Val::Word("1".to_string()),
        )?;
        self.store_to_ptr(&buf, ret_info.payload_offset, &current_err, &wrapped)?;
        self.write_bytes_to_handle(&handle, 0, &buf, ret_info.layout.size);
        self.emit_early_return(&Val::Handle(handle))?;
        Ok(())
    }

    pub(super) fn emit_cleanups_for_return(&mut self) -> Result<(), String> {
        let cleanups = self.cleanups.clone();
        for cleanup in cleanups.iter().rev() {
            match cleanup {
                Cleanup::Arena {
                    id_slot,
                    prev_target_slot,
                } => {
                    let id = self.load_raw_l(id_slot, 0);
                    self.call_void("$bamm_arena_close", &[format!("l {id}")]);
                    let prev = self.load_raw_l(prev_target_slot, 0);
                    let target_slot = self.ensure_target_slot();
                    let p = self.ptr_reg(&target_slot);
                    self.b.emit(format!("storel {prev}, {p}"));
                }
                Cleanup::Subarena {
                    id_slot,
                    escaped_slot,
                    prev_target_slot,
                } => {
                    let escaped = self.load_raw_l(escaped_slot, 0);
                    let clean = self.b.temp();
                    self.b.emit(format!("{clean} =w ceql {escaped}, 0"));
                    let close_lbl = self.b.label("cleanup_sub_close");
                    let done_lbl = self.b.label("cleanup_sub_done");
                    self.b.branch(&clean, &close_lbl, &done_lbl);
                    self.b.start_label(&close_lbl);
                    let id = self.load_raw_l(id_slot, 0);
                    self.call_void("$bamm_subarena_close", &[format!("l {id}")]);
                    self.b.jump(&done_lbl);
                    self.b.start_label(&done_lbl);
                    let prev = self.load_raw_l(prev_target_slot, 0);
                    let target_slot = self.ensure_target_slot();
                    let p = self.ptr_reg(&target_slot);
                    self.b.emit(format!("storel {prev}, {p}"));
                }
                Cleanup::UsingOwner { prev_target_slot } => {
                    self.call_void("$bamm_using_close", &[]);
                    let prev = self.load_raw_l(prev_target_slot, 0);
                    let target_slot = self.ensure_target_slot();
                    let p = self.ptr_reg(&target_slot);
                    self.b.emit(format!("storel {prev}, {p}"));
                }
            }
        }
        Ok(())
    }

    pub(super) fn lower_region(&mut self, name: Option<&str>, body: &Block) -> Result<Val, String> {
        let prev_target_slot = self.alloc_slot(8);
        let target = self.target_id();
        self.b.emit(format!("storel {target}, {prev_target_slot}"));
        let name_arg = match name {
            Some(name) => {
                let label = self.md.intern_cstring(name);
                format!("l {label}")
            }
            None => "l 0".to_string(),
        };
        let id = self.call_l("$bamm_arena_open", &[name_arg]);
        let id_slot = self.alloc_slot(8);
        self.b.emit(format!("storel {id}, {id_slot}"));
        let target_slot = self.ensure_target_slot();
            let target_ptr = self.ptr_reg(&target_slot);
        self.b.emit(format!("storel {id}, {target_ptr}"));
        if let Some(name) = name {
            self.regions
                .insert(name.to_string(), RegionRef::Slot(id_slot.clone()));
        }
        self.cleanups.push(Cleanup::Arena {
            id_slot: id_slot.clone(),
            prev_target_slot: prev_target_slot.clone(),
        });
        self.lower_block(body, &Ty::Void)?;
        if self.b.open {
            let id = self.load_raw_l(&id_slot, 0);
            self.call_void("$bamm_arena_close", &[format!("l {id}")]);
            let prev = self.load_raw_l(&prev_target_slot, 0);
            let target_slot = self.ensure_target_slot();
            let target_ptr = self.ptr_reg(&target_slot);
            self.b.emit(format!("storel {prev}, {target_ptr}"));
        }
        self.cleanups.pop();
        if let Some(name) = name {
            self.regions.remove(name);
        }
        Ok(Val::Void)
    }

    pub(super) fn lower_subregion(
        &mut self,
        name: Option<&str>,
        body: &Block,
        ty: &Ty,
    ) -> Result<Val, String> {
        let prev_target_slot = self.alloc_slot(8);
        let target = self.target_id();
        self.b.emit(format!("storel {target}, {prev_target_slot}"));
        let escaped_slot = self.alloc_slot(8);
        self.b.emit(format!("storel 0, {escaped_slot}"));
        let name_arg = match name {
            Some(name) => {
                let label = self.md.intern_cstring(name);
                format!("l {label}")
            }
            None => "l 0".to_string(),
        };
        let id = self.call_l("$bamm_subarena_open", &[name_arg]);
        let id_slot = self.alloc_slot(8);
        self.b.emit(format!("storel {id}, {id_slot}"));
        let target_slot = self.ensure_target_slot();
            let target_ptr = self.ptr_reg(&target_slot);
        self.b.emit(format!("storel {id}, {target_ptr}"));
        if let Some(name) = name {
            self.regions
                .insert(name.to_string(), RegionRef::Slot(id_slot.clone()));
        }
        self.cleanups.push(Cleanup::Subarena {
            id_slot: id_slot.clone(),
            escaped_slot: escaped_slot.clone(),
            prev_target_slot: prev_target_slot.clone(),
        });
        self.subregion_escapes.push(escaped_slot.clone());
        self.subregion_names.push(name.map(|s| s.to_string()));
        let result = self.lower_block(body, ty)?;
        self.subregion_names.pop();
        self.subregion_escapes.pop();
        if self.b.open {
            let escaped = self.load_raw_l(&escaped_slot, 0);
            let clean = self.b.temp();
            self.b.emit(format!("{clean} =w ceql {escaped}, 0"));
            let close_lbl = self.b.label("sub_close");
            let done_lbl = self.b.label("sub_done");
            self.b.branch(&clean, &close_lbl, &done_lbl);
            self.b.start_label(&close_lbl);
            let id = self.load_raw_l(&id_slot, 0);
            self.call_void("$bamm_subarena_close", &[format!("l {id}")]);
            self.b.jump(&done_lbl);
            self.b.start_label(&done_lbl);
            let prev = self.load_raw_l(&prev_target_slot, 0);
            let target_slot = self.ensure_target_slot();
            let target_ptr = self.ptr_reg(&target_slot);
            self.b.emit(format!("storel {prev}, {target_ptr}"));
        }
        self.cleanups.pop();
        if let Some(name) = name {
            self.regions.remove(name);
        }
        Ok(result)
    }

    pub(super) fn lower_using(
        &mut self,
        target: &Expr,
        body: &Block,
        ty: &Ty,
    ) -> Result<Val, String> {
        let ExprKind::Name(name) = &target.kind else {
            return Err("`using` takes an owning variable or region name".to_string());
        };
        let local_ty = self
            .lookup_local(name)
            .map(|l| l.ty)
            .or_else(|| self.lookup_capture(name).map(|c| c.ty));
        if let Some(local_ty) = local_ty {
            if !self.md.is_owning(&local_ty) {
                return Err(format!("`using` needs an owning value, found {local_ty}"));
            }
            let owner_val = self.lower_expr(target)?;
            let owner = self.ptr_reg(owner_val.str());
            let oarg = self.handle_arg(&owner);
            self.call_void("$bamm_owner_ensure_storage", &[oarg]);
            let oarg = self.handle_arg(&owner);
            self.call_void("$bamm_using_open", &[oarg]);
            let prev_target_slot = self.alloc_slot(8);
            let old_target = self.target_id();
            self.b
                .emit(format!("storel {old_target}, {prev_target_slot}"));
            let oarg = self.handle_arg(&owner);
            let storage = self.call_l("$bamm_owner_storage", &[oarg]);
            let target_slot = self.ensure_target_slot();
            let target_ptr = self.ptr_reg(&target_slot);
            self.b.emit(format!("storel {storage}, {target_ptr}"));
            self.cleanups.push(Cleanup::UsingOwner {
                prev_target_slot: prev_target_slot.clone(),
            });
            let result = self.lower_block_in_place(body, ty)?;
            if self.b.open {
                self.call_void("$bamm_using_close", &[]);
                let prev = self.load_raw_l(&prev_target_slot, 0);
                let target_slot = self.ensure_target_slot();
            let target_ptr = self.ptr_reg(&target_slot);
                self.b.emit(format!("storel {prev}, {target_ptr}"));
            }
            self.cleanups.pop();
            return Ok(result);
        }
        let region = self.region_id(name)?;
        let prev_target_slot = self.alloc_slot(8);
        let old_target = self.target_id();
        self.b
            .emit(format!("storel {old_target}, {prev_target_slot}"));
        let target_slot = self.ensure_target_slot();
            let target_ptr = self.ptr_reg(&target_slot);
        self.b.emit(format!("storel {region}, {target_ptr}"));
        let result = self.lower_block_in_place(body, ty)?;
        if self.b.open {
            let prev = self.load_raw_l(&prev_target_slot, 0);
            let target_slot = self.ensure_target_slot();
            let target_ptr = self.ptr_reg(&target_slot);
            self.b.emit(format!("storel {prev}, {target_ptr}"));
        }
        Ok(result)
    }
}
