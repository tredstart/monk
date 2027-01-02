use super::*;

mod control;
mod expr;
mod special;
mod storage;

pub(crate) struct FnBuilder<'m, 'a> {
    storage: storage::Storage,
    pub(crate) md: &'m mut Lowerer<'a>,
    pub(crate) b: Builder,
    pub(crate) scopes: Vec<HashMap<String, Local>>,
    pub(crate) captures: HashMap<String, Capture>,
    pub(crate) env_reg: Option<String>,
    pub(crate) subst: TypeSubst,
    pub(crate) target_slot: Option<String>,
    pub(crate) regions: HashMap<String, RegionRef>,
    pub(crate) cleanups: Vec<Cleanup>,
    pub(crate) ret_ty: Ty,
    pub(crate) slice_out_slot: Option<String>,
    pub(crate) subregion_escapes: Vec<String>,
    slot_scopes: Vec<Vec<(String, Size)>>,
    deferred_slots: Vec<(String, Size)>,
    value_deps: HashMap<String, Vec<String>>,
    block_depth: usize,
}

impl<'m, 'a> FnBuilder<'m, 'a> {
    fn new(md: &'m mut Lowerer<'a>, subst: TypeSubst, ret_ty: Ty) -> Self {
        let b = Builder::new();
        let target_slot = None;
        FnBuilder {
            storage: storage::Storage::default(),
            md,
            b,
            scopes: vec![HashMap::new()],
            captures: HashMap::new(),
            env_reg: None,
            subst,
            target_slot,
            regions: HashMap::new(),
            cleanups: Vec::new(),
            ret_ty,
            slice_out_slot: None,
            subregion_escapes: Vec::new(),
            slot_scopes: vec![Vec::new()],
            deferred_slots: Vec::new(),
            value_deps: HashMap::new(),
            block_depth: 0,
        }
    }

    pub(crate) fn resolve_ty(&self, ty: &Ty) -> Result<Ty, String> {
        let resolved = self.subst.resolve(ty);
        reject_unresolved(&resolved)?;
        Ok(resolved)
    }

    pub(crate) fn expr_ty(&self, span: Span) -> Result<Ty, String> {
        let ty = self
            .md
            .checked
            .expr_types
            .get(&span)
            .cloned()
            .ok_or_else(|| format!("missing expression type at {}", span.start))?;
        self.resolve_ty(&ty)
    }

    pub(crate) fn value_ty(&self, expr: &Expr) -> Result<Ty, String> {
        if let ExprKind::Name(name) = &expr.kind {
            if let Some(local) = self.lookup_local(name) {
                return self.resolve_ty(&local.ty);
            }
            if let Some(cap) = self.lookup_capture(name) {
                return self.resolve_ty(&cap.ty);
            }
            if let Some(ty) = self.md.global_types.get(name) {
                return self.resolve_ty(ty);
            }
        }
        self.expr_ty(expr.span)
    }

    pub(crate) fn binding_ty(&self, span: Span) -> Result<Ty, String> {
        let ty = self
            .md
            .checked
            .binding_types
            .get(&span)
            .cloned()
            .ok_or_else(|| format!("missing binding type at {}", span.start))?;
        self.resolve_ty(&ty)
    }

    pub(crate) fn call_info(&self, span: Span) -> Result<CallInfo, String> {
        let info = self
            .md
            .checked
            .calls
            .get(&span)
            .cloned()
            .ok_or_else(|| format!("missing call info at {}", span.start))?;
        let resolve = |t: &Ty| self.resolve_ty(t);
        Ok(CallInfo {
            callee: resolve(&info.callee)?,
            params: info
                .params
                .iter()
                .map(resolve)
                .collect::<Result<Vec<_>, _>>()?,
            ret: resolve(&info.ret)?,
            type_args: info
                .type_args
                .iter()
                .map(|(n, t)| Ok((n.clone(), resolve(t)?)))
                .collect::<Result<Vec<_>, String>>()?,
            generic_args: info
                .generic_args
                .iter()
                .map(|(id, t)| Ok((*id, resolve(t)?)))
                .collect::<Result<Vec<_>, String>>()?,
        })
    }

    pub(crate) fn alloc_slot(&mut self, size: u64) -> String {
        let slot = self.b.alloc_slot(size);
        let computed = Size::Fixed(align_up(size.max(1), 8));
        self.record_slot(&slot, computed);
        slot
    }

    pub(crate) fn reserve_slot(&mut self, size: Size) -> String {
        let slot = self.b.reserve_slot(size);
        self.record_slot(&slot, size);
        slot
    }

    pub(crate) fn record_slot(&mut self, slot: &str, size: Size) {
        if let Some(scope) = self.slot_scopes.last_mut() {
            scope.push((slot.to_string(), size));
        }
    }

    pub(crate) fn handle_arg(&mut self, addr: &str) -> String {
        let p = self.ptr_reg(addr);
        format!(":bamm_handle {p}")
    }

    pub(crate) fn zero_handle_slot(&mut self) -> String {
        let slot = self.alloc_slot(16);
        self.zero_slot(&slot, 16);
        slot
    }

    pub(crate) fn zero_handle_val(&mut self) -> Val {
        Val::Handle(self.zero_handle_slot())
    }

    pub(crate) fn handle_is_none(&mut self, addr: &str) -> String {
        let entry = self.load_raw_l(addr, 0);
        let t = self.b.temp();
        self.b.emit(format!("{t} =w ceql {entry}, 0"));
        t
    }

    pub(crate) fn make_slice_header(&mut self, handle: &str, offset: &str, len: &str) -> String {
        let slot = self.alloc_slot(32);
        self.copy_handle_bytes(&slot, 0, handle, 0);
        let p1 = self.temp_ptr_offset(&slot, 16);
        self.b.emit(format!("storel {offset}, {p1}"));
        let p2 = self.temp_ptr_offset(&slot, 24);
        self.b.emit(format!("storel {len}, {p2}"));
        slot
    }

