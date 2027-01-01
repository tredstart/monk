use super::*;

impl<'a> Checker<'a> {
    pub(super) fn slice_expr(
        &mut self,
        target: &Expr,
        start: &Option<Box<Expr>>,
        end: &Option<Box<Expr>>,
        span: Span,
    ) -> Ty {
        let ty = self.expr(target, &Ty::Unknown);
        let regions = self.last_regions.clone();
        if let Some(start) = start {
            self.size_expr(start);
        }
        if let Some(end) = end {
            self.size_expr(end);
        }
        self.set_last_regions(&regions);
        let ty = self.resolved(&ty);
        match &ty {
            Ty::Slice(item) => Ty::Slice(item.clone()),
            Ty::Growable(item) | Ty::Array(_, item) => Ty::Slice(item.clone()),
            Ty::Infer(_) => {
                let item = self.fresh();
                let slice = Ty::Slice(Box::new(item));
                self.unify_types(&ty, &slice);
                slice
            }
            Ty::Unknown => Ty::Unknown,
            other => {
                self.error(span, format!("type {other} cannot be sliced"));
                Ty::Unknown
            }
        }
    }

    pub(super) fn or_expr(
        &mut self,
        value: &Expr,
        fallback: &Expr,
        _expected: &Ty,
        dest: Option<&[RegionId]>,
    ) -> Ty {
        let fail = matches!(fallback.kind, ExprKind::Fail);
        let value_dest = if fail {
            Some(vec![CALL_REGION])
        } else {
            dest.map(|d| d.to_vec())
        };
        let ty = self.expr_with_dest(value, &Ty::Unknown, value_dest);
        let ty = self.resolved(&ty);
        let value_regions = self.last_regions.clone();
        let error_regions = self
            .value_regions
            .get(&value.span)
            .filter(|info| !info.stored.is_empty())
            .map(|info| info.stored.clone())
            .unwrap_or_else(|| value_regions.clone());
        let value_state = self.capture_state();
        let mut fallback_regions = None;
        let mut eval_fallback = false;
        let result = match ty {
            Ty::Option(item) => {
                if fail {
                    self.error(
                        fallback.span,
                        "`or fail` needs a result; options use `or <expr>`",
                    );
                    self.early_returns.push(value_state.clone());
                } else {
                    self.expr_with_dest(fallback, &item, dest.map(|d| d.to_vec()));
                    fallback_regions = Some(self.last_regions.clone());
                    eval_fallback = true;
                }
                *item
            }
            Ty::Result(item, err) => {
                if fail {
                    self.early_returns.push(value_state.clone());
                    self.check_error_propagation(&err, fallback.span);
                    self.check_error_region(&err, &error_regions, fallback.span);
                } else {
                    self.error(
                        fallback.span,
                        "a result has no `or <expr>` form; use `or fail` or match",
                    );
                    self.expr_with_dest(fallback, &Ty::Unknown, dest.map(|d| d.to_vec()));
                    fallback_regions = Some(self.last_regions.clone());
                    eval_fallback = true;
                }
                *item
            }
            Ty::Infer(id) => {
                let receiver = Ty::Infer(id);
                if fail {
                    let ok = self.fresh();
                    let err = self.fresh();
                    let result = Ty::Result(Box::new(ok.clone()), Box::new(err.clone()));
                    self.unify_types(&receiver, &result);
                    self.early_returns.push(value_state.clone());
                    self.check_error_propagation(&err, fallback.span);
                    let resolved = self.resolved(&err);
                    self.check_error_region(&resolved, &error_regions, fallback.span);
                    ok
                } else {
                    let item = self.fresh();
                    let option = Ty::Option(Box::new(item.clone()));
                    self.unify_types(&receiver, &option);
                    self.expr_with_dest(fallback, &item, dest.map(|d| d.to_vec()));
                    fallback_regions = Some(self.last_regions.clone());
                    eval_fallback = true;
                    item
                }
            }
            Ty::Unknown => {
                if !fail {
                    self.expr_with_dest(fallback, &Ty::Unknown, dest.map(|d| d.to_vec()));
                    fallback_regions = Some(self.last_regions.clone());
                    eval_fallback = true;
                } else {
                    self.early_returns.push(value_state.clone());
                }
                Ty::Unknown
            }
            other => {
                if fail {
                    self.error(
                        fallback.span,
                        format!("`or fail` needs a result, found {other}"),
                    );
                    self.early_returns.push(value_state.clone());
                } else {
                    self.error(
                        fallback.span,
                        format!("`or` needs an option, found {other}"),
                    );
                    self.expr_with_dest(fallback, &Ty::Unknown, dest.map(|d| d.to_vec()));
                    fallback_regions = Some(self.last_regions.clone());
                    eval_fallback = true;
                }
                Ty::Unknown
            }
        };
        if eval_fallback {
            let fallback_state = self.capture_state();
            self.merge_states(&value_state, &[value_state.clone(), fallback_state]);
        }
        let mut result_regions = value_regions;
        if let Some(fallback_regions) = fallback_regions {
            Self::push_regions(&mut result_regions, &fallback_regions);
        }
        self.set_last_regions(&result_regions);
        self.resolved(&result)
    }

