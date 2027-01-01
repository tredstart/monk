use super::*;

impl<'a> Checker<'a> {
    pub(super) fn reset_regions(&mut self, baseline: RegionId) {
        self.regions = vec![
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
        ];
        self.region_stack = vec![baseline];
        self.lifetime_stack = vec![baseline];
        self.region_names = vec![("main".to_string(), MAIN_REGION)];
        self.required_nodes.clear();
        self.subregions.clear();
        self.callbacks.clear();
        self.dest = None;
        self.set_last_region(baseline);
    }

    pub(super) fn recompute_depths(&mut self) {
        let count = self.regions.len();
        for _ in 0..=count {
            for id in 0..count {
                let parent = self.regions[id].parent;
                let depth = match parent {
                    Some(parent) if parent < count => self.regions[parent].depth + 1,
                    _ => 0,
                };
                self.regions[id].depth = depth;
            }
        }
    }

    pub(super) fn ensure_required_region(&mut self, name: &str) -> RegionId {
        if let Some(id) = self.required_nodes.get(name) {
            return *id;
        }
        let parent = self
            .regions
            .get(CALL_REGION)
            .and_then(|node| node.parent)
            .unwrap_or(MAIN_REGION);
        let depth = self.regions.get(parent).map_or(0, |node| node.depth + 1);
        let id = self.regions.len();
        self.regions.push(RegionNode {
            parent: Some(parent),
            depth,
            name: Some(name.to_string()),
            kind: RegionKind::Required,
        });
        if let Some(caller) = self.regions.get_mut(CALL_REGION) {
            caller.parent = Some(id);
        }
        self.required_nodes.insert(name.to_string(), id);
        self.region_names.push((name.to_string(), id));
        self.recompute_depths();
        id
    }

    pub(super) fn required_region_name(&self, id: RegionId) -> Option<String> {
        self.required_nodes
            .iter()
            .find_map(|(name, node)| (*node == id).then(|| name.clone()))
    }

    pub(super) fn active_region_id(&self, name: &str) -> Option<RegionId> {
        self.region_names
            .iter()
            .rev()
            .find_map(|(existing, id)| (existing == name).then_some(*id))
    }

    pub(super) fn current_region(&self) -> RegionId {
        *self.region_stack.last().unwrap_or(&MAIN_REGION)
    }

    pub(super) fn current_lifetime(&self) -> RegionId {
        *self.lifetime_stack.last().unwrap_or(&MAIN_REGION)
    }

    pub(super) fn push_block_lifetime(&mut self) -> RegionId {
        let parent = self.current_lifetime();
        let id = self.push_region_node(parent, None, RegionKind::Block);
        self.lifetime_stack.push(id);
        id
    }

    pub(super) fn pop_block_lifetime(&mut self) {
        self.lifetime_stack.pop();
    }

    pub(super) fn fresh_regions(&self, dest: Option<&[RegionId]>) -> Vec<RegionId> {
        match dest {
            Some(dest) if !dest.is_empty() => dest.to_vec(),
            _ => vec![self.current_lifetime()],
        }
    }

    pub(super) fn is_dynamic_region(&self, id: RegionId) -> bool {
        matches!(
            self.regions.get(id).map(|node| node.kind),
            Some(
                RegionKind::Caller
                    | RegionKind::Region
                    | RegionKind::Subregion
                    | RegionKind::Required
                    | RegionKind::Storage
            )
        )
    }