    pub(crate) fn ptr_reg(&mut self, ptr: &str) -> String {
        if ptr.starts_with('%') {
            ptr.to_string()
        } else {
            let t = self.b.temp();
            self.b.emit(format!("{t} =l copy {ptr}"));
            t
        }
    }

    pub(crate) fn temp_ptr_offset(&mut self, ptr: &str, offset: u64) -> String {
        let p = self.ptr_reg(ptr);
        if offset == 0 {
            p
        } else {
            let t = self.b.temp();
            self.b.emit(format!("{t} =l add {p}, {offset}"));
            t
        }
    }

    pub(crate) fn load_raw_l(&mut self, ptr: &str, offset: u64) -> String {
        let p = self.temp_ptr_offset(ptr, offset);
        let t = self.b.temp();
        self.b.emit(format!("{t} =l loadl {p}"));
        t
    }

    pub(crate) fn zero_slot(&mut self, slot: &str, size: u64) {
        let total = align_up(size.max(1), 8);
        let mut off = 0;
        while off < total {
            let p = self.temp_ptr_offset(slot, off);
            self.b.emit(format!("storel 0, {p}"));
            off += 8;
        }
    }

    pub(crate) fn copy_handle_bytes(&mut self, dst: &str, dst_off: u64, src: &str, src_off: u64) {
        if let Some(deps) = self.value_deps.get(src).cloned() {
            for dep in deps {
                self.link_dep(dst, &dep);
            }
        }
        for i in 0..2u64 {
            let off = i * 8;
            let v = self.load_raw_l(src, src_off + off);
            let p = self.temp_ptr_offset(dst, dst_off + off);
            self.b.emit(format!("storel {v}, {p}"));
        }
    }

    pub(crate) fn copy_slice_bytes(&mut self, dst: &str, dst_off: u64, src: &str, src_off: u64) {
        if let Some(deps) = self.value_deps.get(src).cloned() {
            for dep in deps {
                self.link_dep(dst, &dep);
            }
        }
        for i in 0..4u64 {
            let off = i * 8;
            let v = self.load_raw_l(src, src_off + off);
            let p = self.temp_ptr_offset(dst, dst_off + off);
            self.b.emit(format!("storel {v}, {p}"));
        }
    }

    pub(crate) fn load_from_ptr(&mut self, ptr: &str, offset: u64, ty: &Ty) -> Result<Val, String> {
        if let Some(lay) = scalar_layout(ty) {
            let p = self.temp_ptr_offset(ptr, offset);
            let t = self.b.temp();
            match ty {
                Ty::Bool | Ty::Int(Int::U8) => {
                    self.b.emit(format!("{t} =w loadub {p}"));
                    Ok(Val::Word(t))
                }
                Ty::Int(Int::I8) => {
                    self.b.emit(format!("{t} =w loadsb {p}"));
                    Ok(Val::Word(t))
                }
                Ty::Int(Int::U16) => {
                    self.b.emit(format!("{t} =w loaduh {p}"));
                    Ok(Val::Word(t))
                }
                Ty::Int(Int::I16) => {
                    self.b.emit(format!("{t} =w loadsh {p}"));
                    Ok(Val::Word(t))
                }
                Ty::Int(Int::I32 | Int::U32) | Ty::IntLit => {
                    self.b.emit(format!("{t} =w loadw {p}"));
                    Ok(Val::Word(t))
                }
                Ty::Int(Int::I64 | Int::U64) => {
                    self.b.emit(format!("{t} =l loadl {p}"));
                    Ok(Val::Long(t))
                }
                Ty::Float(Float::F32) => {
                    self.b.emit(format!("{t} =s loads {p}"));
                    Ok(Val::Single(t))
                }
                Ty::Float(Float::F64) => {
                    self.b.emit(format!("{t} =d loadd {p}"));
                    Ok(Val::Double(t))
                }
                Ty::Ptr => {
                    self.b.emit(format!("{t} =l loadl {p}"));
                    Ok(Val::Long(t))
                }
                _ => {
                    let _ = lay;
                    let _ = (t, p);
                    Err(format!("cannot load scalar {}", ty))
                }
            }
        } else if is_slice_like(ty) {
            // The source slot can be overwritten or moved. Keep the descriptor
            // by value while sharing the backing storage through its handle.
            let slot = self.result_slot_for(ty);
            self.copy_slice_bytes(&slot, 0, ptr, offset);
            Ok(Val::Slice(slot))
        } else if self.md.is_runtime_handle(ty) {
            let slot = self.alloc_slot(16);
            self.copy_handle_bytes(&slot, 0, ptr, offset);
            Ok(Val::Handle(slot))
        } else if matches!(ty, Ty::Void) {
            Ok(Val::Void)
        } else {
            let v = self.load_raw_l(ptr, offset);
            Ok(Val::Long(v))
        }
    }