    pub(super) fn capture_state(&self) -> Vec<HashMap<String, Var>> {
        self.scopes.clone()
    }

    pub(super) fn restore_state(&mut self, state: &[HashMap<String, Var>]) {
        self.scopes = state.to_vec();
    }

    pub(super) fn merge_states(
        &mut self,
        base: &[HashMap<String, Var>],
        states: &[Vec<HashMap<String, Var>>],
    ) {
        if states.is_empty() {
            self.scopes = base.to_vec();
            return;
        }
        let mut merged = base.to_vec();
        for si in 0..merged.len() {
            let names: Vec<String> = merged[si].keys().cloned().collect();
            for name in names {
                let mut alive = true;
                let mut dead = true;
                let mut unique = true;
                let mut regions = Vec::new();
                let mut refs = Vec::new();
                let mut places = Vec::new();
                let mut stored = Vec::new();
                let mut field_places: HashMap<String, Vec<RegionId>> = HashMap::new();
                let mut field_sources: HashMap<String, Vec<String>> = HashMap::new();
                let mut elem_places = Vec::new();
                let mut sources = Vec::new();
                let mut children = Vec::new();
                let mut origins = Vec::new();
                let mut origin_exact = true;
                let mut summary_origins = OriginSplit::default();
                let mut invalidated = false;
                let mut self_ref = false;
                let mut ty = merged[si][&name].ty.clone();
                let mut storage = merged[si][&name].storage;
                let mut first_storage = true;
                let mut storage_matches = true;
                for state in states {
                    match state.get(si).and_then(|scope| scope.get(&name)) {
                        Some(var) => {
                            alive &= var.alive;
                            dead &= var.dead;
                            unique &= var.unique;
                            for region in &var.regions {
                                Self::push_region(&mut regions, *region);
                            }
                            for region in &var.refs {
                                if !refs.contains(region) {
                                    refs.push(*region);
                                }
                            }
                            for region in &var.places {
                                if !places.contains(region) {
                                    places.push(*region);
                                }
                            }
                            for region in &var.stored {
                                if !stored.contains(region) {
                                    stored.push(*region);
                                }
                            }
                            for (field, regions) in &var.field_places {
                                let entry = field_places.entry(field.clone()).or_default();
                                for region in regions {
                                    if !entry.contains(region) {
                                        entry.push(*region);
                                    }
                                }
                            }
                            for (field, names) in &var.field_sources {
                                let entry = field_sources.entry(field.clone()).or_default();
                                for source in names {
                                    Self::push_origin(entry, source);
                                }
                            }
                            Self::extend_origins(&mut children, &var.children);
                            for source in &var.sources {
                                Self::push_origin(&mut sources, source);
                            }
                            for region in &var.elem_places {
                                if !elem_places.contains(region) {
                                    elem_places.push(*region);
                                }
                            }
                            Self::extend_origins(&mut origins, &var.origins);
                            origin_exact &= var.origin_exact;
                            summary_origins.union(&var.summary_origins);
                            invalidated |= var.invalidated;
                            self_ref |= var.self_ref;
                            if first_storage {
                                storage = var.storage;
                                first_storage = false;
                            } else if storage != var.storage {
                                storage_matches = false;
                            }
                            if matches!(ty, Ty::IntLit) && !matches!(var.ty, Ty::IntLit) {
                                ty = var.ty.clone();
                            }
                        }
                        None => {
                            alive = false;
                            dead = false;
                            unique = false;
                            storage_matches = false;
                            origin_exact = false;
                        }
                    }
                }
                if !storage_matches {
                    storage = merged[si][&name].storage;
                }
                if regions.is_empty() {
                    regions = merged[si][&name].regions.clone();
                }
                if let Some(var) = merged[si].get_mut(&name) {
                    var.alive = alive;
                    var.dead = dead;
                    var.unique = unique;
                    var.ty = ty;
                    var.regions = regions;
                    var.storage = storage;
                    var.refs = refs;
                    var.places = places;
                    var.stored = stored;
                    var.field_places = field_places;
                    var.field_sources = field_sources;
                    var.elem_places = elem_places;
                    var.sources = sources;
                    var.children = children;
                    var.origins = origins;
                    var.origin_exact = origin_exact;
                    var.summary_origins = summary_origins;
                    var.invalidated = invalidated;
                    var.self_ref = self_ref;
                }
            }
        }
        self.scopes = merged;
    }

