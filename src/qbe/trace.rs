use super::*;

impl<'a> Lowerer<'a> {
    pub(super) fn ensure_trace(&mut self, ty: &Ty, moving: bool) -> String {
        // An unboxed option uses the payload's entry, or a null handle.
        if self.is_unboxed_option(ty) {
            let Ty::Option(item) = ty else { unreachable!() };
            return self.ensure_trace(item, moving);
        }
        let key = type_key(ty);
        let operation = if moving { "move" } else { "escape" };
        let symbol = format!(
            "$monk_trace_{operation}_{}_{:016x}",
            escape_ident(&key),
            fnv1a(&key)
        );
        self.enqueue_work(Work::Trace {
            ty: ty.clone(),
            symbol: symbol.clone(),
            moving,
        });
        symbol
    }

    fn trace_slot(&mut self, b: &mut Builder, base: &str, offset: u64, ty: &Ty, moving: bool) {
        if !self.needs_backing(ty) {
            return;
        }
        let trace = self.ensure_trace(ty, moving);
        let slot = if offset == 0 {
            base.to_string()
        } else {
            let slot = b.temp();
            b.emit(format!("{slot} =l add {base}, {offset}"));
            slot
        };
        // Slice descriptors start with their backing handle. The runtime
        // supplies the full byte extent to the trace, independent of the view.
        b.emit(format!(
            "call $bamm_trace_child(l %ctx, l {slot}, l {trace})"
        ));
    }

    pub(super) fn emit_trace(
        &mut self,
        ty: &Ty,
        symbol: &str,
        moving: bool,
    ) -> Result<Output, String> {
        let mut b = Builder::new();
        // Type parameters can hide an unsupported payload until specialization.
        let unsupported = if moving {
            "transmute/deep does not support closures or function handles"
        } else {
            "escape/deep does not support closures, function handles or tables"
        };
        if !moving && self.table_args(ty).is_some() {
            return Err(unsupported.into());
        }
        if let Ty::Array(_, item) | Ty::Slice(item) | Ty::Growable(item) = ty {
            if self.fn_alias(item).is_some() {
                return Err(unsupported.into());
            }
            if self.needs_backing(item) {
                let stride = self.value_layout(item).size;
                let start = b.label("start");
                let test = b.label("test");
                let body = b.label("body");
                let done = b.label("done");
                b.start_label(&start);
                b.jump(&test);
                b.start_label(&test);
                b.emit(format!("%off =l phi {start} 0, {body} %next"));
                b.emit("%more =w cultl %off, %size");
                b.branch("%more", &body, &done);
                b.start_label(&body);
                b.emit("%item =l add %bytes, %off");
                self.trace_slot(&mut b, "%item", 0, item, moving);
                b.emit(format!("%next =l add %off, {stride}"));
                b.jump(&test);
                b.start_label(&done);
            }
        } else {
            let info = self
                .agg_info(ty)
                .ok_or_else(|| format!("cannot trace {ty}"))?;
            if info
                .fields
                .iter()
                .map(|(_, _, ty)| ty)
                .chain(info.variants.iter().filter_map(|(_, ty)| ty.as_ref()))
                .any(|ty| self.fn_alias(ty).is_some())
            {
                return Err(unsupported.into());
            }
            for (_, offset, field) in &info.fields {
                self.trace_slot(&mut b, "%bytes", *offset, field, moving);
            }
            if info
                .variants
                .iter()
                .any(|(_, p)| p.as_ref().is_some_and(|t| self.needs_backing(t)))
            {
                let done = b.label("done");
                b.emit(format!("%tag_addr =l add %bytes, {}", info.tag_offset));
                b.emit("%tag =w loadw %tag_addr");
                for (index, (_, payload)) in info.variants.iter().enumerate() {
                    let Some(payload) = payload else { continue };
                    if !self.needs_backing(payload) {
                        continue;
                    }
                    let hit = b.label("variant");
                    let next = b.label("next");
                    let active = b.temp();
                    b.emit(format!("{active} =w ceqw %tag, {index}"));
                    b.branch(&active, &hit, &next);
                    b.start_label(&hit);
                    self.trace_slot(&mut b, "%bytes", info.payload_offset, payload, moving);
                    b.jump(&done);
                    b.start_label(&next);
                }
                b.start_label(&done);
            }
        }
        b.ret(None);
        Ok(Output::Function(
            format!("function {symbol}(l %ctx, l %bytes, l %size) {{\n"),
            b,
        ))
    }
}