    pub(crate) fn store_to_ptr(
        &mut self,
        ptr: &str,
        offset: u64,
        ty: &Ty,
        val: &Val,
    ) -> Result<(), String> {
        if matches!(ty, Ty::Void) {
            return Ok(());
        }
        if let Some(_lay) = scalar_layout(ty) {
            let p = self.temp_ptr_offset(ptr, offset);
            match ty {
                Ty::Bool | Ty::Int(Int::I8 | Int::U8) => {
                    self.b.emit(format!("storeb {}, {p}", val.str()));
                }
                Ty::Int(Int::I16 | Int::U16) => {
                    self.b.emit(format!("storeh {}, {p}", val.str()));
                }
                Ty::Int(Int::I32 | Int::U32) | Ty::IntLit => {
                    self.b.emit(format!("storew {}, {p}", val.str()));
                }
                Ty::Int(Int::I64 | Int::U64) => {
                    self.b.emit(format!("storel {}, {p}", val.str()));
                }
                Ty::Float(Float::F32) => {
                    self.b.emit(format!("stores {}, {p}", val.str()));
                }
                Ty::Float(Float::F64) => {
                    self.b.emit(format!("stored {}, {p}", val.str()));
                }
                Ty::Ptr => {
                    self.b.emit(format!("storel {}, {p}", val.str()));
                }
                _ => return Err(format!("cannot store scalar {ty}")),
            }
            return Ok(());
        }
        if is_slice_like(ty) {
            match val {
                Val::Slice(src) => {
                    self.copy_slice_bytes(ptr, offset, src, 0);
                    return Ok(());
                }
                _ => return Err(format!("expected slice value for {ty}")),
            }
        }
        if self.md.is_runtime_handle(ty) {
            match val {
                Val::Handle(src) => {
                    self.copy_handle_bytes(ptr, offset, src, 0);
                    return Ok(());
                }
                _ => return Err(format!("expected handle value for {ty}")),
            }
        }
        let p = self.temp_ptr_offset(ptr, offset);
        self.b.emit(format!("storel {}, {p}", val.str()));
        Ok(())
    }

    pub(crate) fn emit_call_raw(
        &mut self,
        func: &str,
        args: &[String],
        ret_qty: Option<QTy>,
    ) -> Option<String> {
        let arglist = args.join(", ");
        match ret_qty {
            Some(q) => {
                let t = self.b.temp();
                self.b
                    .emit(format!("{t} ={} call {func}({arglist})", q.as_str()));
                Some(t)
            }
            None => {
                self.b.emit(format!("call {func}({arglist})"));
                None
            }
        }
    }

    pub(crate) fn call_void(&mut self, func: &str, args: &[String]) {
        self.emit_call_raw(func, args, None);
    }

    pub(crate) fn call_l(&mut self, func: &str, args: &[String]) -> String {
        self.emit_call_raw(func, args, Some(QTy::L)).unwrap()
    }

    pub(crate) fn call_handle(&mut self, func: &str, args: &[String]) -> String {
        self.emit_call_raw(func, args, Some(QTy::Handle)).unwrap()
    }

    pub(crate) fn if_option_handle_some<F>(&mut self, src: &Val, on_some: F) -> Result<(), String>
    where
        F: FnOnce(&mut Self, &str) -> Result<(), String>,
    {
        let handle = self.ptr_reg(src.str());
        let is_none = self.handle_is_none(&handle);
        let done = self.b.label("opt_none_done");
        let some = self.b.label("opt_some");
        self.b.branch(&is_none, &done, &some);
        self.b.start_label(&some);
        on_some(self, &handle)?;
        if self.b.open {
            self.b.jump(&done);
        }
        self.b.start_label(&done);
        Ok(())
    }

    pub(crate) fn option_handle_result<F>(
        &mut self,
        ty: &Ty,
        src: &Val,
        on_some: F,
    ) -> Result<Val, String>
    where
        F: FnOnce(&mut Self, &str) -> Result<Val, String>,
    {
        let handle = self.ptr_reg(src.str());
        let lay = self.md.value_layout(ty);
        let slot = self.alloc_slot(lay.size);
        self.zero_slot(&slot, lay.size);
        let is_none = self.handle_is_none(&handle);
        let done = self.b.label("opt_result_done");
        let some = self.b.label("opt_result_some");
        self.b.branch(&is_none, &done, &some);
        self.b.start_label(&some);
        let out = on_some(self, &handle)?;
        self.store_to_ptr(&slot, 0, ty, &out)?;
        self.b.jump(&done);
        self.b.start_label(&done);
        self.load_from_ptr(&slot, 0, ty)
    }

    pub(crate) fn ensure_target_slot(&mut self) -> String {
        if self.target_slot.is_none() {
            let slot = self.alloc_slot(8);
            self.target_slot = Some(slot);
        }
        self.target_slot.clone().unwrap()
    }

    pub(crate) fn target_id(&mut self) -> String {
        let slot = self.ensure_target_slot();
        self.load_raw_l(&slot, 0)
    }

    pub(crate) fn main_arena_id(&mut self) -> String {
        self.call_l("$bamm_main_arena", &[])
    }

    pub(crate) fn region_id(&mut self, name: &str) -> Result<String, String> {
        if name == "main" {
            return Ok(self.main_arena_id());
        }
        if let Some(r) = self.regions.get(name) {
            return match r {
                RegionRef::Slot(slot) => Ok(self.load_raw_l(slot.clone().as_str(), 0)),
                RegionRef::Temp(t) => Ok(t.clone()),
            };
        }
        Err(format!("region `{name}` is not active at lowering"))
    }

    pub(crate) fn lookup_local(&self, name: &str) -> Option<Local> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    pub(crate) fn lookup_capture(&self, name: &str) -> Option<Capture> {
        self.captures.get(name).cloned()
    }

    pub(crate) fn load_name(&mut self, name: &str) -> Result<Option<Val>, String> {
        if let Some(local) = self.lookup_local(name) {
            if let Some(v) = local.value {
                return Ok(Some(v));
            }
            let v = self.load_from_ptr(&local.slot, 0, &local.ty)?;
            return Ok(Some(v));
        }
        if let Some(cap) = self.lookup_capture(name) {
            let env = self
                .env_reg
                .clone()
                .ok_or_else(|| format!("capture `{name}` used without closure environment"))?;
            let v = self.load_from_ptr(&env, cap.offset, &cap.ty)?;
            return Ok(Some(v));
        }
        Ok(None)
    }