    pub(super) fn if_expr(
        &mut self,
        branches: &[IfBranch],
        otherwise: &Option<Block>,
        expected: &Ty,
        dest: Option<&[RegionId]>,
    ) -> Ty {
        let base = self.capture_state();
        let mut states = Vec::new();
        let mut result = None;
        let mut result_regions = Vec::new();
        let mut result_origins = Vec::new();
        let mut result_origins_exact = true;
        let mut result_summary_origins = OriginSplit::default();
        let mut result_return_origins = OriginSplit::default();
        let expected = self.resolved(expected);
        let branch_expected = if matches!(self.whnf(&expected), Ty::Infer(_)) {
            Ty::Unknown
        } else {
            expected.clone()
        };
        let mut failed = false;
        for branch in branches {
            self.restore_state(&base);
            self.expr(&branch.cond, &Ty::Bool);
            let before = self.errors.len();
            let ty = self.block_with_dest(
                &branch.body,
                &branch_expected,
                dest.map(|d| d.to_vec()),
            );
            failed |= self.errors.len() > before;
            Self::push_regions(&mut result_regions, &self.last_regions);
            result_origins.push(self.last_origins.clone());
            result_origins_exact &= self.last_origins_exact;
            result_summary_origins.union(&self.last_summary_origins);
            result_return_origins.union(&self.last_return_origins);
            states.push(self.capture_state());
            result = Some(self.join(result, ty, branch.body.span, !failed));
        }
        if let Some(otherwise) = otherwise {
            self.restore_state(&base);
            let before = self.errors.len();
            let ty = self.block_with_dest(
                otherwise,
                &branch_expected,
                dest.map(|d| d.to_vec()),
            );
            failed |= self.errors.len() > before;
            Self::push_regions(&mut result_regions, &self.last_regions);
            result_origins.push(self.last_origins.clone());
            result_origins_exact &= self.last_origins_exact;
            result_summary_origins.union(&self.last_summary_origins);
            result_return_origins.union(&self.last_return_origins);
            states.push(self.capture_state());
            result = Some(self.join(result, ty, otherwise.span, !failed));
        } else {
            let expected_ty = self.resolved(&expected);
            if matches!(self.whnf(&expected_ty), Ty::Infer(_)) {
                self.unify_types(&expected_ty, &Ty::Void);
            } else if !is_void(&expected_ty) {
                self.error(
                    branches[0].body.span,
                    format!("an `if` without `else` cannot produce {expected_ty}"),
                );
            }
            states.push(base.clone());
            result_origins.push(Vec::new());
            result_origins_exact = false;
        }
        self.merge_states(&base, &states);
        let expected_ty = self.resolved(&expected);
        let ty = match self.whnf(&expected_ty) {
            Ty::Unknown => result.unwrap_or(Ty::Void),
            Ty::Infer(_) if otherwise.is_some() => result.unwrap_or(Ty::Void),
            _ => self.resolved(&expected_ty),
        };
        if result_regions.is_empty() {
            self.set_last_region(self.current_region());
        } else {
            self.set_last_regions(&result_regions);
        }
        self.last_origins.clear();
        for origins in result_origins {
            Self::extend_origins(&mut self.last_origins, &origins);
        }
        self.last_origins_exact = result_origins_exact && !self.last_origins.is_empty();
        self.last_summary_origins = result_summary_origins;
        self.last_return_origins = result_return_origins;
        ty
    }

