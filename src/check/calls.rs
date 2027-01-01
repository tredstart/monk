use super::*;

impl<'a> Checker<'a> {
    pub(super) fn call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        expected: &Ty,
        span: Span,
        dest: Option<&[RegionId]>,
    ) -> Ty {
        if let ExprKind::Type(te) = &callee.kind {
            let params = self.type_params.clone();
            let ty = self.resolve_type(te, &params);
            return self.array_constructor(&ty, args, span, dest);
        }
        if let ExprKind::Name(name) = &callee.kind {
            if matches!(
                name.as_str(),
                "new" | "map" | "format" | "table-entries" | "cstr" | "ffi-copy"
            ) {
                self.arena_allocation(self.current_region(), "allocating", span);
            }
            if name == "cstr" || name == "ffi-copy" {
                return self.ffi_intrinsic(name, args, span);
            }
            if self.externs.contains_key(name) {
                return self.extern_call(name, args, span);
            }
            if let Some(ty) = self.special_form(name, args, span) {
                return ty;
            }
            if let Some(ty) = self.builtin_call(name, args, span, expected) {
                return ty;
            }
            if self.lookup_var(name).is_some() {
                let ty = self.name_expr(name, callee.span);
                if self.report {
                    let ty = self.resolved(&ty);
                    self.typed_exprs.insert(callee.span, ty);
                }
                return self.call_value(callee, &ty, args, span);
            }
            if let Some(def) = self.values.get(name).cloned() {
                if let Some(sig) = def.sig {
                    if self.report {
                        if let Some(caller) = &self.current_fn {
                            self.call_graph.entry(caller.clone()).or_default().insert(name.clone());
                        }
                    }
                    return self.call_sig(name, &sig, args, span, dest);
                }
                let ty = self.instantiate(&def.ty);
                if self.report {
                    let ty = self.resolved(&ty);
                    self.typed_exprs.insert(callee.span, ty.clone());
                }
                return self.call_value(callee, &ty, args, span);
            }
            if self.types.contains_key(name) {
                return self.construct(name, args, span, dest);
            }
            if builtin_type_name(name) {
                self.error(span, format!("`{name}` is a type, not a function"));
                self.set_last_region(self.current_region());
                return Ty::Unknown;
            }
            self.error(span, format!("unknown function `{name}`"));
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        if let Some(path) = expr_path(callee) {
            if path.len() > 1 && self.modules.contains_key(&path[0]) {
                self.error(
                    span,
                    format!(
                        "cannot resolve `{}`: module loading is not implemented",
                        path.join(".")
                    ),
                );
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(self.current_region());
                return Ty::Unknown;
            }
        }
        let callee_ty = self.expr(callee, &Ty::Unknown);
        self.call_value(callee, &callee_ty, args, span)
    }

    pub(super) fn array_constructor(
        &mut self,
        ty: &Ty,
        args: &[Expr],
        span: Span,
        dest: Option<&[RegionId]>,
    ) -> Ty {
        let regions = self.fresh_regions(dest);
        match ty {
            Ty::Array(len, elem) => {
                let array_ty = Ty::Array(*len, elem.clone());
                if args.is_empty() {
                    self.set_last_regions(&regions);
                    return array_ty;
                }
                if args.len() != 1 {
                    self.error(
                        span,
                        format!(
                            "fixed array constructor `{ty}` takes at most one value list, not {} values",
                            args.len()
                        ),
                    );
                    for arg in args {
                        self.expr(arg, &Ty::Unknown);
                    }
                    self.set_last_regions(&regions);
                    return array_ty;
                }
                if matches!(args[0].kind, ExprKind::List(_)) {
                    self.expr_with_dest(&args[0], &array_ty, Some(regions.clone()));
                } else {
                    self.error(
                        args[0].span,
                        format!("fixed array constructor `{ty}` needs a list of {len} elements"),
                    );
                    self.expr(&args[0], &Ty::Unknown);
                }
                self.set_last_regions(&regions);
                array_ty
            }
            Ty::Slice(elem) => {
                if args.len() != 1 {
                    self.error(
                        span,
                        format!(
                            "slice array constructor `{ty}` needs one value list, not {} values",
                            args.len()
                        ),
                    );
                    for arg in args {
                        self.expr(arg, &Ty::Unknown);
                    }
                    self.set_last_regions(&regions);
                    return Ty::Unknown;
                }
                let ExprKind::List(values) = &args[0].kind else {
                    self.error(
                        args[0].span,
                        format!("slice array constructor `{ty}` needs a value list"),
                    );
                    self.expr(&args[0], &Ty::Unknown);
                    self.set_last_regions(&regions);
                    return Ty::Unknown;
                };
                let array_ty = Ty::Array(values.len() as u64, elem.clone());
                self.expr_with_dest(&args[0], &array_ty, Some(regions.clone()));
                self.set_last_regions(&regions);
                array_ty
            }
            Ty::Growable(_) => {
                self.error(
                    span,
                    "`[..]T` values can only be created with `new`",
                );
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(self.current_lifetime());
                Ty::Unknown
            }
            _ => {
                self.error(span, format!("`{ty}` cannot be constructed as a fixed array"));
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(self.current_lifetime());
                ty.clone()
            }
        }
    }

    pub(super) fn satisfy_requirements(&mut self, callee: &str, sig: &FnSig, span: Span) {
        for required in &sig.required_regions {
            if self.active_region_id(required).is_some() {
                continue;
            }
            let propagates =
                matches!(self.current_fn.as_deref(), Some(function) if function != "main");
            if propagates {
                self.fn_requirements.insert(required.clone());
                self.ensure_required_region(required);
            } else {
                self.error(
                    span,
                    format!(
                        "`{callee}` requires region `{required}`; open it with `region {required}` or `using {required}`"
                    ),
                );
            }
        }
    }

    pub(super) fn argument_own_regions(&self, expr: &Expr) -> Vec<RegionId> {
        let mut out = Vec::new();
        if let Some(info) = self.value_regions.get(&expr.span) {
            Self::push_regions(&mut out, &info.owns);
        }
        if out.is_empty() {
            if let Some(root) = lvalue_root(expr) {
                if let Some(var) = self.lookup_var(&root) {
                    Self::push_regions(&mut out, &var.regions);
                }
            }
        }
        out
    }

    pub(super) fn call_result_regions(
        &mut self,
        sig: &FnSig,
        args: &[Expr],
        caller_region: RegionId,
        dest: Option<&[RegionId]>,
    ) -> Vec<RegionId> {
        let mut regions = Vec::new();
        for origin in &sig.summary.fresh_returns {
            if *origin == Origin::Local {
                for region in self.fresh_regions(dest) {
                    Self::push_region(&mut regions, region);
                }
            } else {
                for region in self.summary_origin_regions(*origin, args) {
                    Self::push_region(&mut regions, region);
                }
            }
        }
        for origin in &sig.summary.returns {
            for region in self.summary_origin_regions(*origin, args) {
                Self::push_region(&mut regions, region);
            }
        }
        if regions.is_empty() {
            regions.push(self.return_region_id(&sig.ret_region, caller_region));
        }
        regions
    }

    pub(super) fn return_region_id(&mut self, region: &ReturnRegion, caller_region: RegionId) -> RegionId {
        match region {
            ReturnRegion::Main => MAIN_REGION,
            ReturnRegion::Caller => caller_region,
            ReturnRegion::Required(name) => self
                .active_region_id(name)
                .unwrap_or_else(|| self.ensure_required_region(name)),
        }
    }

    pub(super) fn call_sig(
        &mut self,
        name: &str,
        sig: &FnSig,
        args: &[Expr],
        span: Span,
        dest: Option<&[RegionId]>,
    ) -> Ty {
        let caller_region = self.current_region();
        if args.len() != sig.params.len() {
            self.error(
                span,
                format!(
                    "`{name}` takes {} arguments, not {}",
                    sig.params.len(),
                    args.len()
                ),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            let subst: HashMap<String, Ty> = sig
                .type_params
                .iter()
                .map(|name| (name.clone(), Ty::Unknown))
                .collect();
            let mut generics = HashMap::new();
            let ret = substitute(&sig.ret, &subst);
            let ret = self.instantiate_generic(&ret, &mut generics);
            let region = self.return_region_id(&sig.ret_region, caller_region);
            self.set_last_region(region);
            return self.resolved(&ret);
        }
        self.satisfy_requirements(name, sig, span);
        let mut subst = HashMap::new();
        let type_params = self.type_params.clone();
        for (param, arg) in sig.params.iter().zip(args) {
            if let ParamTy::Type(type_name) = param {
                let ty = self.expr_as_type(arg, &type_params);
                subst.insert(type_name.clone(), ty);
            }
        }
        let mut generics = HashMap::new();
        let mut value_params = Vec::new();
        let mut arg_tys: Vec<Option<Ty>> = vec![None; args.len()];
        for index in 0..args.len() {
            let param = &sig.params[index];
            let arg = &args[index];
            if let ParamTy::Value(ty) = param {
                let substituted = substitute(ty, &subst);
                let expected = self.instantiate_generic(&substituted, &mut generics);
                let actual = self.expr(arg, &expected);
                if has_ptr(&self.resolved(&actual)) {
                    self.error(
                        arg.span,
                        "`ptr` can only be passed to extern functions",
                    );
                }
                self.typed_handle_value(arg, &expected);
                let resolved_expected = self.resolved(&expected);
                arg_tys[index] = Some(resolved_expected);
                value_params.push(expected);
            }
            if sig.consumes.get(index).copied().unwrap_or(false) {
                self.consume_arg(arg);
            }
        }
        self.apply_moves(&sig.summary, args, &arg_tys);
        self.apply_allocations(&sig.summary, args, span);
        self.apply_summary_call(&sig.summary, args);
        self.apply_summary_stores(name, sig, args, &arg_tys, span);
        let result_regions = self.call_result_regions(sig, args, caller_region, dest);
        self.set_last_regions(&result_regions);
        let ret = substitute(&sig.ret, &subst);
        let ret = self.instantiate_generic(&ret, &mut generics);
        let ret = self.resolved(&ret);
        if self.report {
            let info = CallInfo {
                callee: Ty::Fn(value_params.clone(), Box::new(ret.clone())),
                params: value_params.iter().map(|ty| self.resolved(ty)).collect(),
                ret: ret.clone(),
                type_args: subst
                    .iter()
                    .map(|(name, ty)| (name.clone(), self.resolved(ty)))
                    .collect(),
                generic_args: generics
                    .iter()
                    .map(|(id, ty)| (*id, self.resolved(ty)))
                    .collect(),
            };
            self.typed_calls.insert(span, info);
        }
        ret
    }

    pub(super) fn consume_arg(&mut self, arg: &Expr) {
        match &arg.kind {
            ExprKind::Name(name) => {
                let Some((index, var)) = self
                    .lookup_var_at(name)
                    .map(|(index, var)| (index, var.clone()))
                else {
                    if self.values.contains_key(name) || self.modules.contains_key(name) {
                        self.error(
                            arg.span,
                            format!("`consume` needs a local binding; `{name}` is not one"),
                        );
                    }
                    return;
                };
                if !var.alive {
                    return;
                }
                if self.outside_loop(index) {
                    self.error(
                        arg.span,
                        format!("`consume` cannot move `{name}` inside a loop; it is declared outside the loop"),
                    );
                }
                self.note_capture(index, name);
                if !var.unique {
                    self.error(arg.span, format!("cannot consume aliased binding `{name}`"));
                }
                if let Some(var) = self.var_mut(name) {
                    var.alive = false;
                    var.dead = true;
                }
                if let Some(storage) = var.storage {
                    self.invalidate_storage(storage, Some(name), arg.span, false);
                }
            }
            ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Slice { .. } => {
                let Some(root) = lvalue_root(arg) else {
                    return;
                };
                match self.lookup_var(&root) {
                    Some(var) if var.alive => self.error(
                        arg.span,
                        "`consume` needs a whole local binding; cannot consume a field or element",
                    ),
                    Some(_) => {}
                    None if self.values.contains_key(&root) || self.modules.contains_key(&root) => {
                        self.error(
                            arg.span,
                            format!("`consume` needs a local binding; `{root}` is not one"),
                        );
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }

    pub(super) fn callable(&self, ty: &Ty) -> Option<(Vec<Ty>, Ty)> {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Closure(params, ret) | Ty::Fn(params, ret) => {
                Some((params.clone(), (**ret).clone()))
            }
            _ => match self.fn_ty(&ty) {
                Some(Ty::Fn(params, ret)) => Some((params, *ret)),
                _ => None,
            },
        }
    }

    pub(super) fn call_value(
        &mut self,
        callee: &Expr,
        callee_ty: &Ty,
        args: &[Expr],
        span: Span,
    ) -> Ty {
        let caller_region = self.current_region();
        let callee_ty = self.resolved(callee_ty);
        if let Some((params, ret)) = self.callable(&callee_ty) {
            if args.len() != params.len() {
                self.error(
                    span,
                    format!(
                        "function takes {} arguments, not {}",
                        params.len(),
                        args.len()
                    ),
                );
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(caller_region);
                return ret;
            }
            for (param, arg) in params.iter().zip(args) {
                let actual = self.expr(arg, param);
                if has_ptr(&self.resolved(&actual)) {
                    self.error(
                        arg.span,
                        "`ptr` can only be passed to extern functions",
                    );
                }
            }
            self.indirect_allocations(callee, &params, &ret, args, span, false);
            self.set_last_region(caller_region);
            let ret = self.resolved(&ret);
            if self.report {
                self.typed_calls.insert(
                    span,
                    CallInfo {
                        callee: self.resolved(&callee_ty),
                        params: params.iter().map(|param| self.resolved(param)).collect(),
                        ret: ret.clone(),
                        type_args: Vec::new(),
                        generic_args: Vec::new(),
                    },
                );
            }
            return ret;
        }
        match &callee_ty {
            Ty::Infer(_) => {
                let mut params = Vec::new();
                for arg in args {
                    params.push(self.expr(arg, &Ty::Unknown));
                }
                let ret = self.fresh();
                let fn_ty = Ty::Fn(params.clone(), Box::new(ret.clone()));
                self.unify_types(&callee_ty, &fn_ty);
                self.set_last_region(caller_region);
                let ret = self.resolved(&ret);
                if self.report {
                    self.typed_calls.insert(
                        span,
                        CallInfo {
                            callee: self.resolved(&callee_ty),
                            params: params.iter().map(|param| self.resolved(param)).collect(),
                            ret: ret.clone(),
                            type_args: Vec::new(),
                            generic_args: Vec::new(),
                        },
                    );
                }
                ret
            }
            Ty::Unknown => {
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(caller_region);
                Ty::Unknown
            }
            Ty::Param(_) => {
                self.error(
                    span,
                    format!("{callee_ty} is a type parameter, not a function; add an annotation"),
                );
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(caller_region);
                Ty::Unknown
            }
            other => {
                self.error(span, format!("{other} is not a function"));
                for arg in args {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(caller_region);
                Ty::Unknown
            }
        }
    }

    pub(super) fn fn_ty(&self, ty: &Ty) -> Option<Ty> {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Fn(_, _) => Some(ty),
            Ty::Named(name, args) => {
                let def = self.types.get(name)?;
                let TypeShape::Fn(params, ret) = &def.shape else {
                    return None;
                };
                let subst = subst_for(&def.params, args);
                let params = params
                    .iter()
                    .map(|param| substitute(param, &subst))
                    .collect();
                Some(Ty::Fn(params, Box::new(substitute(ret, &subst))))
            }
            _ => None,
        }
    }

    pub(super) fn compatible(&mut self, expected: &Ty, actual: &Ty) -> bool {
        let mark = self.infer.checkpoint();
        let ok = self.unify_types(expected, actual);
        self.infer.rollback(mark);
        ok
    }

    pub(super) fn variant_expr(
        &mut self,
        name: &str,
        payload: &[Expr],
        expected: &Ty,
        span: Span,
        dest: Option<&[RegionId]>,
    ) -> Ty {
        let expected = self.resolved(expected);
        let data_ty = if matches!(self.whnf(&expected), Ty::Unknown | Ty::Infer(_)) {
            let owners = self.matching_variant_owners(std::slice::from_ref(&name.to_string()));
            if owners.len() == 1 {
                let inferred = self.instantiate_variant_owner(&owners[0]);
                if matches!(self.whnf(&expected), Ty::Infer(_)) {
                    self.unify_types(&expected, &inferred);
                }
                self.resolved(&inferred)
            } else if owners.is_empty() {
                self.error(span, format!("unknown variant `.{name}`"));
                self.set_last_region(self.current_region());
                return Ty::Unknown;
            } else {
                self.error(
                    span,
                    format!("variant `.{name}` is ambiguous; annotate the value"),
                );
                self.set_last_region(self.current_region());
                return Ty::Unknown;
            }
        } else if self.variants_of(&expected).is_some() {
            expected.clone()
        } else {
            self.error(span, format!("variant `.{name}` does not fit {expected}"));
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        let Some(variants) = self.variants_of(&data_ty) else {
            self.error(span, format!("type {data_ty} has no variants"));
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        let Some((_, payload_ty)) = variants.iter().find(|(variant, _)| variant == name) else {
            self.error(span, format!("type {data_ty} has no variant `.{name}`"));
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        let unboxed = self.is_unboxed_option(&data_ty);
        let fresh = self.fresh_regions(dest);
        let mut result_regions = fresh.clone();
        match (payload_ty.as_ref(), payload.len()) {
            (None, 0) => {}
            (None, _) => self.error(span, format!("variant `.{name}` has no payload")),
            (Some(ty), 1) => {
                let actual =
                    self.expr_with_dest(&payload[0], ty, Some(fresh.clone()));
                let payload_regions = self.last_regions.clone();
                if has_ptr(&self.resolved(&actual)) {
                    self.error(
                        payload[0].span,
                        "`ptr` cannot be stored in a variant payload",
                    );
                }
                self.mark_aliased(&payload[0], &actual);
                if unboxed {
                    result_regions = payload_regions;
                } else {
                    self.ensure_store_outlives_many(
                        &payload[0],
                        &actual,
                        &fresh,
                        None,
                        "variant payload",
                    );
                }
            }
            (Some(_), 0) => self.error(span, format!("variant `.{name}` needs a payload")),
            (Some(_), _) => self.error(span, format!("variant `.{name}` takes one payload")),
        }
        self.set_last_regions(&result_regions);
        self.resolved(&data_ty)
    }

    pub(super) fn construct(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
        dest: Option<&[RegionId]>,
    ) -> Ty {
        let result_regions = self.fresh_regions(dest);
        if name == "table" {
            self.error(span, "`table` is a type, not a function; use `new (table k v)`");
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        if name == "table-entry" {
            self.error(
                span,
                "`table-entry` is a type, not a function; use `(table-entries t)`",
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let Some(def) = self.types.get(name).cloned() else {
            self.error(span, format!("unknown type `{name}`"));
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        let TypeShape::Product(fields) = &def.shape else {
            self.error(span, format!("`{name}` is not a product type"));
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        if args.len() != fields.len() {
            self.error(
                span,
                format!("`{name}` takes {} fields, not {}", fields.len(), args.len()),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Named(name.to_string(), vec![Ty::Unknown; def.params.len()]);
        }
        let mut type_args = Vec::with_capacity(def.params.len());
        for _ in 0..def.params.len() {
            type_args.push(self.fresh());
        }
        let subst = subst_for(&def.params, &type_args);
        for ((_, field_ty), arg) in fields.iter().zip(args) {
            let expected = substitute(field_ty, &subst);
            let actual =
                self.expr_with_dest(arg, &expected, Some(result_regions.clone()));
            let actual = self.resolved(&actual);
            if has_ptr(&actual) {
                self.error(arg.span, "`ptr` cannot be stored in a product field");
            }
            self.mark_aliased(arg, &actual);
            self.ensure_store_outlives_many(
                arg,
                &actual,
                &result_regions,
                None,
                "constructor field",
            );
            self.record_alloc_summary_store(arg, &actual);
        }
        let type_args: Vec<Ty> = type_args.iter().map(|ty| self.resolved(ty)).collect();
        self.set_last_regions(&result_regions);
        Ty::Named(name.to_string(), type_args)
    }
}