    pub(crate) fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
        self.slot_scopes.push(Vec::new());
    }

    fn keep_set(&self, key: Option<&str>) -> HashSet<String> {
        let mut keep = HashSet::new();
        let Some(key) = key else { return keep };
        let mut stack = vec![key.to_string()];
        while let Some(name) = stack.pop() {
            if !keep.insert(name.clone()) {
                continue;
            }
            if let Some(deps) = self.value_deps.get(&name) {
                stack.extend(deps.iter().cloned());
            }
        }
        keep
    }

    fn link_dep(&mut self, key: &str, dep: &str) {
        if key.starts_with('%') && dep.starts_with("%s") {
            self.value_deps
                .entry(key.to_string())
                .or_default()
                .push(dep.to_string());
        }
    }

    fn poison_slots(&mut self, slots: &[(String, Size)], keep: Option<&str>) {
        if !self.b.open {
            return;
        }
        let keep = self.keep_set(keep);
        for (slot, size) in slots {
            if keep.contains(slot) {
                continue;
            }
            self.b.lines.push(Line::Poison(slot.clone(), *size));
        }
    }

    fn value_slot(val: &Val) -> Option<&str> {
        match val {
            Val::Handle(slot) | Val::Slice(slot) => Some(slot.as_str()),
            _ => None,
        }
    }

    pub(crate) fn pop_scope(&mut self) {
        self.scopes.pop();
        if let Some(slots) = self.slot_scopes.pop() {
            self.poison_slots(&slots, None);
        }
    }

    pub(crate) fn pop_scope_keep(&mut self, result: &Val) {
        self.scopes.pop();
        if let Some(slots) = self.slot_scopes.pop() {
            self.poison_slots(&slots, Self::value_slot(result));
        }
    }

    pub(crate) fn pop_root_scope(&mut self, result: &Val) {
        self.scopes.pop();
        let keep = self.keep_set(Self::value_slot(result));
        if let Some(slots) = self.slot_scopes.pop() {
            for (slot, size) in slots {
                if !keep.contains(&slot) {
                    self.deferred_slots.push((slot, size));
                }
            }
        }
    }

    pub(crate) fn bind_local(&mut self, name: &str, local: Local) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), local);
        }
    }

    pub(crate) fn read_from_handle(
        &mut self,
        handle: &str,
        offset: u64,
        ty: &Ty,
    ) -> Result<Val, String> {
        let lay = self.md.value_layout(ty);
        let slot = self.alloc_slot(lay.size);
        let h = self.ptr_reg(handle);
        let args = vec![
            self.handle_arg(&h),
            format!("l {offset}"),
            format!("l {slot}"),
            format!("l {}", lay.size.max(1)),
        ];
        self.call_void("$bamm_handle_read", &args);
        self.load_result(&slot, ty)
    }

    pub(crate) fn write_to_handle(
        &mut self,
        handle: &str,
        offset: u64,
        ty: &Ty,
        val: &Val,
    ) -> Result<(), String> {
        self.write_to_handle_at(handle, &offset.to_string(), ty, val)
    }

    pub(crate) fn write_to_handle_at(
        &mut self,
        handle: &str,
        offset: &str,
        ty: &Ty,
        val: &Val,
    ) -> Result<(), String> {
        if matches!(ty, Ty::Void) {
            return Ok(());
        }
        let lay = self.md.value_layout(ty);
        let h = self.ptr_reg(handle);
        if is_slice_like(ty) {
            let src = match val {
                Val::Slice(s) => self.ptr_reg(s),
                _ => return Err(format!("expected slice value for {ty}")),
            };
            let args = vec![
                self.handle_arg(&h),
                format!("l {offset}"),
                format!("l {src}"),
                format!("l {}", lay.size),
            ];
            self.call_void("$bamm_handle_write", &args);
            return Ok(());
        }
        let slot = self.alloc_slot(lay.size);
        self.store_to_ptr(&slot, 0, ty, val)?;
        let src = self.ptr_reg(&slot);
        let args = vec![
            self.handle_arg(&h),
            format!("l {offset}"),
            format!("l {src}"),
            format!("l {}", lay.size),
        ];
        self.call_void("$bamm_handle_write", &args);
        Ok(())
    }

    pub(crate) fn write_bytes_to_handle(
        &mut self,
        handle: &str,
        offset: u64,
        src: &str,
        size: u64,
    ) {
        let h = self.ptr_reg(handle);
        let s = self.ptr_reg(src);
        let args = vec![
            self.handle_arg(&h),
            format!("l {offset}"),
            format!("l {s}"),
            format!("l {size}"),
        ];
        self.call_void("$bamm_handle_write", &args);
    }

    pub(crate) fn result_slot_for(&mut self, ty: &Ty) -> String {
        let lay = self.md.value_layout(ty);
        self.alloc_slot(lay.size)
    }

    pub(crate) fn store_result(&mut self, slot: &str, ty: &Ty, val: &Val) -> Result<(), String> {
        self.store_to_ptr(slot, 0, ty, val)
    }

    pub(crate) fn load_result(&mut self, slot: &str, ty: &Ty) -> Result<Val, String> {
        // A private result slot already contains a standalone descriptor.
        if is_slice_like(ty) {
            return Ok(Val::Slice(slot.to_owned()));
        }
        self.load_from_ptr(slot, 0, ty)
    }

    pub(crate) fn lower_block(&mut self, block: &Block, result_ty: &Ty) -> Result<Val, String> {
        let root = self.block_depth == 0;
        self.block_depth += 1;
        self.push_scope();
        let result = self.lower_block_in_place(block, result_ty);
        self.block_depth -= 1;
        if root {
            match &result {
                Ok(val) => self.pop_root_scope(val),
                Err(_) => self.pop_scope(),
            }
        } else {
            match &result {
                Ok(val) => self.pop_scope_keep(val),
                Err(_) => self.pop_scope(),
            }
        }
        result
    }

    pub(crate) fn lower_block_in_place(
        &mut self,
        block: &Block,
        result_ty: &Ty,
    ) -> Result<Val, String> {
        // A stack entry's cleanup slot also identifies its birth block.
        // Deep moves must leave handles from enclosing blocks untouched.
        let nested = self.storage.scope.is_some();
        if let Some(outer) = self.storage.scope.take() {
            self.storage.outer_scopes.push(outer);
        }
        let result = self.lower_block_contents(block, result_ty);
        if nested {
            if let Some(slot) = self.storage.scope.take() {
                if self.b.open {
                    self.call_void("$bamm_scope_end", &[format!("l {slot}")]);
                }
            }
            self.storage.scope = self.storage.outer_scopes.pop();
        }
        result
    }

    fn lower_block_contents(&mut self, block: &Block, result_ty: &Ty) -> Result<Val, String> {
        let mut rest = block.stmts.as_slice();
        while let Some((stmt, following)) = rest.split_first() {
            if following.is_empty() {
                return self.lower_stmt(stmt, Some(result_ty));
            }
            if let StmtKind::Let {
                name,
                mutable: true,
                value,
            } = &stmt.kind
                && let Some((init, count)) = Self::fold_new_fields(name, value, following)
            {
                self.lower_binding(name, &init, true, stmt.span)?;
                rest = &following[count..];
                continue;
            }
            self.lower_stmt(stmt, None)?;
            rest = following;
        }
        Ok(Val::Void)
    }

    // Treat consecutive stores to a fresh product as named initializers.
    // Only independent, side-effect-free operands can move before the binding.
    // Stop at the first possible observation of the default values.
    fn fold_new_fields(name: &str, value: &Expr, following: &[Stmt]) -> Option<(Expr, usize)> {
        fn independent(expr: &Expr, binding: &str) -> bool {
            match &expr.kind {
                ExprKind::Name(n) => n != binding,
                ExprKind::List(items) => items.iter().all(|item| independent(item, binding)),
                ExprKind::Bool(_)
                | ExprKind::Int(_)
                | ExprKind::Float(_)
                | ExprKind::Char(_)
                | ExprKind::Str(_)
                | ExprKind::Null => true,
                _ => false,
            }
        }

        let ExprKind::Call { callee, args } = &value.kind else {
            return None;
        };
        if !matches!(&callee.kind, ExprKind::Name(n) if n == "new") || args.len() != 1 {
            return None;
        }
        let mut fields = Vec::new();
        for stmt in following {
            let StmtKind::Assign { target, value: rhs } = &stmt.kind else {
                break;
            };
            let ExprKind::Field {
                target: base,
                name: field,
            } = &target.kind
            else {
                break;
            };
            if !matches!(&base.kind, ExprKind::Name(n) if n == name)
                || fields.iter().any(|(key, _)| key == field)
                || !independent(rhs, name)
            {
                break;
            }
            fields.push((field.clone(), rhs.clone()));
        }
        let count = fields.len();
        if count == 0 {
            return None;
        }
        let mut args = args.clone();
        args.push(Expr {
            kind: ExprKind::NamedFields(fields),
            span: value.span,
        });
        let kind = ExprKind::Call {
            callee: callee.clone(),
            args,
        };
        Some((
            Expr {
                kind,
                span: value.span,
            },
            count,
        ))
    }

    fn lower_binding(
        &mut self,
        name: &str,
        value: &Expr,
        mutable: bool,
        span: Span,
    ) -> Result<(), String> {
        let ty = self.binding_ty(span)?;
        let val = self.lower_typed(value, Some(&ty))?;
        if !mutable {
            self.bind_local(
                name,
                Local {
                    slot: String::new(),
                    value: Some(val),
                    ty,
                },
            );
            return Ok(());
        }
        let lay = self.md.value_layout(&ty);
        let slot = self.alloc_slot(lay.size);
        self.store_to_ptr(&slot, 0, &ty, &val)?;
        self.bind_local(
            name,
            Local {
                slot,
                value: None,
                ty,
            },
        );
        Ok(())
    }

    pub(crate) fn lower_stmt(&mut self, stmt: &Stmt, tail_ty: Option<&Ty>) -> Result<Val, String> {
        let result = self.lower_stmt_inner(stmt, tail_ty);
        at_span(stmt.span, result)
    }

    fn lower_stmt_inner(&mut self, stmt: &Stmt, tail_ty: Option<&Ty>) -> Result<Val, String> {
        match &stmt.kind {
            StmtKind::Let {
                name,
                mutable,
                value,
            } => {
                self.lower_binding(name, value, *mutable, stmt.span)?;
                Ok(Val::Void)
            }
            StmtKind::Assign { target, value } => {
                if let ExprKind::Name(name) = &target.kind {
                    if self.md.checked.binding_types.contains_key(&stmt.span) {
                        self.lower_binding(name, value, false, stmt.span)?;
                        return Ok(Val::Void);
                    }
                }
                self.lower_assign(target, value)?;
                Ok(Val::Void)
            }
            StmtKind::Expr(expr) => {
                let val = self.lower_typed(expr, tail_ty)?;
                if matches!(tail_ty, Some(Ty::Void)) {
                    return Ok(Val::Void);
                }
                Ok(val)
            }
        }
    }

    fn local_slot(&self, local: &Local) -> Option<String> {
        if local.value.is_none() {
            Some(local.slot.clone())
        } else {
            None
        }
    }

    fn lower_assign(&mut self, target: &Expr, value: &Expr) -> Result<(), String> {
        match &target.kind {
            ExprKind::Name(name) => {
                if let Some(local) = self.lookup_local(name) {
                    let Some(slot) = self.local_slot(&local) else {
                        return Err(format!("cannot assign to immutable `{name}`"));
                    };
                    let val = self.lower_expr(value)?;
                    let vt = self.value_ty(value)?;
                    let val = self.coerce_to(val, &vt, &local.ty)?;
                    return self.store_to_ptr(&slot, 0, &local.ty, &val);
                }
                if let Some(cap) = self.lookup_capture(name) {
                    let env = self.env_reg.clone().ok_or_else(|| {
                        format!("capture `{name}` used without closure environment")
                    })?;
                    let val = self.lower_expr(value)?;
                    let vt = self.value_ty(value)?;
                    let val = self.coerce_to(val, &vt, &cap.ty)?;
                    return self.store_to_ptr(&env, cap.offset, &cap.ty, &val);
                }
                Err(format!("cannot assign to `{name}`: not a local"))
            }
            ExprKind::Field { target: base, name } => {
                let base_ty = self.expr_ty(base.span)?;
                let base_val = self.lower_expr(base)?;
                let handle = self.ptr_reg(base_val.str());
                let (offset, field_ty) = self
                    .md
                    .field_type_offset(&base_ty, name)
                    .ok_or_else(|| format!("no field `{name}` on {base_ty}"))?;
                let val = self.lower_store_value(value, &field_ty, &handle)?;
                self.write_to_handle(&handle, offset, &field_ty, &val)?;
                Ok(())
            }
            ExprKind::Index {
                target: slice_expr,
                index,
            } => {
                let slice_ty = self.expr_ty(slice_expr.span)?;
                if self.md.table_args(&slice_ty).is_some() {
                    return self.lower_table_assign(slice_expr, index, value);
                }
                let elem_ty = match slice_ty {
                    Ty::Slice(item) | Ty::Growable(item) | Ty::Array(_, item) => *item,
                    other => return Err(format!("cannot index {other}")),
                };
                let slice_val = self.lower_expr(slice_expr)?;
                let index_val = self.lower_expr(index)?;
                let index_ty = self.value_ty(index)?;
                let index_l = self.to_size_l(index_val, &index_ty)?;
                let val = self.lower_store_value(value, &elem_ty, slice_val.str())?;
                let ptr = self.slice_at_pointer(&slice_val, &elem_ty, &index_l)?;
                self.store_to_ptr(&ptr, 0, &elem_ty, &val)
            }
            _ => Err("unsupported assignment target".to_string()),
        }
    }

    fn lower_table_assign(
        &mut self,
        table_expr: &Expr,
        index: &Expr,
        value: &Expr,
    ) -> Result<(), String> {
        let table_ty = self.expr_ty(table_expr.span)?;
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
        let table_val = self.lower_expr(table_expr)?;
        let handle = self.ptr_reg(table_val.str());
        let key_val = self.lower_store_value(index, &key_ty, &handle)?;
        let val = self.lower_store_value(value, &val_ty, &handle)?;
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
        let key_align = key_lay.align.max(1);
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
        let val_lay = self.md.value_layout(&val_ty);
        let val_size = val_lay.size.max(1);
        let val_align = val_lay.align.max(1);
        let val_slot = self.alloc_slot(val_size);
        self.store_to_ptr(&val_slot, 0, &val_ty, &val)?;
        let val_ptr = self.ptr_reg(&val_slot);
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
        let update = self.b.label("table_update");
        let insert = self.b.label("table_insert");
        let done = self.b.label("table_assign_done");
        self.b.branch(&found, &update, &insert);
        self.b.start_label(&update);
        let elem_ptr = self.call_l(
            "$bamm_slice_at",
            &[
                format!("l {values_ptr}"),
                format!("l {val_size}"),
                format!("l {idx}"),
            ],
        );
        self.store_to_ptr(&elem_ptr, 0, &val_ty, &val)?;
        self.b.jump(&done);
        self.b.start_label(&insert);
        let out_keys = self.alloc_slot(32);
        let out_vals = self.alloc_slot(32);
        self.call_void(
            "$bamm_slice_append",
            &[
                format!("l {keys_ptr}"),
                format!("l {key_ptr}"),
                format!("l {key_size}"),
                format!("l {key_align}"),
                format!("l {out_keys}"),
            ],
        );
        self.call_void(
            "$bamm_slice_append",
            &[
                format!("l {values_ptr}"),
                format!("l {val_ptr}"),
                format!("l {val_size}"),
                format!("l {val_align}"),
                format!("l {out_vals}"),
            ],
        );
        self.write_to_handle(&handle, keys_off, &keys_ty, &Val::Slice(out_keys))?;
        self.write_to_handle(&handle, values_off, &values_ty, &Val::Slice(out_vals))?;
        self.b.jump(&done);
        self.b.start_label(&done);
        Ok(())
    }

    pub(crate) fn slice_at_pointer(
        &mut self,
        slice: &Val,
        elem_ty: &Ty,
        index_l: &str,
    ) -> Result<String, String> {
        let slice_ptr = match slice {
            Val::Slice(p) => self.ptr_reg(p),
            _ => return Err("expected slice value".to_string()),
        };
        let elem_layout = self.md.value_layout(elem_ty);
        let args = vec![
            format!("l {slice_ptr}"),
            format!("l {}", elem_layout.size.max(1)),
            format!("l {index_l}"),
        ];
        Ok(self.call_l("$bamm_slice_at", &args))
    }

    fn return_header_qty(&self, ret_ty: &Ty) -> Option<QTy> {
        if matches!(ret_ty, Ty::Void) || is_slice_like(ret_ty) {
            None
        } else if let Some(q) = scalar_qty(ret_ty) {
            Some(q)
        } else if self.md.is_runtime_handle(ret_ty) {
            Some(QTy::Handle)
        } else {
            Some(QTy::L)
        }
    }

    fn finish_fn(self, symbol: &str, params: &[String], ret_qty: Option<QTy>) -> Output {
        let ret_part = match ret_qty {
            Some(q) => format!("{} ", q.as_str()),
            None => String::new(),
        };
        if self.md.needs_backing(&self.ret_ty) {
            self.md
                .frames
                .define(symbol, type_key(&self.ret_ty), self.storage.bytes);
        }
        let mut b = self.b;
        if let Some(slot) = self.target_slot {
            b.lines
                .insert(0, Line::Text(format!("  storel %target, {slot}")));
        }
        let header = format!("function {ret_part}{symbol}({}) {{\n", params.join(", "));
        Output::Function(header, b)
    }
}