    pub(super) fn is_copyable_value_ty(&self, ty: &Ty, seen: &mut Vec<String>) -> bool {
        match self.resolved(ty) {
            Ty::Void
            | Ty::Bool
            | Ty::Int(_)
            | Ty::IntLit
            | Ty::Float(_) => true,
            Ty::Array(_, item) => self.is_copyable_value_ty(&item, seen),
            Ty::Option(item) => self.is_copyable_value_ty(&item, seen),
            Ty::Result(ok, err) => {
                self.is_copyable_value_ty(&ok, seen)
                    && self.is_copyable_value_ty(&err, seen)
            }
            Ty::Named(name, args) => {
                let Some(def) = self.types.get(&name) else {
                    return false;
                };
                if def.owning {
                    return false;
                }
                if seen.contains(&name) {
                    return false;
                }
                seen.push(name.clone());
                let subst = subst_for(&def.params, &args);
                let result = match &def.shape {
                    TypeShape::Product(fields) => fields.iter().all(|(_, field)| {
                        self.is_copyable_value_ty(&substitute(field, &subst), seen)
                    }),
                    TypeShape::Union(variants) => variants.iter().all(|(_, payload)| {
                        payload.as_ref().map_or(true, |payload| {
                            self.is_copyable_value_ty(&substitute(payload, &subst), seen)
                        })
                    }),
                    TypeShape::Enum(_) => true,
                    TypeShape::Fn(_, _) => false,
                };
                seen.pop();
                result
            }
            Ty::Slice(_)
            | Ty::Growable(_)
            | Ty::Ptr
            | Ty::Fn(..)
            | Ty::Closure(..)
            | Ty::Unknown
            | Ty::Infer(_)
            | Ty::Param(_)
            | Ty::Generic(_) => false,
        }
    }

    pub(super) fn region_parent(&self) -> RegionId {
        self.current_lifetime()
    }

    pub(super) fn region_label(&self, id: RegionId) -> String {
        match self.regions.get(id) {
            Some(node) => match &node.name {
                Some(name) => name.clone(),
                None => match node.kind {
                    RegionKind::Root => "main".to_string(),
                    RegionKind::Caller => "caller".to_string(),
                    RegionKind::Block => "block".to_string(),
                    RegionKind::Region => "region".to_string(),
                    RegionKind::Subregion => "subregion".to_string(),
                    RegionKind::Required => "required region".to_string(),
                    RegionKind::Storage => "storage".to_string(),
                },
            },
            None => "unknown".to_string(),
        }
    }

    pub(super) fn push_region_node(
        &mut self,
        parent: RegionId,
        name: Option<String>,
        kind: RegionKind,
    ) -> RegionId {
        let depth = self.regions.get(parent).map_or(0, |node| node.depth + 1);
        let id = self.regions.len();
        self.regions.push(RegionNode {
            parent: Some(parent),
            depth,
            name,
            kind,
        });
        id
    }

    pub(super) fn is_ancestor(&self, ancestor: RegionId, mut node: RegionId) -> bool {
        loop {
            if node == ancestor {
                return true;
            }
            match self.regions.get(node).and_then(|n| n.parent) {
                Some(parent) => node = parent,
                None => return false,
            }
        }
    }