    pub(super) fn join(&mut self, left: Option<Ty>, right: Ty, span: Span, report: bool) -> Ty {
        let Some(left) = left else {
            return self.resolved(&right);
        };
        let left = self.resolved(&left);
        let right = self.resolved(&right);
        let mark = self.infer.checkpoint();
        if self.unify_types(&left, &right) {
            let left = self.resolved(&left);
            let right = self.resolved(&right);
            return match (&left, &right) {
                (Ty::Unknown, _) => right,
                (Ty::IntLit, Ty::Int(_) | Ty::Float(_)) => right,
                _ => left,
            };
        }
        self.infer.rollback(mark);
        if report {
            if has_unknown(&left) || has_unknown(&right) {
                self.error(
                    span,
                    format!("branches have unknown types: {left} and {right}; add an annotation"),
                );
            } else {
                self.error(
                    span,
                    format!("branches have different types: {left} and {right}"),
                );
            }
        }
        left
    }

    pub(super) fn while_expr(&mut self, cond: &Expr, body: &Block) -> Ty {
        self.loop_frames.push(self.scopes.len());
        self.expr(cond, &Ty::Bool);
        let after_cond = self.capture_state();
        self.block(body, &Ty::Unknown);
        self.loop_frames.pop();
        let body_end = self.capture_state();
        self.merge_states(&after_cond, &[after_cond.clone(), body_end]);
        self.set_last_region(self.current_region());
        Ty::Void
    }