fn reject_unresolved(ty: &Ty) -> Result<(), String> {
    match ty {
        Ty::Unknown | Ty::Param(_) | Ty::Generic(_) | Ty::Infer(_) => Err(format!(
            "unresolved type {ty} at lowering; add an annotation"
        )),
        Ty::Slice(t) | Ty::Growable(t) | Ty::Array(_, t) | Ty::Option(t) => {
            reject_unresolved(t)
        }
        Ty::Result(a, b) => {
            reject_unresolved(a)?;
            reject_unresolved(b)
        }
        Ty::Named(_, args) => {
            for a in args {
                reject_unresolved(a)?;
            }
            Ok(())
        }
        Ty::Fn(ps, r) | Ty::Closure(ps, r) => {
            for p in ps {
                reject_unresolved(p)?;
            }
            reject_unresolved(r)
        }
        _ => Ok(()),
    }
}

impl<'a> Lowerer<'a> {
    pub(super) fn emit_top_fn(&mut self, work: TopFnWork) -> Result<Output, String> {
        let index = *self
            .fn_items
            .get(&work.name)
            .ok_or_else(|| format!("missing function item `{}`", work.name))?;
        let item = self.program.items[index].clone();
        let ItemKind::Fn { params, body, .. } = item.kind else {
            return Err(format!("`{}` is not a function", work.name));
        };
        let sig = self
            .checked
            .values
            .get(&work.name)
            .and_then(|v| v.sig.clone())
            .ok_or_else(|| format!("missing signature for `{}`", work.name))?;
        let mut fb = FnBuilder::new(self, work.subst.clone(), Ty::Void);
        let ret_ty = fb.resolve_ty(&sig.ret)?;
        fb.ret_ty = ret_ty.clone();
        let mut param_defs = Vec::new();
        let mut value_params = Vec::new();
        for (idx, param) in params.iter().enumerate() {
            if let Some(ParamTy::Value(ty)) = sig.params.get(idx) {
                let resolved = fb.resolve_ty(ty)?;
                value_params.push(FnParam {
                    name: param.name.clone(),
                    ty: resolved,
                });
            }
        }
        let required: Vec<String> = sig.required_regions.iter().cloned().collect();
        fb.setup_signature(
            &work.symbol,
            None,
            &value_params,
            &ret_ty,
            &required,
            &mut param_defs,
        )?;
        if fb.md.needs_backing(&ret_ty) { fb.storage.mark_results(&body); }
        let result = fb.lower_block(&body, &ret_ty)?;
        let return_span = body.stmts.last().map_or(body.span, |stmt| stmt.span);
        at_span(return_span, fb.emit_return(&result, &ret_ty, &mut param_defs))?;
        let header = fb.return_header_qty(&ret_ty);
        Ok(fb.finish_fn(&work.symbol, &param_defs, header))
    }

