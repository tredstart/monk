use super::*;
use crate::check::Ty;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloneKind {
    Shallow,
    Slice,
    Handle,
}

fn clone_kind(lowerer: &Lowerer, ty: &Ty) -> CloneKind {
    match ty {
        Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) => CloneKind::Slice,
        Ty::Option(_) | Ty::Result(..) => CloneKind::Handle,
        Ty::Named(..) => {
            if lowerer.agg_info(ty).is_some() {
                CloneKind::Handle
            } else {
                CloneKind::Shallow
            }
        }
        _ => CloneKind::Shallow,
    }
}

fn emit_call(b: &mut Builder, func: &str, args: &[String], ret: Option<QTy>) -> Option<String> {
    let arglist = args.join(", ");
    match ret {
        Some(q) => {
            let t = b.temp();
            b.emit(format!("{t} ={} call {func}({arglist})", q.as_str()));
            Some(t)
        }
        None => {
            b.emit(format!("call {func}({arglist})"));
            None
        }
    }
}

fn call_void(b: &mut Builder, func: &str, args: &[String]) {
    emit_call(b, func, args, None);
}

fn call_l(b: &mut Builder, func: &str, args: &[String]) -> String {
    emit_call(b, func, args, Some(QTy::L)).unwrap()
}

fn call_handle(b: &mut Builder, func: &str, args: &[String]) -> String {
    emit_call(b, func, args, Some(QTy::Handle)).unwrap()
}

fn handle_arg(addr: &str) -> String {
    format!(":bamm_handle {addr}")
}

fn ptr_reg(b: &mut Builder, ptr: &str) -> String {
    if ptr.starts_with('%') {
        ptr.to_string()
    } else {
        let t = b.temp();
        b.emit(format!("{t} =l copy {ptr}"));
        t
    }
}

fn ptr_offset(b: &mut Builder, base: &str, offset: u64) -> String {
    let base = ptr_reg(b, base);
    if offset == 0 {
        base
    } else {
        let t = b.temp();
        b.emit(format!("{t} =l add {base}, {offset}"));
        t
    }
}

fn load_l(b: &mut Builder, base: &str, offset: u64) -> String {
    let p = ptr_offset(b, base, offset);
    let t = b.temp();
    b.emit(format!("{t} =l loadl {p}"));
    t
}

fn store_l(b: &mut Builder, base: &str, offset: u64, val: &str) {
    let p = ptr_offset(b, base, offset);
    b.emit(format!("storel {val}, {p}"));
}

fn copy_meta(b: &mut Builder, dst: &str, dst_off: u64, src: &str, src_off: u64) {
    for i in 0..4u64 {
        let off = i * 8;
        let v = load_l(b, src, src_off + off);
        store_l(b, dst, dst_off + off, &v);
    }
}

fn copy_handle(b: &mut Builder, dst: &str, dst_off: u64, src: &str, src_off: u64) {
    for i in 0..2u64 {
        let off = i * 8;
        let v = load_l(b, src, src_off + off);
        store_l(b, dst, dst_off + off, &v);
    }
}

fn emit_clone_field(
    b: &mut Builder,
    lowerer: &Lowerer,
    src: &str,
    out: &str,
    dest_arena: &str,
    offset: u64,
    ty: &Ty,
    map: &str,
) -> Result<(), String> {
    match clone_kind(lowerer, ty) {
        CloneKind::Shallow => Ok(()),
        CloneKind::Slice => {
            let lay = lowerer.value_layout(ty);
            let sym = lowerer
                .clone_slices
                .get(&type_key(ty))
                .cloned()
                .ok_or_else(|| format!("missing clone helper for {ty}"))?;
            let slot = b.alloc_slot(lay.size);
            call_void(
                b,
                "$bamm_handle_read",
                &[
                    handle_arg(src),
                    format!("l {offset}"),
                    format!("l {slot}"),
                    format!("l {}", lay.size),
                ],
            );
            let out_slot = b.alloc_slot(lay.size);
            call_void(
                b,
                &sym,
                &[
                    format!("l {slot}"),
                    format!("l {dest_arena}"),
                    format!("l {out_slot}"),
                    format!("l {map}"),
                ],
            );
            call_void(
                b,
                "$bamm_handle_write",
                &[
                    handle_arg(out),
                    format!("l {offset}"),
                    format!("l {out_slot}"),
                    format!("l {}", lay.size),
                ],
            );
            Ok(())
        }
        CloneKind::Handle => {
            let lay = lowerer.value_layout(ty);
            let sym = lowerer
                .clone_handles
                .get(&type_key(ty))
                .cloned()
                .ok_or_else(|| format!("missing clone helper for {ty}"))?;
            let slot = b.alloc_slot(lay.size);
            call_void(
                b,
                "$bamm_handle_read",
                &[
                    handle_arg(src),
                    format!("l {offset}"),
                    format!("l {slot}"),
                    format!("l {}", lay.size),
                ],
            );
            let new = call_handle(
                b,
                &sym,
                &[
                    handle_arg(&slot),
                    format!("l {dest_arena}"),
                    format!("l {map}"),
                ],
            );
            copy_handle(b, &slot, 0, &new, 0);
            call_void(
                b,
                "$bamm_handle_write",
                &[
                    handle_arg(out),
                    format!("l {offset}"),
                    format!("l {slot}"),
                    format!("l {}", lay.size),
                ],
            );
            Ok(())
        }
    }
}