    pub(super) fn match_expr(
        &mut self,
        value: &Expr,
        arms: &[MatchArm],
        expected: &Ty,
        dest: Option<&[RegionId]>,
    ) -> Ty {
        let mut ty = self.expr(value, &Ty::Unknown);
        ty = self.resolved(&ty);
        let value_regions = self.last_regions.clone();
        if matches!(self.whnf(&ty), Ty::Unknown | Ty::Infer(_)) {
            let mut names = Vec::new();
            for arm in arms {
                if let PatternKind::Variant { name, .. } = &arm.pattern.kind {
                    if !names.contains(name) {
                        names.push(name.clone());
                    }
                }
            }
            if !names.is_empty() {
                let owners = self.matching_variant_owners(&names);
                if owners.len() == 1 {
                    let inferred = self.instantiate_variant_owner(&owners[0]);
                    if matches!(self.whnf(&ty), Ty::Infer(_)) {
                        self.unify_types(&ty, &inferred);
                    }
                    ty = self.resolved(&inferred);
                } else if owners.is_empty() {
                    let mut reported = false;
                    for arm in arms {
                        if let PatternKind::Variant { name, .. } = &arm.pattern.kind {
                            if self
                                .matching_variant_owners(std::slice::from_ref(name))
                                .is_empty()
                            {
                                self.error(arm.pattern.span, format!("unknown variant `.{name}`"));
                                reported = true;
                                break;
                            }
                        }
                    }
                    if !reported {
                        self.error(
                            value.span,
                            "match patterns do not fit one union or enum; annotate the value",
                        );
                    }
                    ty = Ty::Unknown;
                } else {
                    self.error(
                        value.span,
                        "match value type is ambiguous; annotate the value",
                    );
                    ty = Ty::Unknown;
                }
            }
        }
        let variants = self.variants_of(&ty);
        if variants.is_none() && !matches!(self.whnf(&ty), Ty::Unknown | Ty::Infer(_)) {
            self.error(
                value.span,
                format!("match needs a union or enum, found {ty}"),
            );
        }
        let base = self.capture_state();
        let mut states = Vec::new();
        let mut result = None;
        let mut result_regions = Vec::new();
        let mut result_origins = Vec::new();
        let mut result_origins_exact = true;
        let mut result_summary_origins = OriginSplit::default();
        let mut result_return_origins = OriginSplit::default();
        let mut failed = false;
        for arm in arms {
            self.restore_state(&base);
            let arm_region = self.push_block_lifetime();
            self.scopes.push(HashMap::new());
            let mut bindings = Vec::new();
            let value_info = self.value_regions.get(&value.span).cloned();
            let value_summary_origins = self.summary_origins_of(value, None);
            let binding_summary_origins = OriginSplit {
                fresh: BTreeSet::new(),
                region: self.load_origins(value_summary_origins.all()),
            };
            let value_handle_origin = self.expr_handle_origin(value);
            let binding_refs = value_info.as_ref().map(|info| info.refs.clone()).unwrap_or_default();
            let binding_places = value_info.as_ref().map(|info| info.places.clone()).unwrap_or_default();
            let binding_stored = value_info.as_ref().map(|info| info.stored.clone()).unwrap_or_default();
            let binding_fields = value_info
                .as_ref()
                .map(|info| info.field_places.clone())
                .unwrap_or_default();
            let binding_elem = value_info
                .as_ref()
                .map(|info| info.elem_places.clone())
                .unwrap_or_default();
            let binding_sources = value_info
                .as_ref()
                .map(|info| info.sources.clone())
                .unwrap_or_default();
            self.bind_pattern(
                &arm.pattern,
                &ty,
                &binding_refs,
                &binding_places,
                &binding_stored,
                &binding_fields,
                &binding_elem,
                &binding_sources,
                &mut bindings,
            );
            for binding in bindings {
                let PatternBinding {
                    name,
                    ty: binding_ty,
                    span,
                    refs,
                    places,
                    stored,
                    field_places,
                    elem_places,
                    sources,
                } = binding;
                if self.report {
                    self.local_types
                        .push((span, format!("binding `{name}`"), binding_ty.clone()));
                }
                let handle_origin = if self.has_handle(&binding_ty) {
                    value_handle_origin.clone()
                } else {
                    None
                };
                let (origins, origin_exact) = self.value_origins(value);
                let summary_origins = if self.has_handle(&binding_ty) {
                    binding_summary_origins.clone()
                } else {
                    OriginSplit::default()
                };
                let self_ref = self.expr_self_ref(value);
                self.bind(
                    &name,
                    Var {
                        ty: binding_ty,
                        decl_span: Some(span),
                        mutable: true,
                        consume: false,
                        creator: false,
                        alive: true,
                        dead: false,
                        unique: false,
                        home: arm_region,
                        regions: value_regions.clone(),
                        storage: None,
                        refs,
                        places,
                        stored,
                        field_places,
                        field_sources: HashMap::new(),
                        children: Vec::new(),
                        elem_places,
                        sources,
                        handle_param: false,
                        handle_origin,
                        handle_loaded: true,
                        callee_alloc: self.callee_alloc_expr(value, &ty),
                        origins,
                        origin_exact,
                        summary_origins,
                        invalidated: false,
                        self_ref,
                    },
                    span,
                );
            }
            self.scopes.push(HashMap::new());
            let before = self.errors.len();
            let arm_ty = self.block_contents(
                &arm.body,
                expected,
                dest.map(|d| d.to_vec()),
            );
            failed |= self.errors.len() > before;
            Self::push_regions(&mut result_regions, &self.last_regions);
            result_origins.push(self.last_origins.clone());
            result_origins_exact &= self.last_origins_exact;
            result_summary_origins.union(&self.last_summary_origins);
            result_return_origins.union(&self.last_return_origins);
            result = Some(self.join(result, arm_ty, arm.body.span, !failed));
            self.scopes.pop();
            self.scopes.pop();
            self.pop_block_lifetime();
            states.push(self.capture_state());
        }
        if states.is_empty() {
            states.push(base.clone());
        }
        self.merge_states(&base, &states);
        if let Some(variants) = variants {
            self.check_exhaustive(&variants, arms, value.span);
        }
        let expected_ty = self.resolved(expected);
        let ty = if matches!(self.whnf(&expected_ty), Ty::Unknown) {
            result.unwrap_or(Ty::Void)
        } else {
            self.resolved(&expected_ty)
        };
        if result_regions.is_empty() {
            self.set_last_regions(&value_regions);
        } else {
            self.set_last_regions(&result_regions);
        }
        self.last_origins.clear();
        for origins in result_origins {
            Self::extend_origins(&mut self.last_origins, &origins);
        }
        self.last_origins_exact = result_origins_exact
            && !self.last_origins.is_empty()
            && !arms.is_empty();
        self.last_summary_origins = result_summary_origins;
        self.last_return_origins = result_return_origins;
        ty
    }