    pub(super) fn scan_regions(&mut self) {
        self.item_declared.clear();
        let mut active = vec!["main".to_string()];
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            self.declared_regions.clear();
            match item.kind {
                ItemKind::Fn { body, .. } => {
                    self.scan_block_regions(&body, &mut active);
                }
                ItemKind::Let { value, .. } => {
                    self.scan_expr_regions(&value, &mut active);
                }
                _ => {}
            }
            self.item_declared.push(self.declared_regions.clone());
        }
    }

    pub(super) fn scan_block_regions(&mut self, block: &Block, active: &mut Vec<String>) {
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::Let { value, .. } => {
                    self.scan_expr_regions(value, active);
                }
                StmtKind::Assign { target, value } => {
                    self.scan_expr_regions(target, active);
                    self.scan_expr_regions(value, active);
                }
                StmtKind::Expr(expr) => self.scan_expr_regions(expr, active),
            }
        }
    }

    pub(super) fn scan_expr_regions(&mut self, expr: &Expr, active: &mut Vec<String>) {
        match &expr.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::Name(_)
            | ExprKind::Type(_)
            | ExprKind::Fail => {}
            ExprKind::List(values) => {
                for value in values {
                    self.scan_expr_regions(value, active);
                }
            }
            ExprKind::NamedFields(fields) => {
                for (_, value) in fields {
                    self.scan_expr_regions(value, active);
                }
            }
            ExprKind::Field { target, .. } => self.scan_expr_regions(target, active),
            ExprKind::Variant { payload, .. } => {
                for arg in payload {
                    self.scan_expr_regions(arg, active);
                }
            }
            ExprKind::Call { callee, args } => {
                self.scan_expr_regions(callee, active);
                for arg in args {
                    self.scan_expr_regions(arg, active);
                }
            }
            ExprKind::ExternCall { args, .. } => {
                for arg in args {
                    self.scan_expr_regions(arg, active);
                }
            }
            ExprKind::Index { target, index } => {
                self.scan_expr_regions(target, active);
                self.scan_expr_regions(index, active);
            }
            ExprKind::Slice { target, start, end } => {
                self.scan_expr_regions(target, active);
                if let Some(start) = start {
                    self.scan_expr_regions(start, active);
                }
                if let Some(end) = end {
                    self.scan_expr_regions(end, active);
                }
            }
            ExprKind::Or { value, fallback } => {
                self.scan_expr_regions(value, active);
                self.scan_expr_regions(fallback, active);
            }
            ExprKind::If {
                branches,
                otherwise,
            } => {
                for branch in branches {
                    self.scan_expr_regions(&branch.cond, active);
                    self.scan_block_regions(&branch.body, active);
                }
                if let Some(otherwise) = otherwise {
                    self.scan_block_regions(otherwise, active);
                }
            }
            ExprKind::While { cond, body } => {
                self.scan_expr_regions(cond, active);
                self.scan_block_regions(body, active);
            }
            ExprKind::Match { value, arms } => {
                self.scan_expr_regions(value, active);
                for arm in arms {
                    self.scan_block_regions(&arm.body, active);
                }
            }
            ExprKind::Region { name, body } | ExprKind::Subregion { name, body } => {
                let mut pushed = false;
                if let Some(name) = name {
                    self.declared_regions.insert(name.clone());
                    if active.iter().any(|existing| existing == name) {
                        self.error(
                            expr.span,
                            format!("conflicting region `{name}`: nested duplicate"),
                        );
                    } else {
                        active.push(name.clone());
                        pushed = true;
                    }
                }
                self.scan_block_regions(body, active);
                if pushed {
                    active.pop();
                }
            }
            ExprKind::Using { target, body } => {
                self.scan_expr_regions(target, active);
                self.scan_block_regions(body, active);
            }
            ExprKind::Fn { body, .. } => self.scan_block_regions(body, active),
        }
    }

    pub(super) fn region_expr(&mut self, name: &Option<String>, body: &Block, span: Span) -> Ty {
        let parent = self.region_parent();
        let id = self.push_region_node(parent, name.clone(), RegionKind::Region);
        let mut pushed_name = false;
        if let Some(name) = name {
            if self.required_nodes.contains_key(name) {
                self.error(
                    span,
                    format!("conflicting region `{name}`: already required by `using`"),
                );
            } else if self
                .region_names
                .iter()
                .any(|(existing, _)| existing == name)
            {
                self.error(
                    span,
                    format!("conflicting region `{name}`: nested duplicate"),
                );
            } else {
                self.region_names.push((name.clone(), id));
                pushed_name = true;
            }
        }
        self.region_stack.push(id);
        self.lifetime_stack.push(id);
        self.block(body, &Ty::Unknown);
        self.lifetime_stack.pop();
        self.region_stack.pop();
        if pushed_name {
            self.region_names.retain(|(_, region)| *region != id);
        }
        self.set_last_region(self.current_lifetime());
        Ty::Void
    }

    pub(super) fn subregion_expr(&mut self, name: &Option<String>, body: &Block, span: Span) -> Ty {
        let parent = self.region_parent();
        let dynamic_parent = self.current_region();
        let label = name.clone().unwrap_or_else(|| "subregion".to_string());
        let id = self.push_region_node(parent, name.clone(), RegionKind::Subregion);
        if let Some(name) = name {
            if self.required_nodes.contains_key(name) {
                self.error(
                    span,
                    format!("conflicting region `{name}`: already required by `using`"),
                );
            } else if self
                .region_names
                .iter()
                .any(|(existing, _)| existing == name)
            {
                self.error(
                    span,
                    format!("conflicting region `{name}`: nested duplicate"),
                );
            } else {
                self.region_names.push((name.clone(), id));
            }
        }
        self.region_stack.push(id);
        self.lifetime_stack.push(id);
        self.subregions.push(SubregionFrame {
            id,
            parent: dynamic_parent,
            escape_block: None,
        });
        let ty = self.block(body, &Ty::Unknown);
        self.lifetime_stack.pop();
        let escaped = self.subregions.last().and_then(|frame| frame.escape_block).is_some();
        self.subregions.pop();
        if !escaped {
            if self.region_stack.last() == Some(&id) {
                self.region_stack.pop();
            }
            self.region_names.retain(|(_, region)| *region != id);
            if !is_void(&ty)
                && self
                    .last_regions
                    .iter()
                    .any(|region| self.is_ancestor(id, *region))
            {
                self.error(
                    body.span,
                    format!(
                        "value created in subregion `{label}` does not outlive it; use `escape`"
                    ),
                );
            }
        }
        if is_void(&ty) {
            self.set_last_region(self.current_region());
        }
        self.last_origins.clear();
        self.last_origins_exact = false;
        ty
    }

    pub(super) fn using_expr(
        &mut self,
        target: &Expr,
        body: &Block,
        dest: Option<&[RegionId]>,
    ) -> Ty {
        let ExprKind::Name(name) = &target.kind else {
            self.error(
                target.span,
                "`using` takes an owning variable or region name",
            );
            return self.block_in_place_with_dest(body, &Ty::Unknown, dest.map(|d| d.to_vec()));
        };
        if self.types.contains_key(name) || builtin_type_name(name) {
            self.error(
                target.span,
                format!("`using` takes an owning variable or region, not type `{name}`"),
            );
            return self.block_in_place_with_dest(body, &Ty::Unknown, dest.map(|d| d.to_vec()));
        }
        let region = if let Some((index, var)) = self
            .lookup_var_at(name)
            .map(|(index, var)| (index, var.clone()))
        {
            if self.report {
                let ty = self.resolved(&var.ty);
                self.typed_exprs.insert(target.span, ty);
            }
            self.note_capture(index, name);
            let value_region = var
                .regions
                .first()
                .copied()
                .unwrap_or_else(|| self.current_region());
            if !matches!(var.ty, Ty::Unknown) && !self.owns(&var.ty) {
                self.error(
                    target.span,
                    format!("`using` needs an owning value, found {}", var.ty),
                );
                value_region
            } else if let Some(storage) = var.storage {
                storage
            } else {
                let storage = self.new_storage(value_region);
                if let Some(binding) = self.var_mut(name) {
                    binding.storage = Some(storage);
                }
                storage
            }
        } else if let Some(id) = self.active_region_id(name) {
            id
        } else {
            self.require_region(name, target.span)
        };
        let using_param = self.lookup_var(name).and_then(|var| {
            let mut indices = BTreeSet::new();
            for origin in var.summary_origins.all() {
                if let Some(index) = Self::summary_param_index(origin) {
                    indices.insert(index);
                }
            }
            (indices.len() == 1).then(|| *indices.iter().next().unwrap())
        });
        self.summary_using.push(using_param);
        self.region_stack.push(region);
        let ty = self.block_in_place_with_dest(body, &Ty::Unknown, dest.map(|d| d.to_vec()));
        self.region_stack.pop();
        self.summary_using.pop();
        if is_void(&ty) {
            self.set_last_region(self.current_region());
        }
        ty
    }

    pub(super) fn require_region(&mut self, name: &str, span: Span) -> RegionId {
        let id = self.ensure_required_region(name);
        match &self.current_fn {
            Some(function) if function != "main" => {
                self.fn_requirements.insert(name.to_string());
            }
            _ => self.error(span, format!("unknown region `{name}`")),
        }
        id
    }

    pub(super) fn closure_expr(
        &mut self,
        params: &[Param],
        body: &Block,
        expected: &Ty,
        span: Span,
    ) -> Ty {
        let outer_region = self.current_region();
        let expected_fn = match self.fn_ty(expected) {
            Some(Ty::Fn(fn_params, ret)) if fn_params.len() == params.len() => {
                Some((fn_params, *ret))
            }
            _ => None,
        };
        let expected_params = expected_fn.as_ref().map(|(params, _)| params.clone());
        let expected_ret = expected_fn.map_or(Ty::Unknown, |(_, ret)| ret);
        let mut scope = HashMap::new();
        let mut tys = Vec::new();
        for (index, param) in params.iter().enumerate() {
            self.reject_reserved(&param.name, param.span);
            let ty = expected_params
                .as_ref()
                .and_then(|params| params.get(index).cloned())
                .unwrap_or_else(|| self.fresh());
            let handle_origin = Some(format!("{CLOSURE_PARAM_ORIGIN}{}", param.name));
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
                    home: outer_region,
                    regions: vec![outer_region],
                    storage: None,
                    refs: Vec::new(),
                    places: if self.has_handle(&ty) {
                        vec![outer_region]
                    } else {
                        Vec::new()
                    },
                    stored: Vec::new(),
                    field_places: HashMap::new(),
                    field_sources: HashMap::new(),
                    children: Vec::new(),
                    elem_places: Vec::new(),
                    sources: Vec::new(),
                    handle_param: false,
                    handle_origin,
                    handle_loaded: false,
                    callee_alloc: false,
                    origins: Vec::new(),
                    origin_exact: false,
                    summary_origins: OriginSplit::default(),
                    invalidated: false,
                    self_ref: false,
                },
            );
            tys.push(ty);
        }
        let base = self.scopes.len();
        self.scopes.push(scope);
        self.closure_frames.push(ClosureFrame {
            params: params.iter().map(|p| p.name.clone()).collect(),
            effects: CallbackEffects::default(),
            base,
            captured: false,
        });
        let saved_fixed = self.allow_fixed_array;
        self.allow_fixed_array = false;
        let ret = self.block(body, &expected_ret);
        self.allow_fixed_array = saved_fixed;
        let ret = self.resolved(&ret);
        let frame = self.closure_frames.pop().unwrap();
        let captured = frame.captured;
        self.callbacks.insert(span, frame.effects);
        self.scopes.pop();
        self.set_last_region(outer_region);
        let tys: Vec<Ty> = tys.iter().map(|ty| self.resolved(ty)).collect();
        if captured {
            Ty::Closure(tys, Box::new(ret))
        } else {
            Ty::Fn(tys, Box::new(ret))
        }
    }

    pub(super) fn check_error_propagation(&mut self, err: &Ty, span: Span) {
        let err = self.resolved(err);
        if matches!(err, Ty::Unknown) {
            return;
        }
        let current = match self.error_ty.clone() {
            Some(current) => self.resolved(&current),
            None => {
                let ret = self.resolved(&self.ret);
                if matches!(ret, Ty::Infer(_)) {
                    let ok = self.fresh();
                    let err_union = self.fresh();
                    let result = Ty::Result(Box::new(ok), Box::new(err_union.clone()));
                    self.unify_types(&ret, &result);
                    self.unify_types(&err_union, &err);
                    let inferred = self.resolved(&err_union);
                    self.error_ty = Some(inferred);
                    return;
                }
                self.error(span, "`or fail` needs a result return type");
                return;
            }
        };
        let mark = self.infer.checkpoint();
        if self.unify_types(&current, &err) {
            return;
        }
        self.infer.rollback(mark);
        if let Some(variants) = self.variants_of(&current) {
            for (_, payload) in variants {
                let Some(payload) = payload else {
                    continue;
                };
                let mark = self.infer.checkpoint();
                if self.unify_types(&payload, &err) {
                    return;
                }
                self.infer.rollback(mark);
            }
        }
        self.error(span, format!("error type {err} is not part of {current}"));
    }

    pub(super) fn check_error_region(&mut self, err: &Ty, regions: &[RegionId], span: Span) {
        let err = self.resolved(err);
        if matches!(
            err,
            Ty::Unknown
                | Ty::Infer(_)
                | Ty::Void
                | Ty::Bool
                | Ty::Int(_)
                | Ty::IntLit
                | Ty::Float(_)
        ) {
            return;
        }
        let Some(region) = regions
            .iter()
            .copied()
            .find(|region| !self.region_outlives_fn(*region))
        else {
            return;
        };
        let label = self.region_label(region);
        self.error(
            span,
            format!(
                "`or fail` cannot propagate {err} allocated in region `{label}`, which does not outlive the function; allocate the error payload in `main`, the caller region, or a required region"
            ),
        );
    }

    pub(super) fn region_outlives_fn(&self, mut region: RegionId) -> bool {
        for _ in 0..self.regions.len() {
            let Some(node) = self.regions.get(region) else {
                return false;
            };
            match node.kind {
                RegionKind::Root | RegionKind::Caller | RegionKind::Required => return true,
                RegionKind::Block | RegionKind::Region | RegionKind::Subregion => return false,
                RegionKind::Storage => match node.parent {
                    Some(parent) => region = parent,
                    None => return false,
                },
            }
        }
        false
    }

    pub(super) fn owns(&self, ty: &Ty) -> bool {
        match self.resolved(ty) {
            Ty::Named(name, _) => self.types.get(&name).map_or(false, |def| def.owning),
            _ => false,
        }
    }

    pub(super) fn has_owning(&self, ty: &Ty) -> bool {
        self.has_owning_seen(ty, &mut Vec::new())
    }

    pub(super) fn has_owning_seen(&self, ty: &Ty, seen: &mut Vec<String>) -> bool {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) => false,
            Ty::Option(item) => self.has_owning_seen(item, seen),
            Ty::Result(ok, err) => {
                self.has_owning_seen(ok, seen) || self.has_owning_seen(err, seen)
            }
            Ty::Named(name, args) => {
                let Some(def) = self.types.get(name) else {
                    return false;
                };
                if def.owning {
                    return true;
                }
                if seen.contains(name) {
                    return false;
                }
                seen.push(name.clone());
                let subst = subst_for(&def.params, args);
                let result = match &def.shape {
                    TypeShape::Product(fields) => fields
                        .iter()
                        .any(|(_, ty)| self.has_owning_seen(&substitute(ty, &subst), seen)),
                    TypeShape::Union(variants) => variants.iter().any(|(_, payload)| {
                        payload.as_ref().map_or(false, |ty| {
                            self.has_owning_seen(&substitute(ty, &subst), seen)
                        })
                    }),
                    TypeShape::Enum(_) | TypeShape::Fn(_, _) => false,
                };
                seen.pop();
                result
            }
            _ => false,
        }
    }

    pub(super) fn has_handle(&self, ty: &Ty) -> bool {
        match self.resolved(ty) {
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) | Ty::Option(_) | Ty::Result(..) => {
                true
            }
            Ty::Named(name, _) => self.types.get(&name).map_or(false, |def| {
                def.owning
                    || matches!(
                        def.shape,
                        TypeShape::Product(_) | TypeShape::Union(_) | TypeShape::Enum(_)
                    )
            }),
            _ => false,
        }
    }

    /// A shallow `copy` of a scalar-only product copies its bytes and needs no
    /// live source afterward; types containing handles still need the source
    /// storage to outlive the destination.
    pub(super) fn has_nested_handle(&self, ty: &Ty, seen: &mut Vec<String>) -> bool {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) => true,
            Ty::Option(item) => self.has_nested_handle(item, seen),
            Ty::Result(ok, err) => {
                self.has_nested_handle(ok, seen) || self.has_nested_handle(err, seen)
            }
            Ty::Named(name, args) => {
                let Some(def) = self.types.get(name) else {
                    return false;
                };
                if def.owning {
                    return true;
                }
                if seen.contains(name) {
                    return false;
                }
                seen.push(name.clone());
                let subst = subst_for(&def.params, args);
                let result = match &def.shape {
                    TypeShape::Product(fields) => fields.iter().any(|(_, ty)| {
                        self.has_nested_handle(&substitute(ty, &subst), seen)
                    }),
                    TypeShape::Union(variants) => variants.iter().any(|(_, payload)| {
                        payload.as_ref().map_or(false, |ty| {
                            self.has_nested_handle(&substitute(ty, &subst), seen)
                        })
                    }),
                    TypeShape::Enum(_) | TypeShape::Fn(_, _) => false,
                };
                seen.pop();
                result
            }
            _ => false,
        }
    }
}