impl<'a> Lowerer<'a> {
    fn register_clone_type(&mut self, ty: &Ty, seen: &mut HashSet<String>) {
        let key = type_key(ty);
        if !seen.insert(key) {
            return;
        }
        match ty {
            Ty::Slice(item) | Ty::Growable(item) | Ty::Array(_, item) => {
                self.ensure_clone_slice(ty);
                if clone_kind(self, item) != CloneKind::Shallow {
                    self.register_clone_type(item, seen);
                }
            }
            Ty::Option(item) if self.is_unboxed_option(ty) => {
                self.ensure_clone_handle(ty);
                if clone_kind(self, item) != CloneKind::Shallow {
                    self.register_clone_type(item, seen);
                }
            }
            Ty::Option(_) | Ty::Result(..) | Ty::Named(..) => {
                let Some(info) = self.agg_info(ty) else {
                    return;
                };
                self.ensure_clone_handle(ty);
                for (_, _, field_ty) in info.fields {
                    if clone_kind(self, &field_ty) != CloneKind::Shallow {
                        self.register_clone_type(&field_ty, seen);
                    }
                }
                for (_, payload) in info.variants {
                    if let Some(payload_ty) = payload {
                        if clone_kind(self, &payload_ty) != CloneKind::Shallow {
                            self.register_clone_type(&payload_ty, seen);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn emit_clone_handle(&mut self, ty: &Ty, symbol: &str) -> Result<Output, String> {
        let mut seen = HashSet::new();
        self.register_clone_type(ty, &mut seen);
        if self.is_unboxed_option(ty) {
            let Ty::Option(item) = ty else {
                unreachable!();
            };
            let inner = self
                .clone_handles
                .get(&type_key(item))
                .cloned()
                .ok_or_else(|| format!("missing clone helper for {item}"))?;
            let mut b = Builder::new();
            let none_lbl = b.label("clone_none");
            let some_lbl = b.label("clone_some");
            let entry = load_l(&mut b, "%src", 0);
            let is_none = b.temp();
            b.emit(format!("{is_none} =w ceql {entry}, 0"));
            b.branch(&is_none, &none_lbl, &some_lbl);
            b.start_label(&some_lbl);
            let out = call_handle(
                &mut b,
                &inner,
                &[
                    handle_arg("%src"),
                    "l %dest".to_string(),
                    "l %map".to_string(),
                ],
            );
            b.ret(Some(&out));
            b.start_label(&none_lbl);
            let zero = b.alloc_slot(16);
            store_l(&mut b, &zero, 0, "0");
            store_l(&mut b, &zero, 8, "0");
            b.ret(Some(&zero));
            return Ok(Output::Function(
                format!("function :bamm_handle {symbol}(:bamm_handle %src, l %dest, l %map) {{\n"),
                b,
            ));
        }
        let info = self
            .agg_info(ty)
            .ok_or_else(|| format!("cannot clone {ty} as a handle"))?;
        let mut b = Builder::new();
        let existing = call_handle(
            &mut b,
            "$bamm_clone_map_get",
            &["l %map".to_string(), handle_arg("%src")],
        );
        let existing_entry = load_l(&mut b, &existing, 0);
        let found = b.temp();
        b.emit(format!("{found} =w cnel {existing_entry}, 0"));
        let hit_lbl = b.label("clone_hit");
        let miss_lbl = b.label("clone_miss");
        b.branch(&found, &hit_lbl, &miss_lbl);
        b.start_label(&hit_lbl);
        b.ret(Some(&existing));
        b.start_label(&miss_lbl);
        let alloc_fn = if info.owning {
            "$bamm_alloc_owner_in"
        } else {
            "$bamm_alloc_in"
        };
        let out = call_handle(
            &mut b,
            alloc_fn,
            &[
                "l %dest".to_string(),
                format!("l {}", info.layout.size),
                format!("l {}", info.layout.align),
            ],
        );
        call_void(
            &mut b,
            "$bamm_clone_map_put",
            &[
                "l %map".to_string(),
                handle_arg("%src"),
                handle_arg(&out),
            ],
        );
        let dest_arena = if info.owning {
            call_l(&mut b, "$bamm_owner_storage", &[handle_arg(&out)])
        } else {
            "%dest".to_string()
        };
        if info.layout.size > 0 {
            let tmp = b.alloc_slot(info.layout.size);
            call_void(
                &mut b,
                "$bamm_handle_read",
                &[
                    handle_arg("%src"),
                    "l 0".to_string(),
                    format!("l {tmp}"),
                    format!("l {}", info.layout.size),
                ],
            );
            call_void(
                &mut b,
                "$bamm_handle_write",
                &[
                    handle_arg(&out),
                    "l 0".to_string(),
                    format!("l {tmp}"),
                    format!("l {}", info.layout.size),
                ],
            );
        }
        for (_, offset, field_ty) in &info.fields {
            emit_clone_field(
                &mut b,
                self,
                "%src",
                &out,
                &dest_arena,
                *offset,
                field_ty,
                "%map",
            )?;
        }
        let needs_payload: Vec<(usize, Ty)> = info
            .variants
            .iter()
            .enumerate()
            .filter_map(|(idx, (_, payload))| match payload {
                Some(p) if clone_kind(self, p) != CloneKind::Shallow => Some((idx, p.clone())),
                _ => None,
            })
            .collect();
        if !needs_payload.is_empty() {
            let tag_slot = b.alloc_slot(4);
            call_void(
                &mut b,
                "$bamm_handle_read",
                &[
                    handle_arg("%src"),
                    format!("l {}", info.tag_offset),
                    format!("l {tag_slot}"),
                    "l 4".to_string(),
                ],
            );
            let tag = b.temp();
            b.emit(format!("{tag} =w loadw {tag_slot}"));
            let done = b.label("clone_done");
            for (idx, payload_ty) in needs_payload {
                let is = b.temp();
                b.emit(format!("{is} =w ceqw {tag}, {idx}"));
                let hit = b.label("clone_variant");
                let next = b.label("clone_next");
                b.branch(&is, &hit, &next);
                b.start_label(&hit);
                emit_clone_field(
                    &mut b,
                    self,
                    "%src",
                    &out,
                    &dest_arena,
                    info.payload_offset,
                    &payload_ty,
                    "%map",
                )?;
                b.jump(&done);
                b.start_label(&next);
            }
            b.jump(&done);
            b.start_label(&done);
        }
        b.ret(Some(&out));
        Ok(Output::Function(
            format!("function :bamm_handle {symbol}(:bamm_handle %src, l %dest, l %map) {{\n"),
            b,
        ))
    }

    pub(super) fn emit_clone_slice(&mut self, ty: &Ty, symbol: &str) -> Result<Output, String> {
        let (Ty::Slice(elem_ty) | Ty::Growable(elem_ty) | Ty::Array(_, elem_ty)) = ty else {
            return Err(format!("clone slice helper needs a slice type, found {ty}"));
        };
        let mut seen = HashSet::new();
        self.register_clone_type(ty, &mut seen);
        let elem_lay = self.value_layout(elem_ty);
        let elem_size = elem_lay.size.max(1);
        let elem_align = elem_lay.align.max(1);
        let kind = clone_kind(self, elem_ty);
        let helper = match kind {
            CloneKind::Shallow => None,
            CloneKind::Slice => Some(
                self.clone_slices
                    .get(&type_key(elem_ty))
                    .cloned()
                    .ok_or_else(|| format!("missing clone helper for {elem_ty}"))?,
            ),
            CloneKind::Handle => Some(
                self.clone_handles
                    .get(&type_key(elem_ty))
                    .cloned()
                    .ok_or_else(|| format!("missing clone helper for {elem_ty}"))?,
            ),
        };
        let mut b = Builder::new();
        if helper.is_some() {
            // Track exact views only on the current recursion path. Sibling
            // views, including identical ones, each get independent backing.
            let slot = b.alloc_slot(24);
            let fresh = emit_call(
                &mut b,
                "$bamm_clone_view_enter",
                &["l %map".into(), format!("l {slot}"), "l %src".into(), "l %out".into()],
                Some(QTy::W),
            ).unwrap();
            let cycle = b.label("clone_cycle");
            let allocate = b.label("clone_alloc");
            b.branch(&fresh, &allocate, &cycle);
            b.start_label(&cycle);
            b.ret(None);
            b.start_label(&allocate);
        }
        let len = load_l(&mut b, "%src", 24);
        let storage = call_handle(
            &mut b,
            "$bamm_alloc_array_in",
            &[
                "l %dest".to_string(),
                format!("l {len}"),
                format!("l {elem_size}"),
                format!("l {elem_align}"),
            ],
        );
        call_void(
            &mut b,
            "$bamm_slice_all",
            &[
                handle_arg(&storage),
                format!("l {elem_size}"),
                "l %out".to_string(),
            ],
        );
        if let Some(helper) = helper {
            let i_slot = b.alloc_slot(8);
            store_l(&mut b, &i_slot, 0, "0");
            let loop_lbl = b.label("clone_loop");
            let body_lbl = b.label("clone_body");
            let done_lbl = b.label("clone_done");
            b.start_label(&loop_lbl);
            let i = load_l(&mut b, &i_slot, 0);
            let more = b.temp();
            b.emit(format!("{more} =w csltl {i}, {len}"));
            b.branch(&more, &body_lbl, &done_lbl);
            b.start_label(&body_lbl);
            match kind {
                CloneKind::Slice => {
                    let sp = call_l(
                        &mut b,
                        "$bamm_slice_at",
                        &[
                            "l %src".to_string(),
                            format!("l {elem_size}"),
                            format!("l {i}"),
                        ],
                    );
                    let esrc = b.alloc_slot(elem_size);
                    copy_meta(&mut b, &esrc, 0, &sp, 0);
                    let eout = b.alloc_slot(elem_size);
                    call_void(
                        &mut b,
                        &helper,
                        &[
                            format!("l {esrc}"),
                            "l %dest".to_string(),
                            format!("l {eout}"),
                            "l %map".to_string(),
                        ],
                    );
                    let dp = call_l(
                        &mut b,
                        "$bamm_slice_at",
                        &[
                            "l %out".to_string(),
                            format!("l {elem_size}"),
                            format!("l {i}"),
                        ],
                    );
                    copy_meta(&mut b, &dp, 0, &eout, 0);
                }
                CloneKind::Handle => {
                    let sp = call_l(
                        &mut b,
                        "$bamm_slice_at",
                        &[
                            "l %src".to_string(),
                            format!("l {elem_size}"),
                            format!("l {i}"),
                        ],
                    );
                    let new = call_handle(
                        &mut b,
                        &helper,
                        &[
                            handle_arg(&sp),
                            "l %dest".to_string(),
                            "l %map".to_string(),
                        ],
                    );
                    let dp = call_l(
                        &mut b,
                        "$bamm_slice_at",
                        &[
                            "l %out".to_string(),
                            format!("l {elem_size}"),
                            format!("l {i}"),
                        ],
                    );
                    copy_handle(&mut b, &dp, 0, &new, 0);
                }
                CloneKind::Shallow => {}
            }
            let next = b.temp();
            b.emit(format!("{next} =l add {i}, 1"));
            store_l(&mut b, &i_slot, 0, &next);
            b.jump(&loop_lbl);
            b.start_label(&done_lbl);
            call_void(&mut b, "$bamm_clone_view_leave", &["l %map".into()]);
        } else {
            call_void(
                &mut b,
                "$bamm_slice_copy",
                &[
                    "l %out".to_string(),
                    "l %src".to_string(),
                    format!("l {elem_size}"),
                ],
            );
        }
        b.ret(None);
        Ok(Output::Function(
            format!("function {symbol}(l %src, l %dest, l %out, l %map) {{\n"),
            b,
        ))
    }
}