    pub(super) fn bind_pattern(
        &mut self,
        pattern: &Pattern,
        ty: &Ty,
        refs: &[RegionId],
        places: &[RegionId],
        stored: &[RegionId],
        field_places: &HashMap<String, Vec<RegionId>>,
        elem_places: &[RegionId],
        sources: &[String],
        out: &mut Vec<PatternBinding>,
    ) {
        if self.report {
            let resolved = self.resolved(ty);
            self.typed_patterns.insert(pattern.span, resolved);
        }
        match &pattern.kind {
            PatternKind::Wildcard => {}
            PatternKind::Bind(name) => {
                self.reject_reserved(name, pattern.span);
                if self.report {
                    let resolved = self.resolved(ty);
                    self.typed_bindings.insert(pattern.span, resolved);
                }
                out.push(PatternBinding {
                    name: name.clone(),
                    ty: ty.clone(),
                    span: pattern.span,
                    refs: refs.to_vec(),
                    places: places.to_vec(),
                    stored: stored.to_vec(),
                    field_places: field_places.clone(),
                    elem_places: elem_places.to_vec(),
                    sources: sources.to_vec(),
                })
            }
            PatternKind::Variant { name, fields } => {
                let mut ty = self.resolved(ty);
                let mut variants = self.variants_of(&ty);
                if variants.is_none() && matches!(self.whnf(&ty), Ty::Infer(_)) {
                    let owners = self.matching_variant_owners(std::slice::from_ref(name));
                    if owners.len() == 1 {
                        let inferred = self.instantiate_variant_owner(&owners[0]);
                        self.unify_types(&ty, &inferred);
                        ty = self.resolved(&inferred);
                        variants = self.variants_of(&ty);
                    } else if owners.is_empty() {
                        self.error(pattern.span, format!("unknown variant `.{name}`"));
                        for field in fields {
                            self.bind_pattern(field, &Ty::Unknown, refs, &[], &[], field_places, &[], sources, out);
                        }
                        return;
                    } else {
                        self.error(
                            pattern.span,
                            format!("variant `.{name}` is ambiguous; annotate the value"),
                        );
                        for field in fields {
                            self.bind_pattern(field, &Ty::Unknown, refs, &[], &[], field_places, &[], sources, out);
                        }
                        return;
                    }
                }
                let Some(variants) = variants else {
                    if matches!(self.whnf(&ty), Ty::Unknown) {
                        for field in fields {
                            self.bind_pattern(field, &Ty::Unknown, refs, &[], &[], field_places, &[], sources, out);
                        }
                    } else {
                        self.error(pattern.span, format!("cannot match `.{name}` on type {ty}"));
                    }
                    return;
                };
                let Some((_, payload)) = variants.iter().find(|(variant, _)| variant == name)
                else {
                    self.error(pattern.span, format!("type {ty} has no variant `.{name}`"));
                    return;
                };
                if fields.len() > 1 {
                    self.error(pattern.span, format!("variant `.{name}` takes one payload"));
                }
                let payload_places = if self.is_unboxed_option(&ty) {
                    places.to_vec()
                } else if !stored.is_empty() {
                    stored.to_vec()
                } else {
                    places.to_vec()
                };
                let payload_stored = stored.to_vec();
                match (payload, fields.first()) {
                    (None, Some(_)) => {
                        self.error(pattern.span, format!("variant `.{name}` has no payload"))
                    }
                    (Some(payload), Some(field)) => self.bind_pattern(
                        field,
                        payload,
                        refs,
                        &payload_places,
                        &payload_stored,
                        field_places,
                        elem_places,
                        sources,
                        out,
                    ),
                    _ => {}
                }
            }
        }
    }

    pub(super) fn matching_variant_owners(&self, names: &[String]) -> Vec<VariantOwner> {
        if names.is_empty() {
            return Vec::new();
        }
        let mut owners = Vec::new();
        if names.iter().all(|name| name == "some" || name == "none") {
            owners.push(VariantOwner::Option);
        }
        if names.iter().all(|name| name == "ok" || name == "err") {
            owners.push(VariantOwner::Result);
        }
        let mut type_names: Vec<String> = self.types.keys().cloned().collect();
        type_names.sort();
        for type_name in type_names {
            let Some(def) = self.types.get(&type_name) else {
                continue;
            };
            let found = match &def.shape {
                TypeShape::Union(variants) => names
                    .iter()
                    .all(|name| variants.iter().any(|(variant, _)| variant == name)),
                TypeShape::Enum(variants) => names.iter().all(|name| variants.contains(name)),
                _ => false,
            };
            if found {
                owners.push(VariantOwner::Named(type_name));
            }
        }
        owners
    }