    pub(super) fn emit_closure(&mut self, work: ClosureWork) -> Result<Output, String> {
        let mut fb = FnBuilder::new(self, work.subst.clone(), work.ret.clone());
        fb.captures = work
            .captures
            .iter()
            .map(|c| (c.name.clone(), c.clone()))
            .collect();
        let mut param_defs = Vec::new();
        let env = if work.capturing {
            fb.env_reg = Some("%e".to_string());
            Some("env %e".to_string())
        } else {
            None
        };
        fb.setup_signature_with_env(
            &work.symbol,
            env,
            &work.params,
            &work.ret,
            &[],
            &mut param_defs,
        )?;
        if fb.md.needs_backing(&work.ret) { fb.storage.mark_results(&work.body); }
        let result = fb.lower_block(&work.body, &work.ret)?;
        let return_span = work
            .body
            .stmts
            .last()
            .map_or(work.body.span, |stmt| stmt.span);
        at_span(return_span, fb.emit_return(&result, &work.ret, &mut param_defs))?;
        let header = fb.return_header_qty(&work.ret);
        Ok(fb.finish_fn(&work.symbol, &param_defs, header))
    }

    pub(super) fn emit_init_globals(&mut self) -> Result<Output, String> {
        let program = self.program;
        let mut fb = FnBuilder::new(self, TypeSubst::default(), Ty::Void);
        let param_defs = vec!["l %target".to_string()];
        fb.storage.globals = true;
        for item in &program.items {
            let ItemKind::Let { name, value } = &item.kind else {
                continue;
            };
            let Some(ty) = fb.md.global_types.get(name) else {
                continue;
            };
            let ty = fb.resolve_ty(ty)?;
            let val = fb.lower_typed(value, Some(&ty))?;
            let sym = fb.md.global_syms[name].clone();
            let p = fb.ptr_reg(&sym);
            fb.store_to_ptr(&p, 0, &ty, &val)?;
        }
        fb.b.ret(None);
        Ok(fb.finish_fn("$monk_init_globals", &param_defs, None))
    }

