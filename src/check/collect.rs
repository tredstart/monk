use super::*;

impl<'a> Checker<'a> {
    pub(super) fn signature_snapshot(
        &self,
    ) -> Vec<(
        String,
        Ty,
        Option<ReturnRegion>,
        Vec<String>,
        Vec<Ty>,
        Option<Ty>,
        crate::summary::Summary,
    )> {
        let mut names: Vec<_> = self.values.keys().cloned().collect();
        names.sort();
        names
            .into_iter()
            .map(|name| {
                let def = &self.values[&name];
                let reqs = def.sig.as_ref().map_or_else(Vec::new, |sig| {
                    sig.required_regions.iter().cloned().collect()
                });
                let params = def.sig.as_ref().map_or_else(Vec::new, |sig| {
                    sig.params
                        .iter()
                        .filter_map(|param| match param {
                            ParamTy::Value(ty) => Some(ty.clone()),
                            ParamTy::Type(_) => None,
                        })
                        .collect()
                });
                let ret = def.sig.as_ref().map(|sig| sig.ret.clone());
                let summary = def
                    .sig
                    .as_ref()
                    .map_or_else(crate::summary::Summary::default, |sig| sig.summary.clone());
                (
                    name,
                    def.ty.clone(),
                    def.sig.as_ref().map(|sig| sig.ret_region.clone()),
                    reqs,
                    params,
                    ret,
                    summary,
                )
            })
            .collect()
    }