    pub(super) fn instantiate_variant_owner(&mut self, owner: &VariantOwner) -> Ty {
        match owner {
            VariantOwner::Option => Ty::Option(Box::new(self.fresh())),
            VariantOwner::Result => {
                let ok = self.fresh();
                let err = self.fresh();
                Ty::Result(Box::new(ok), Box::new(err))
            }
            VariantOwner::Named(type_name) => {
                let arity = self.types.get(type_name).map_or(0, |def| def.params.len());
                let mut args = Vec::with_capacity(arity);
                for _ in 0..arity {
                    args.push(self.fresh());
                }
                Ty::Named(type_name.clone(), args)
            }
        }
    }

    pub(super) fn variants_of(&self, ty: &Ty) -> Option<Vec<(String, Option<Ty>)>> {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Option(item) => Some(vec![
                ("none".to_string(), None),
                ("some".to_string(), Some((**item).clone())),
            ]),
            Ty::Result(ok, err) => Some(vec![
                ("ok".to_string(), Some((**ok).clone())),
                ("err".to_string(), Some((**err).clone())),
            ]),
            Ty::Named(name, args) => {
                let def = self.types.get(name)?;
                match &def.shape {
                    TypeShape::Union(variants) => {
                        let subst = subst_for(&def.params, args);
                        Some(
                            variants
                                .iter()
                                .map(|(name, payload)| {
                                    (
                                        name.clone(),
                                        payload.as_ref().map(|ty| substitute(ty, &subst)),
                                    )
                                })
                                .collect(),
                        )
                    }
                    TypeShape::Enum(variants) => {
                        Some(variants.iter().map(|name| (name.clone(), None)).collect())
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(super) fn check_exhaustive(
        &mut self,
        variants: &[(String, Option<Ty>)],
        arms: &[MatchArm],
        span: Span,
    ) {
        if arms
            .iter()
            .any(|arm| matches!(arm.pattern.kind, PatternKind::Wildcard))
        {
            return;
        }
        let mut missing = Vec::new();
        for (name, payload) in variants {
            let fields: Vec<&[Pattern]> = arms
                .iter()
                .filter_map(|arm| match &arm.pattern.kind {
                    PatternKind::Variant {
                        name: arm_name,
                        fields,
                    } if arm_name == name => Some(fields.as_slice()),
                    _ => None,
                })
                .collect();
            if fields.is_empty() {
                missing.push(name.clone());
                continue;
            }
            let Some(payload) = payload else {
                continue;
            };
            if fields.iter().any(|fields| fields.is_empty()) {
                continue;
            }
            let nested: Vec<&Pattern> = fields.iter().filter_map(|fields| fields.first()).collect();
            let nested_missing = self.patterns_exhaust(payload, &nested);
            if !nested_missing.is_empty() {
                self.error(
                    span,
                    format!(
                        "match on `.{name}` is missing {}",
                        format_variants(&nested_missing)
                    ),
                );
            }
        }
        if !missing.is_empty() {
            self.error(
                span,
                format!("match is missing {}", format_variants(&missing)),
            );
        }
    }

    pub(super) fn patterns_exhaust(&self, ty: &Ty, patterns: &[&Pattern]) -> Vec<String> {
        if patterns
            .iter()
            .any(|pattern| matches!(pattern.kind, PatternKind::Wildcard | PatternKind::Bind(_)))
        {
            return Vec::new();
        }
        let Some(variants) = self.variants_of(ty) else {
            return Vec::new();
        };
        let mut missing = Vec::new();
        for (name, payload) in variants {
            let fields: Vec<&[Pattern]> = patterns
                .iter()
                .filter_map(|pattern| match &pattern.kind {
                    PatternKind::Variant {
                        name: pattern_name,
                        fields,
                    } if pattern_name == &name => Some(fields.as_slice()),
                    _ => None,
                })
                .collect();
            if fields.is_empty() {
                missing.push(name);
                continue;
            }
            let Some(payload) = payload else {
                continue;
            };
            if fields.iter().any(|fields| fields.is_empty()) {
                continue;
            }
            let nested: Vec<&Pattern> = fields.iter().filter_map(|fields| fields.first()).collect();
            missing.extend(self.patterns_exhaust(&payload, &nested));
        }
        missing
    }
}