    pub(super) fn emit_wrapper(&mut self, main_symbol: &str, ret: &Ty) -> Result<Output, String> {
        let mut fb = FnBuilder::new(self, TypeSubst::default(), Ty::Void);
        fb.b.emit("call $bamm_init(w %argc, l %argv)");
        let main_arena = fb.main_arena_id();
        if !fb.md.global_order.is_empty() {
            fb.b.emit(format!("call $monk_init_globals(l {main_arena})"));
        }
        let mut args = Vec::new();
        if is_slice_like(ret) {
            args.push(format!("l {}", fb.alloc_slot(32)));
        }
        let _ = fb.result_args(&mut args, ret, Some(main_symbol))?;
        args.push(format!("l {main_arena}"));
        fb.emit_call_raw(main_symbol, &args, fb.return_header_qty(ret));
        if let Some(scope) = &fb.storage.scope {
            fb.b.emit(format!("call $bamm_scope_end(l {scope})"));
        }
        let mut b = fb.b;
        let shutdown = b.temp();
        b.emit(format!("{shutdown} =w call $bamm_shutdown()"));
        let bad = b.temp();
        b.emit(format!("{bad} =w ceqw {shutdown}, 0"));
        b.emit(format!("ret {bad}"));
        Ok(Output::Function(
            "export function w $main(w %argc, l %argv) {\n".into(),
            b,
        ))
    }
}