    pub(super) fn collect_types(&mut self) -> Vec<PendingType> {
        let mut pending = Vec::new();
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            match item.kind {
                ItemKind::Import { path, alias } => {
                    self.add_module(&path, &alias, item.span)
                }
                ItemKind::Type { head, body } => {
                    self.declare_type(&head, item.span);
                    pending.push(PendingType {
                        head,
                        shape: PendingShape::Body(body),
                        span: item.span,
                    });
                }
                ItemKind::Union { head, variants } => {
                    self.declare_type(&head, item.span);
                    pending.push(PendingType {
                        head,
                        shape: PendingShape::Union(variants),
                        span: item.span,
                    });
                }
                ItemKind::Enum { head, variants } => {
                    self.declare_type(&head, item.span);
                    pending.push(PendingType {
                        head,
                        shape: PendingShape::Enum(variants),
                        span: item.span,
                    });
                }
                _ => {}
            }
        }
        pending
    }

    pub(super) fn add_module(&mut self, path: &str, alias: &str, span: Span) {
        let name = alias.to_string();
        self.reject_reserved(&name, span);
        if self.modules.contains_key(&name) {
            self.error(span, format!("module `{name}` is already imported"));
        }
        self.modules.insert(name, path.to_string());
    }

    pub(super) fn error(&mut self, span: Span, message: impl Into<String>) {
        if self.report {
            self.errors.push(Error::new(message, span));
        }
    }

    pub(super) fn reject_reserved(&mut self, name: &str, span: Span) -> bool {
        if is_reserved_name(name) {
            self.error(
                span,
                format!("`{name}` is reserved and cannot be defined or bound"),
            );
            true
        } else {
            false
        }
    }

    pub(super) fn declare_type(&mut self, head: &TypeHead, span: Span) {
        if head.name == "ptr" {
            self.error(span, "`ptr` is reserved and cannot be declared as a type");
            return;
        }
        if is_reserved_name(&head.name) {
            self.error(
                span,
                format!("`{}` is reserved and cannot be defined or bound", head.name),
            );
            return;
        }
        for param in &head.params {
            self.reject_reserved(param, span);
        }
        if builtin_type_name(&head.name) {
            self.error(
                span,
                format!(
                    "`{}` is a built-in type and cannot be redeclared",
                    head.name
                ),
            );
            return;
        }
        if self.types.contains_key(&head.name) {
            self.error(span, format!("type `{}` is already declared", head.name));
            return;
        }
        self.types.insert(
            head.name.clone(),
            TypeDef {
                params: head.params.clone(),
                owning: head.owning,
                shape: TypeShape::Enum(Vec::new()),
            },
        );
    }

    pub(super) fn resolve_types(&mut self, pending: Vec<PendingType>) {
        let mut declared = Vec::new();
        for pending in pending {
            let PendingType {
                head,
                shape: pending_shape,
                span,
            } = pending;
            declared.push((head.name.clone(), span));
            let mut params = Vec::new();
            for param in &head.params {
                if params.contains(param) {
                    self.error(span, format!("duplicate type parameter `{param}`"));
                } else {
                    params.push(param.clone());
                }
            }
            let shape = match pending_shape {
                PendingShape::Body(TypeBody::Fields(fields)) => {
                    let mut out = Vec::new();
                    for field in fields {
                        if out.iter().any(|(name, _)| name == &field.name) {
                            self.error(span, format!("duplicate field `{}`", field.name));
                        }
                        let ty = self.resolve_type(&field.ty, &params);
                        out.push((field.name, ty));
                    }
                    TypeShape::Product(out)
                }
                PendingShape::Body(TypeBody::Fn {
                    params: fn_params,
                    ret,
                }) => {
                    let mut out = Vec::new();
                    for ty in fn_params {
                        out.push(self.resolve_type(&ty, &params));
                    }
                    TypeShape::Fn(out, self.resolve_type(&ret, &params))
                }
                PendingShape::Union(variants) => {
                    let mut out = Vec::new();
                    for variant in variants {
                        if out.iter().any(|(name, _)| name == &variant.name) {
                            self.error(span, format!("duplicate variant `{}`", variant.name));
                        }
                        let payload = variant
                            .payload
                            .as_ref()
                            .map(|ty| self.resolve_type(ty, &params));
                        out.push((variant.name, payload));
                    }
                    TypeShape::Union(out)
                }
                PendingShape::Enum(variants) => {
                    let mut out = Vec::new();
                    for variant in variants {
                        if out.contains(&variant) {
                            self.error(span, format!("duplicate variant `{variant}`"));
                        }
                        out.push(variant);
                    }
                    TypeShape::Enum(out)
                }
            };
            if let Some(def) = self.types.get_mut(&head.name) {
                def.shape = shape;
            }
        }
        for (name, span) in declared {
            let args = self
                .types
                .get(&name)
                .map(|def| {
                    def.params
                        .iter()
                        .map(|param| Ty::Param(param.clone()))
                        .collect()
                })
                .unwrap_or_default();
            let mut active = Vec::new();
            if self.zero_value_cycles(&Ty::Named(name.clone(), args), &mut active) {
                self.error(span, format!("type `{name}` has no finite zero value"));
            }
        }
    }

    pub(super) fn zero_value_cycles(&self, ty: &Ty, active: &mut Vec<String>) -> bool {
        match ty {
            Ty::Named(name, args) => {
                if active.iter().any(|active| active == name) {
                    return true;
                }
                let Some(def) = self.types.get(name) else {
                    return false;
                };
                let subst = subst_for(&def.params, args);
                match &def.shape {
                    TypeShape::Product(fields) => {
                        active.push(name.clone());
                        let cycle = fields.iter().any(|(_, field)| {
                            let field = substitute(field, &subst);
                            self.zero_value_cycles(&field, active)
                        });
                        active.pop();
                        cycle
                    }
                    TypeShape::Union(variants) => {
                        let Some((_, Some(payload))) = variants.first() else {
                            return false;
                        };
                        active.push(name.clone());
                        let payload = substitute(payload, &subst);
                        let cycle = self.zero_value_cycles(&payload, active);
                        active.pop();
                        cycle
                    }
                    TypeShape::Enum(_) | TypeShape::Fn(..) => false,
                }
            }
            Ty::Result(ok, _) => self.zero_value_cycles(ok, active),
            Ty::Option(_) | Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) => false,
            _ => false,
        }
    }

    pub(super) fn resolve_type(&mut self, te: &TypeExpr, params: &[String]) -> Ty {
        match &te.kind {
            TypeExprKind::Name(name) => self.resolve_named_type(name, te.span, params),
            TypeExprKind::Slice(inner) => {
                let saved = self.allow_fixed_array;
                self.allow_fixed_array = false;
                let inner = self.resolve_type(inner, params);
                self.allow_fixed_array = saved;
                Ty::Slice(Box::new(inner))
            }
            TypeExprKind::Growable(inner) => {
                let saved = self.allow_fixed_array;
                self.allow_fixed_array = false;
                let inner = self.resolve_type(inner, params);
                self.allow_fixed_array = saved;
                Ty::Growable(Box::new(inner))
            }
            TypeExprKind::Fixed { len, elem } => {
                let elem = self.resolve_type(elem, params);
                if matches!(self.resolved(&elem), Ty::Void) {
                    self.error(te.span, "fixed array element type cannot be void");
                }
                Ty::Array(*len, Box::new(elem))
            }
            TypeExprKind::Apply { name, args } => {
                let saved = self.allow_fixed_array;
                self.allow_fixed_array = false;
                let mut out = Vec::new();
                for arg in args {
                    out.push(self.resolve_type(arg, params));
                }
                self.allow_fixed_array = saved;
                self.resolve_apply(name, out, te.span, params)
            }
        }
    }

    pub(super) fn resolve_named_type(&mut self, name: &str, span: Span, params: &[String]) -> Ty {
        if params.iter().any(|param| param == name) {
            return Ty::Param(name.to_string());
        }
        if name == "ptr" {
            if self.allow_ptr {
                return Ty::Ptr;
            }
            self.error(span, "`ptr` is only allowed in extern function signatures");
            return Ty::Unknown;
        }
        if let Some(ty) = primitive_type(name) {
            return ty;
        }
        if let Some(def) = self.types.get(name).cloned() {
            if def.params.is_empty() {
                return Ty::Named(name.to_string(), Vec::new());
            }
            self.error(
                span,
                format!("type `{name}` needs {} arguments", def.params.len()),
            );
            return Ty::Unknown;
        }
        if let Some((module, _)) = name.split_once('.') {
            if self.modules.contains_key(module) {
                self.error(
                    span,
                    format!("cannot resolve `{name}`: module loading is not implemented"),
                );
                return Ty::Unknown;
            }
        }
        self.error(span, format!("unknown type `{name}`"));
        Ty::Unknown
    }

    pub(super) fn resolve_apply(&mut self, name: &str, args: Vec<Ty>, span: Span, params: &[String]) -> Ty {
        if params.iter().any(|param| param == name) {
            self.error(span, format!("type parameter `{name}` cannot be applied"));
            return Ty::Unknown;
        }
        match name {
            "option" => {
                if args.len() != 1 {
                    self.error(span, "`option` takes one type argument");
                    return Ty::Unknown;
                }
                return Ty::Option(Box::new(args.into_iter().next().unwrap()));
            }
            "result" => {
                if args.len() != 2 {
                    self.error(span, "`result` takes two type arguments");
                    return Ty::Unknown;
                }
                let mut args = args.into_iter();
                let ok = args.next().unwrap();
                let err = args.next().unwrap();
                return Ty::Result(Box::new(ok), Box::new(err));
            }
            "table" => {
                if args.len() != 2 {
                    self.error(span, "`table` takes two type arguments");
                    return Ty::Unknown;
                }
                let key = self.resolved(&args[0]);
                if !self.valid_table_key(&key) {
                    self.error(
                        span,
                        format!(
                            "table key type must be a scalar or `[]u8`, found {key}"
                        ),
                    );
                }
                return Ty::Named("table".to_string(), args);
            }
            _ => {}
        }
        if let Some(def) = self.types.get(name).cloned() {
            if def.params.len() == args.len() {
                return Ty::Named(name.to_string(), args);
            }
            self.error(
                span,
                format!(
                    "type `{name}` takes {} arguments, not {}",
                    def.params.len(),
                    args.len()
                ),
            );
            return Ty::Unknown;
        }
        if builtin_type_name(name) {
            self.error(span, format!("`{name}` does not take type arguments"));
            return Ty::Unknown;
        }
        if let Some((module, _)) = name.split_once('.') {
            if self.modules.contains_key(module) {
                self.error(
                    span,
                    format!("cannot resolve `{name}`: module loading is not implemented"),
                );
                return Ty::Unknown;
            }
        }
        self.error(span, format!("unknown type `{name}`"));
        Ty::Unknown
    }

    pub(super) fn collect_externs(&mut self) {
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            let ItemKind::Extern {
                name,
                symbol,
                params,
            } = item.kind
            else {
                continue;
            };
            if symbol.is_empty() {
                self.error(item.span, "extern symbol cannot be empty");
            }
            if self.reject_reserved(&name, item.span) {
                continue;
            }
            if self.externs.contains_key(&name) {
                self.error(item.span, format!("duplicate extern `{name}`"));
                continue;
            }
            if self.types.contains_key(&name) {
                self.error(
                    item.span,
                    format!("`{name}` is already declared as a type, not an extern function"),
                );
                continue;
            }
            let mut seen_params = HashSet::new();
            for param in &params {
                if !seen_params.insert(param.name.as_str()) {
                    self.error(param.span, format!("duplicate parameter `{}`", param.name));
                }
                self.reject_reserved(&param.name, param.span);
                if param.consume {
                    self.error(
                        param.span,
                        format!("extern parameter `{}` cannot be consumed", param.name),
                    );
                }
            }
            let mut param_tys = vec![Ty::Unknown; params.len()];
            let mut ret_ty = Ty::Unknown;
            if item.annotations.len() == params.len() + 1 {
                self.allow_ptr = true;
                for (index, annotation) in item.annotations[..params.len()].iter().enumerate() {
                    param_tys[index] = self.resolve_type(annotation, &[]);
                }
                ret_ty = self.resolve_type(&item.annotations[params.len()], &[]);
                self.allow_ptr = false;
            } else {
                self.error(
                    item.span,
                    format!(
                        "extern `{name}` expects {} parameter types and a return type, found {} annotations",
                        params.len(),
                        item.annotations.len()
                    ),
                );
            }
            for index in 0..param_tys.len() {
                let ty = param_tys[index].clone();
                let mut stack = Vec::new();
                if !self.extern_abi_type(&ty, false, item.span, &mut stack) {
                    self.error(
                        item.span,
                        format!(
                            "extern `{name}` parameter {} type {ty} is not C ABI compatible",
                            index + 1
                        ),
                    );
                }
                if matches!(self.resolved(&ty), Ty::Void) {
                    self.error(
                        item.span,
                        format!("extern `{name}` parameter {} cannot be void", index + 1),
                    );
                }
            }
            let mut stack = Vec::new();
            if !self.extern_abi_type(&ret_ty, true, item.span, &mut stack) {
                self.error(
                    item.span,
                    format!("extern `{name}` return type {ret_ty} is not C ABI compatible"),
                );
            }
            let module = item.module.clone().unwrap_or_else(|| "$entry".to_string());
            self.ffi_modules.insert(module.clone());
            self.externs.insert(
                name,
                ExternDef {
                    symbol,
                    params: param_tys,
                    ret: ret_ty,
                    module,
                },
            );
        }
    }

    pub(super) fn extern_abi_type(
        &self,
        ty: &Ty,
        allow_void: bool,
        _span: Span,
        stack: &mut Vec<String>,
    ) -> bool {
        match ty {
            Ty::Bool | Ty::Int(_) | Ty::IntLit | Ty::Float(_) | Ty::Ptr => true,
            Ty::Void => allow_void,
            Ty::Named(name, args) => {
                let Some(def) = self.types.get(name) else {
                    return false;
                };
                if def.owning {
                    return false;
                }
                let TypeShape::Product(fields) = &def.shape else {
                    return false;
                };
                if fields.is_empty() {
                    return false;
                }
                let key = format!("{name}:{ty}");
                if stack.contains(&key) {
                    return false;
                }
                stack.push(key);
                let subst = subst_for(&def.params, args);
                let ok = fields.iter().all(|(_, field_ty)| {
                    let field_ty = substitute(field_ty, &subst);
                    if matches!(field_ty, Ty::Ptr) {
                        return false;
                    }
                    self.extern_abi_type(&field_ty, false, _span, stack)
                });
                stack.pop();
                ok
            }
            Ty::Unknown
            | Ty::Param(_)
            | Ty::Generic(_)
            | Ty::Infer(_)
            | Ty::Slice(_)
            | Ty::Growable(_)
            | Ty::Array(..)
            | Ty::Option(_)
            | Ty::Result(..)
            | Ty::Fn(..)
            | Ty::Closure(..) => false,
        }
    }

    pub(super) fn collect_values(&mut self) {
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            match item.kind {
                ItemKind::Let { name, .. } => {
                    if self.reject_reserved(&name, item.span) {
                        continue;
                    }
                    if self.externs.contains_key(&name) {
                        self.error(
                            item.span,
                            format!("`{name}` is already declared as an extern function"),
                        );
                        continue;
                    }
                    if self.values.contains_key(&name) {
                        self.error(item.span, format!("`{name}` is already defined"));
                        continue;
                    }
                    self.values.insert(
                        name,
                        ValueDef {
                            ty: Ty::Unknown,
                            sig: None,
                        },
                    );
                }
                ItemKind::Fn { name, params, .. } => {
                    if self.reject_reserved(&name, item.span) {
                        continue;
                    }
                    if self.externs.contains_key(&name) {
                        self.error(
                            item.span,
                            format!("`{name}` is already declared as an extern function"),
                        );
                        continue;
                    }
                    if self.values.contains_key(&name) {
                        self.error(item.span, format!("`{name}` is already defined"));
                        continue;
                    }
                    let sig = self.parse_sig(&item.annotations, &params, item.span);
                    let ty = sig_value_ty(&sig);
                    self.values.insert(name, ValueDef { ty, sig: Some(sig) });
                }
                _ => {}
            }
        }
    }

    pub(super) fn check_top_level_lets(&mut self) {
        self.scopes.clear();
        self.type_params.clear();
        self.ret = Ty::Void;
        self.error_ty = None;
        self.current_fn = None;
        self.current_fn_params.clear();
        self.fn_requirements.clear();
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            let ItemKind::Let { name, value } = item.kind else {
                continue;
            };
            self.infer = Infer::default();
            self.value_regions.clear();
            self.current_module = item.module.clone().unwrap_or_else(|| "$entry".to_string());
            if self.report {
                self.clear_typed();
            }
            self.declared_regions = self.item_declared.get(index).cloned().unwrap_or_default();
            self.allow_fixed_array = true;
            let expected = if item.annotations.is_empty() {
                Ty::Unknown
            } else if item.annotations.len() == 1 {
                self.resolve_type(&item.annotations[0], &[])
            } else {
                self.error(
                    item.span,
                    "a top-level value takes one type annotation at most",
                );
                Ty::Unknown
            };
            self.scopes.push(HashMap::new());
            self.reset_regions(MAIN_REGION);
            self.early_returns.clear();
            self.at_top_level = true;
            let ty = self.expr(&value, &expected);
            self.at_top_level = false;
            self.typed_handle_value(&value, &expected);
            self.allow_fixed_array = false;
            let ty = if matches!(self.whnf(&expected), Ty::Unknown) {
                ty
            } else {
                self.resolved(&expected)
            };
            if has_ptr(&self.resolved(&ty)) {
                self.error(
                    item.span,
                    format!("`ptr` cannot be stored in top-level value `{name}`"),
                );
            }
            let (mut generalized, vars) = self.generalize_with_vars(&[ty]);
            let ty = generalized.remove(0);
            self.finish_typed(&vars);
            self.scopes.pop();
            if let Some(def) = self.values.get_mut(&name) {
                def.ty = ty;
            }
        }
    }

    pub(super) fn parse_sig(&mut self, annotations: &[TypeExpr], params: &[Param], span: Span) -> FnSig {
        let mut seen_params = HashSet::new();
        for param in params {
            if !seen_params.insert(param.name.as_str()) {
                self.error(param.span, format!("duplicate parameter `{}`", param.name));
            }
            self.reject_reserved(&param.name, param.span);
        }
        let mut types = vec![ParamTy::Value(Ty::Unknown); params.len()];
        let mut ret = Ty::Unknown;
        let partial = !annotations.is_empty()
            && annotations.iter().all(|annotation| {
                matches!(&annotation.kind, TypeExprKind::Apply { name, args }
                    if args.len() == 1 && params.iter().any(|param| &param.name == name))
            });
        if partial {
            let mut type_params = Vec::new();
            for annotation in annotations {
                let TypeExprKind::Apply { name, args } = &annotation.kind else {
                    continue;
                };
                if matches!(&args[0].kind, TypeExprKind::Name(word) if word == "type") {
                    if !type_params.contains(name) {
                        type_params.push(name.clone());
                    }
                }
            }
            let mut seen = Vec::new();
            for annotation in annotations {
                let TypeExprKind::Apply { name, args } = &annotation.kind else {
                    continue;
                };
                let Some(index) = params.iter().position(|param| &param.name == name) else {
                    continue;
                };
                if seen.contains(&index) {
                    self.error(
                        annotation.span,
                        format!("parameter `{name}` is annotated twice"),
                    );
                    continue;
                }
                seen.push(index);
                if matches!(&args[0].kind, TypeExprKind::Name(word) if word == "type") {
                    types[index] = ParamTy::Type(name.clone());
                } else {
                    let ty = self.resolve_type(&args[0], &type_params);
                    types[index] = ParamTy::Value(ty);
                }
            }
        } else if annotations.len() == params.len() + 1 {
            for (index, annotation) in annotations[..params.len()].iter().enumerate() {
                types[index] = ParamTy::Value(self.resolve_type(annotation, &[]));
            }
            ret = self.resolve_type(&annotations[params.len()], &[]);
        } else if !annotations.is_empty() {
            self.error(
                span,
                format!(
                    "expected {} parameter types and a return type",
                    params.len()
                ),
            );
        }
        for (index, param) in params.iter().enumerate() {
            if !param.consume {
                continue;
            }
            if matches!(&types[index], ParamTy::Type(_)) {
                self.error(
                    param.span,
                    format!("type parameter `{}` cannot be consumed", param.name),
                );
            }
        }
        let type_params = params
            .iter()
            .zip(&types)
            .filter_map(|(_, ty)| match ty {
                ParamTy::Type(name) => Some(name.clone()),
                ParamTy::Value(_) => None,
            })
            .collect();
        let consumes: Vec<bool> = params.iter().map(|param| param.consume).collect();
        FnSig {
            params: types,
            consumes: consumes.clone(),
            ret,
            type_params,
            ret_region: ReturnRegion::Caller,
            consume_marks: consumes,
            required_regions: BTreeSet::new(),
            param_names: params.iter().map(|param| param.name.clone()).collect(),
            summary: crate::summary::Summary::default(),
        }
    }

    pub(super) fn instantiate_sig_for_body(&mut self, sig: &mut FnSig) {
        let mut map = HashMap::new();
        for param in &mut sig.params {
            if let ParamTy::Value(ty) = param {
                *ty = if matches!(self.whnf(ty), Ty::Unknown) {
                    self.fresh()
                } else {
                    self.instantiate_generic(ty, &mut map)
                };
            }
        }
        sig.ret = if matches!(self.whnf(&sig.ret), Ty::Unknown) {
            self.fresh()
        } else {
            self.instantiate_generic(&sig.ret, &mut map)
        };
    }

    pub(super) fn generalize_sig_with_vars(&self, sig: &FnSig) -> (FnSig, Vec<u32>) {
        let mut tys = Vec::new();
        for param in &sig.params {
            if let ParamTy::Value(ty) = param {
                tys.push(ty.clone());
            }
        }
        tys.push(sig.ret.clone());
        let (generalized, vars) = self.generalize_with_vars(&tys);
        let mut generalized = generalized.into_iter();
        let mut next = sig.clone();
        for param in &mut next.params {
            if let ParamTy::Value(ty) = param {
                *ty = generalized.next().unwrap();
            }
        }
        next.ret = generalized.next().unwrap();
        (next, vars)
    }

    pub(super) fn check_bodies(&mut self) {
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            let ItemKind::Fn { name, params, body } = item.kind else {
                continue;
            };
            let Some(mut sig) = self.values.get(&name).and_then(|def| def.sig.clone()) else {
                continue;
            };
            self.infer = Infer::default();
            self.local_types.clear();
            self.generalized.clear();
            self.value_regions.clear();
            self.current_module = item.module.clone().unwrap_or_else(|| "$entry".to_string());
            if self.report {
                self.clear_typed();
            }
            self.instantiate_sig_for_body(&mut sig);
            self.declared_regions = self.item_declared.get(index).cloned().unwrap_or_default();
            let (ret, ret_region, required, summary) =
                self.check_fn(&name, &params, &body, &sig);
            let mut merged_summary = sig.summary.clone();
            merged_summary.union(&summary);
            let mark = self.infer.checkpoint();
            if !self.compatible_directional(&sig.ret, &ret) {
                self.infer.rollback(mark);
                let option_inner = match self.whnf(&sig.ret) {
                    Ty::Option(inner) => Some(self.resolved(&inner)),
                    _ => None,
                };
                let wrapped = option_inner.map_or(false, |inner| {
                    !matches!(self.whnf(&ret), Ty::Option(_))
                        && self.compatible_directional(&inner, &ret)
                });
                if !wrapped {
                    if has_unknown(&self.resolved(&ret)) {
                        self.error(
                            body.span,
                            format!(
                                "unknown return type for `{name}` ({}); add an annotation",
                                self.resolved(&ret)
                            ),
                        );
                    } else {
                        self.error(body.span, format!("expected {}, found {ret}", sig.ret));
                    }
                }
            }
            let resolved_ret = self.resolved(&sig.ret);
            if has_ptr(&resolved_ret) {
                self.error(
                    body.span,
                    format!("function `{name}` cannot use `ptr` in its signature"),
                );
            }
            for (index, param_ty) in sig.params.iter().enumerate() {
                if let ParamTy::Value(ty) = param_ty {
                    let resolved = self.resolved(ty);
                    if has_ptr(&resolved) {
                        let span = params.get(index).map_or(body.span, |param| param.span);
                        self.error(
                            span,
                            format!("function `{name}` cannot use `ptr` in its signature"),
                        );
                    }
                }
            }
            self.validate_local_types(&sig);
            let (mut sig, mut vars) = self.generalize_sig_with_vars(&sig);
            for id in &self.generalized {
                if !vars.contains(id) {
                    vars.push(*id);
                }
            }
            self.finish_typed(&vars);
            sig.ret_region = ret_region;
            sig.required_regions = required;
            sig.summary = merged_summary;
            let ty = sig_value_ty(&sig);
            if let Some(def) = self.values.get_mut(&name) {
                def.ty = ty;
                def.sig = Some(sig);
            }
        }
    }

    pub(super) fn report_unresolved_type(&mut self, span: Span, what: &str, ty: &Ty) {
        if self.report && has_unresolved(ty) {
            self.error(
                span,
                format!("unknown type for {what} ({ty}); add an annotation"),
            );
        }
    }

    pub(super) fn validate_local_types(&mut self, sig: &FnSig) {
        let pending = std::mem::take(&mut self.local_types);
        if !self.report {
            return;
        }
        let mut sig_vars = Vec::new();
        for param in &sig.params {
            if let ParamTy::Value(ty) = param {
                let ty = self.resolved(ty);
                collect_free_infer(&ty, &mut sig_vars);
            }
        }
        let ret = self.resolved(&sig.ret);
        collect_free_infer(&ret, &mut sig_vars);
        for (span, what, ty) in pending {
            let ty = self.resolved(&ty);
            let mut vars = Vec::new();
            collect_free_infer(&ty, &mut vars);
            if has_unknown(&ty)
                || vars
                    .iter()
                    .any(|id| !sig_vars.contains(id) && !self.generalized.contains(id))
            {
                self.report_unresolved_type(span, &what, &ty);
            }
        }
    }

    pub(super) fn validate_final_types(&mut self) {
        if !self.report {
            return;
        }
        self.infer = Infer::default();
        for index in 0..self.program.items.len() {
            let item = self.program.items[index].clone();
            match item.kind {
                ItemKind::Let { name, .. } => {
                    let Some(def) = self.values.get(&name).cloned() else {
                        continue;
                    };
                    let ty = self.resolved(&def.ty);
                    self.report_unresolved_type(item.span, &format!("value `{name}`"), &ty);
                }
                ItemKind::Fn { name, params, .. } => {
                    let Some(def) = self.values.get(&name).cloned() else {
                        continue;
                    };
                    let Some(sig) = def.sig else {
                        continue;
                    };
                    for (param, param_ty) in params.iter().zip(&sig.params) {
                        let ParamTy::Value(ty) = param_ty else {
                            continue;
                        };
                        let ty = self.resolved(ty);
                        self.report_unresolved_type(
                            param.span,
                            &format!("parameter `{}` of `{name}`", param.name),
                            &ty,
                        );
                    }
                    let ret = self.resolved(&sig.ret);
                    self.report_unresolved_type(
                        item.span,
                        &format!("return type of `{name}`"),
                        &ret,
                    );
                }
                _ => {}
            }
        }
    }
}
