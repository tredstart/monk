use super::*;

impl<'a> Checker<'a> {
    pub(super) fn check_fn(
        &mut self,
        name: &str,
        params: &[Param],
        body: &Block,
        sig: &FnSig,
    ) -> (Ty, ReturnRegion, BTreeSet<String>, Summary) {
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
                    children: Vec::new(),
                    elem_places: Vec::new(),
                    sources: Vec::new(),
                    handle_param,
                    handle_origin,
                    handle_loaded: false,
                    callee_alloc: false,
                    origins: vec![param.name.clone()],
                    origin_exact: true,
                    summary_origins: if handle_param {
                        OriginSplit {
                            fresh: BTreeSet::new(),
                            region: BTreeSet::from([Origin::Param(index)]),
                        }
                    } else {
                        OriginSplit::default()
                    },
                    invalidated: false,
                    self_ref: false,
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
        let (mut ty, mut result_regions, mut result_return_origins);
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
            let saved_returning = self.returning_expr;
            self.returning_expr = true;
            let block_ty =
                self.block_with_dest(body, &sig.ret, Some(vec![CALL_REGION]));
            self.returning_expr = saved_returning;
            let block_ty = self.resolved(&block_ty);
            result_regions = self.last_regions.clone();
            result_return_origins = self.last_return_origins.clone();
            let boxed = self.boxes_option(&sig.ret, &block_ty);
            if boxed {
                result_return_origins.fresh.insert(Origin::Local);
            }
            let mut next = self.current_summary.clone().unwrap_or_default();
            if !is_void(&block_ty) && (self.has_handle(&block_ty) || boxed) {
                next.returns
                    .extend(result_return_origins.region.iter().copied());
                next.fresh_returns
                    .extend(result_return_origins.fresh.iter().copied());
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
        // Returned fresh literals are lowered into caller-provided backing,
        // so scalar-only aggregates can return from the function's block.
        // Store checks must not use this: the backend keeps them as handles.
        let copyable = !is_void(&ty)
            && self.is_copyable_value_ty(&ty, &mut Vec::new());
        let slice_view = matches!(self.resolved(&sig.ret), Ty::Slice(_) | Ty::Growable(_))
            && matches!(ty, Ty::Array(..));
        let ret_region = if is_void(&ty) || is_void(&self.resolved(&sig.ret)) {
            ReturnRegion::Caller
        } else {
            let mut mapped: Vec<ReturnRegion> = Vec::new();
            for region in &result_regions {
                let kind = self.regions.get(*region).map(|node| node.kind);
                let mapped_region = if *region == MAIN_REGION {
                    ReturnRegion::Main
                } else if *region == CALL_REGION {
                    ReturnRegion::Caller
                } else if let Some(required) = self.required_region_name(*region) {
                    ReturnRegion::Required(required)
                } else if kind == Some(RegionKind::Block) && copyable && !slice_view {
                    ReturnRegion::Caller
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
        if !is_void(&ty) && (self.has_handle(&ty) || self.boxes_option(&sig.ret, &ty)) {
            summary.returns.extend(result_return_origins.region);
            summary.fresh_returns.extend(result_return_origins.fresh);
        }
        self.current_summary = saved_summary;
        self.summary_using = saved_using;
        self.current_fn = saved_fn;
        self.current_fn_params = saved_params;
        self.type_params = saved_type_params;
        self.ret = saved_ret;
        self.error_ty = saved_error;
        self.scopes.pop();
        (ty, ret_region, requirements, summary)
    }

    pub(super) fn block(&mut self, block: &Block, expected: &Ty) -> Ty {
        self.block_with_dest(block, expected, None)
    }

    pub(super) fn block_with_dest(
        &mut self,
        block: &Block,
        expected: &Ty,
        dest: Option<Vec<RegionId>>,
    ) -> Ty {
        self.scopes.push(HashMap::new());
        self.push_block_lifetime();
        let ty = self.block_contents(block, expected, dest);
        self.pop_block_lifetime();
        self.scopes.pop();
        ty
    }

    pub(super) fn block_in_place_with_dest(
        &mut self,
        block: &Block,
        expected: &Ty,
        dest: Option<Vec<RegionId>>,
    ) -> Ty {
        self.push_block_lifetime();
        let ty = self.block_contents(block, expected, dest);
        self.pop_block_lifetime();
        ty
    }

    pub(super) fn block_contents(
        &mut self,
        block: &Block,
        expected: &Ty,
        dest: Option<Vec<RegionId>>,
    ) -> Ty {
        self.set_last_region(self.current_lifetime());
        self.last_origins.clear();
        self.last_origins_exact = false;
        self.last_summary_origins = OriginSplit::default();
        self.last_return_origins = OriginSplit::default();
        let expected = self.resolved(expected);
        let saved_returning = self.returning_expr;
        let block_returning = saved_returning
            && dest
                .as_ref()
                .map_or(false, |d| d.len() == 1 && d[0] == CALL_REGION);
        let mut ty = Ty::Void;
        for (index, stmt) in block.stmts.iter().enumerate() {
            let last = index + 1 == block.stmts.len();
            let dest = if last { dest.clone() } else { None };
            let prev_returning = self.returning_expr;
            self.returning_expr = block_returning
                && last
                && matches!(stmt.kind, StmtKind::Expr(_));
            ty = self.stmt(stmt, if last { &expected } else { &Ty::Unknown }, dest);
            self.returning_expr = prev_returning;
        }
        self.returning_expr = saved_returning;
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

    pub(super) fn new_storage(&mut self, header_region: RegionId) -> RegionId {
        self.push_region_node(header_region, None, RegionKind::Storage)
    }

    pub(super) fn binding_storage(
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

    pub(super) fn binding_annotation(&mut self, stmt: &Stmt) -> Ty {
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

    pub(super) fn check_binding(
        &mut self,
        stmt_span: Span,
        name: &str,
        mutable: bool,
        value: &Expr,
        expected_ty: Ty,
    ) {
        self.reject_reserved(name, stmt_span);
        let home = self.current_lifetime();
        let value_ty =
            self.expr_with_dest(value, &expected_ty, Some(vec![home]));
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
        self.ensure_store_outlives(value, &ty, home, None, "binding");
        let source = self.escape_alias(value).unwrap_or(value);
        let creator = creates_value(source);
        let primary_region = regions.first().copied().unwrap_or(home);
        let (storage, refs) = self.binding_storage(source, &ty, primary_region);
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
        let unique = creator && !self_ref && !self.copied_view(value, &ty);
        let callee_alloc = self.callee_alloc_expr(value, &ty);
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
            unique,
            home,
            regions,
            storage,
            refs,
            places,
            stored,
            field_places,
            field_sources: HashMap::new(),
            children: self.graph_children(value),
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
        };
        if !mutable {
            if let Some(effects) = self.callback_effects(value) {
                self.callbacks.insert(stmt_span, effects);
            }
        }
        self.bind(name, var, stmt_span);
        self.set_last_region(self.current_lifetime());
    }

    pub(super) fn stmt(
        &mut self,
        stmt: &Stmt,
        expected: &Ty,
        dest: Option<Vec<RegionId>>,
    ) -> Ty {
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
                self.last_summary_origins = OriginSplit::default();
                self.last_return_origins = OriginSplit::default();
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
                        self.last_summary_origins = OriginSplit::default();
                        self.last_return_origins = OriginSplit::default();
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
                let value_dest = if dest_regions.is_empty() {
                    None
                } else {
                    Some(dest_regions.clone())
                };
                let value_ty = self.expr_with_dest(value, &ty, value_dest);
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
                if let ExprKind::Field { target: base, .. }
                | ExprKind::Index { target: base, .. } = &target.kind
                {
                    // A missing table key grows both backing slices.
                    if table_target.is_some() {
                        self.store_allocation(base, "inserting", target.span);
                    } else if self.boxes_option(&ty, &value_ty)
                        || (self.has_handle(&value_ty)
                            && !self.summary_origins_of(value, Some(&value_ty)).fresh.is_empty())
                    {
                        self.store_allocation(base, "storing a fresh value", value.span);
                    }
                }
                self.mark_aliased(value, &value_ty);
                let regions = self.last_regions.clone();
                let source = self.escape_alias(value).unwrap_or(value);
                let creator = creates_value(source) && !self.copied_view(value, &value_ty);
                self.typed_handle_value(value, &ty);
                self.refine(target, &value_ty);
                let primary_region = regions.first().copied().unwrap_or_else(|| self.current_region());
                let (storage, refs) = self.binding_storage(source, &value_ty, primary_region);
                if !dest_regions.is_empty() {
                    self.ensure_store_outlives_many(
                        value,
                        &value_ty,
                        &dest_regions,
                        owner_storage,
                        "assignment",
                    );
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
                let children = self.graph_children(value);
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
                        var.children = children;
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
                            var.summary_origins = OriginSplit::default();
                        }
                        var.self_ref = value_self_ref;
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
                        if let Some(var) = self.var_mut(root) {
                            Self::extend_origins(&mut var.children, &children);
                        }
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
                        Some(self.summary_origins_of(base, None).all())
                    }
                    _ => None,
                };
                if let Some(dest_origins) = summary_dest {
                    if self.has_handle(&value_ty) {
                        let value_origins = self.summary_origins_of(value, Some(&value_ty));
                        self.record_summary_store_split(&dest_origins, &value_origins);
                    }
                    if let (Some(key_expr), Some(key_ty)) = (key_expr, table_key_ty.as_ref()) {
                        if self.has_handle(key_ty) {
                            let key_origins =
                                self.summary_origins_of(key_expr, Some(key_ty)).all();
                            self.record_summary_store(&dest_origins, &key_origins);
                        }
                    }
                }
                self.set_last_region(self.current_region());
                self.last_origins.clear();
                self.last_origins_exact = false;
                self.last_summary_origins = OriginSplit::default();
                self.last_return_origins = OriginSplit::default();
                Ty::Void
            }
            StmtKind::Expr(expr) => {
                let ty = self.expr_with_dest(expr, expected, dest);
                let resolved = self.resolved(&ty);
                if has_unknown(&resolved) {
                    self.report_unresolved_type(expr.span, "expression", &resolved);
                }
                ty
            }
        }
    }

    pub(super) fn bind(&mut self, name: &str, var: Var, span: Span) {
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

    pub(super) fn refine(&mut self, target: &Expr, value: &Ty) {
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

    pub(super) fn lookup_var(&self, name: &str) -> Option<&Var> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name))
    }

    pub(super) fn lookup_var_at(&self, name: &str) -> Option<(usize, &Var)> {
        self.scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, scope)| scope.get(name).map(|var| (index, var)))
    }

    pub(super) fn outside_loop(&self, scope: usize) -> bool {
        self.loop_frames.iter().any(|&base| scope < base)
    }

    pub(super) fn note_capture(&mut self, scope: usize, name: &str) {
        let mut captured = false;
        for frame in &mut self.closure_frames {
            if scope < frame.base {
                frame.captured = true;
                Self::push_origin(&mut frame.effects.borrowed, name);
                captured = true;
            }
        }
        if captured {
            if let Some(var) = self.scopes.get_mut(scope).and_then(|scope| scope.get_mut(name)) {
                var.unique = false;
            }
        }
    }

    pub(super) fn expr_handle_origin_info(&self, expr: &Expr) -> Option<(String, bool)> {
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

    pub(super) fn expr_handle_origin(&self, expr: &Expr) -> Option<String> {
        self.expr_handle_origin_info(expr).map(|(origin, _)| origin)
    }

    pub(super) fn mark_aliased(&mut self, expr: &Expr, ty: &Ty) {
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

    pub(super) fn var_mut(&mut self, name: &str) -> Option<&mut Var> {
        self.scopes
            .iter_mut()
            .rev()
            .find_map(|scope| scope.get_mut(name))
    }

    pub(super) fn expr_self_ref(&self, expr: &Expr) -> bool {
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
                    "clone" | "transmute/deep" | "escape/deep" => args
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

    pub(super) fn moved_message(name: &str, var: &Var) -> String {
        if var.invalidated {
            format!(
                "binding `{name}` has already been moved: its storage was invalidated"
            )
        } else {
            format!("binding `{name}` has already been moved")
        }
    }

    pub(super) fn lvalue(&mut self, expr: &Expr) -> (Ty, bool) {
        let info = self.lvalue_info(expr);
        (info.ty, info.mutable)
    }

    pub(super) fn lvalue_info(&mut self, expr: &Expr) -> LvalueInfo {
        let info = self.lvalue_inner(expr);
        if self.report {
            let ty = self.resolved(&info.ty);
            self.typed_exprs.insert(expr.span, ty);
        }
        info
    }

    pub(super) fn lvalue_inner(&mut self, expr: &Expr) -> LvalueInfo {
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

    pub(super) fn expr_with_dest(
        &mut self,
        expr: &Expr,
        expected: &Ty,
        dest: Option<Vec<RegionId>>,
    ) -> Ty {
        let saved = self.dest.take();
        self.dest = dest;
        let ty = self.expr(expr, expected);
        self.dest = saved;
        ty
    }

    pub(super) fn expr(&mut self, expr: &Expr, expected: &Ty) -> Ty {
        let dest = self.dest.take();
        let actual = self.expr_inner(expr, expected, dest.as_deref());
        let own_regions = self.last_regions.clone();
        let actual = self.resolved(&actual);
        self.expect(expr.span, expected, &actual);
        let mut ty = self.resolved(&actual);
        let expected_ty = self.resolved(expected);
        if matches!(ty, Ty::IntLit) {
            match expected_ty {
                Ty::Int(int) => {
                    ty = Ty::Int(int);
                    self.refine(expr, &ty);
                }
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
            self.last_return_origins = info.return_origins.clone();
        } else {
            self.last_origins.clear();
            self.last_origins_exact = false;
            self.last_summary_origins = OriginSplit::default();
            self.last_return_origins = OriginSplit::default();
        }
        ty
    }
}