impl<'m, 'a> FnBuilder<'m, 'a> {
    fn setup_signature(
        &mut self,
        _symbol: &str,
        env: Option<String>,
        params: &[FnParam],
        ret_ty: &Ty,
        required: &[String],
        param_defs: &mut Vec<String>,
    ) -> Result<(), String> {
        self.setup_signature_with_env(_symbol, env, params, ret_ty, required, param_defs)
    }

    fn setup_signature_with_env(
        &mut self,
        _symbol: &str,
        env: Option<String>,
        params: &[FnParam],
        ret_ty: &Ty,
        required: &[String],
        param_defs: &mut Vec<String>,
    ) -> Result<(), String> {
        if let Some(e) = env {
            param_defs.push(e);
        }
        if is_slice_like(ret_ty) {
            let out = "%out".to_string();
            param_defs.push(format!("l {out}"));
            let out_slot = self.alloc_slot(8);
            self.b.emit(format!("storel {out}, {out_slot}"));
            self.slice_out_slot = Some(out_slot);
        } else {
            self.slice_out_slot = None;
        }
        if self.md.needs_backing(ret_ty) {
            param_defs.extend(["l %backing".into(), "l %caller_scope".into(), "l %caller_dest".into()]);
        }
        for (i, name) in required.iter().enumerate() {
            let p = format!("%req{i}");
            param_defs.push(format!("l {p}"));
            self.regions.insert(name.clone(), RegionRef::Temp(p));
        }
        let target = "%target".to_string();
        param_defs.push(format!("l {target}"));
        for p in params {
            let def = self.add_param(&p.name, &p.ty)?;
            param_defs.push(def);
        }
        Ok(())
    }

    fn add_param(&mut self, name: &str, ty: &Ty) -> Result<String, String> {
        let pname = self.b.temp();
        let (def, val) = if let Some(q) = scalar_qty(ty) {
            (
                format!("{} {}", q.as_str(), pname),
                Val::typed_qty(&pname, q),
            )
        } else if is_slice_like(ty) {
            (format!("l {pname}"), Val::Slice(pname.clone()))
        } else if self.md.is_runtime_handle(ty) {
            (format!(":bamm_handle {pname}"), Val::Handle(pname.clone()))
        } else {
            (format!("l {pname}"), Val::Long(pname.clone()))
        };
        self.bind_local(
            name,
            Local {
                slot: String::new(),
                value: Some(val),
                ty: ty.clone(),
            },
        );
        Ok(def)
    }

    pub(crate) fn emit_early_return(&mut self, result: &Val) -> Result<(), String> {
        let ret_ty = self.ret_ty.clone();
        let mut dummy = Vec::new();
        self.emit_return(result, &ret_ty, &mut dummy)
    }

    fn poison_return_slots(&mut self, keep: Option<&str>) {
        let mut slots = self.deferred_slots.clone();
        for scope in &self.slot_scopes {
            slots.extend(scope.iter().cloned());
        }
        self.poison_slots(&slots, keep);
    }

    fn emit_return(
        &mut self,
        result: &Val,
        ret_ty: &Ty,
        _param_defs: &mut Vec<String>,
    ) -> Result<(), String> {
        if !self.b.open {
            return Ok(());
        }
        for scope in self.storage.scope.iter().chain(self.storage.outer_scopes.iter().rev()) {
            self.b.emit(format!("call $bamm_scope_end(l {scope})"));
        }
        if matches!(ret_ty, Ty::Void) {
            self.poison_return_slots(None);
            self.b.ret(None);
            return Ok(());
        }
        if is_slice_like(ret_ty) {
            let out_slot = self
                .slice_out_slot
                .clone()
                .ok_or_else(|| "missing slice return out pointer".to_string())?;
            let out_ptr = self.load_raw_l(&out_slot, 0);
            match result {
                Val::Slice(p) => self.copy_slice_bytes(&out_ptr, 0, p, 0),
                _ => return Err("expected slice return value".to_string()),
            }
            self.poison_return_slots(None);
            self.b.ret(None);
            return Ok(());
        }
        if let Some(q) = scalar_qty(ret_ty) {
            let actual = result.qty().unwrap_or(q);
            let val = if actual == q {
                result.clone()
            } else {
                return Err(format!("return value type mismatch for {ret_ty}"));
            };
            self.poison_return_slots(None);
            self.b.ret(Some(val.str()));
            return Ok(());
        }
        if self.md.is_runtime_handle(ret_ty) {
            let addr = match result {
                Val::Handle(s) => s.clone(),
                _ => return Err(format!("expected handle return value for {ret_ty}")),
            };
            let keep = if addr.starts_with("%s") {
                Some(addr.as_str())
            } else {
                None
            };
            self.poison_return_slots(keep);
            self.b.ret(Some(&addr));
            return Ok(());
        }
        let keep = if result.str().starts_with("%s") {
            Some(result.str())
        } else {
            None
        };
        self.poison_return_slots(keep);
        self.b.ret(Some(result.str()));
        Ok(())
    }
}
