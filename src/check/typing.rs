use super::*;

impl<'a> Checker<'a> {
    pub(super) fn size_expr(&mut self, expr: &Expr) -> Ty {
        let size = Ty::Int(Int::U64);
        let actual = self.expr_inner(expr, &size, None);
        let mut actual = self.resolved(&actual);
        if matches!(self.whnf(&actual), Ty::Infer(_)) && self.unify_types(&actual, &size) {
            actual = self.resolved(&actual);
        }
        let ty = actual.clone();
        if !matches!(actual, Ty::Int(_) | Ty::IntLit | Ty::Unknown) {
            self.error(
                expr.span,
                format!("size expression must be an integer, found {actual}"),
            );
        }
        if self.report {
            self.typed_exprs.insert(expr.span, ty.clone());
            if matches!(expr.kind, ExprKind::Call { .. }) {
                if let Some(info) = self.typed_calls.get_mut(&expr.span) {
                    info.ret = ty.clone();
                }
            }
        }
        ty
    }

    pub(super) fn expr_inner(
        &mut self,
        expr: &Expr,
        expected: &Ty,
        dest: Option<&[RegionId]>,
    ) -> Ty {
        match &expr.kind {
            ExprKind::Int(_) => {
                let expected = self.whnf(expected);
                let ty = int_literal_type(&expected);
                self.set_last_region(self.current_region());
                ty
            }
            ExprKind::Float(_) => {
                let expected = self.whnf(expected);
                let ty = float_literal_type(&expected);
                self.set_last_region(self.current_region());
                ty
            }
            ExprKind::Str(_) => {
                let regions = self.fresh_regions(dest);
                self.set_last_regions(&regions);
                Ty::Slice(Box::new(Ty::Int(Int::U8)))
            }
            ExprKind::Char(_) => {
                self.set_last_region(self.current_region());
                Ty::Int(Int::U8)
            }
            ExprKind::Bool(_) => {
                self.set_last_region(self.current_region());
                Ty::Bool
            }
            ExprKind::Null => {
                self.set_last_region(self.current_region());
                Ty::Ptr
            }
            ExprKind::Name(name) => self.name_expr(name, expr.span),
            ExprKind::Field { target, name } => {
                let ty = self.expr(target, &Ty::Unknown);
                let regions = self.last_regions.clone();
                let result = self.field_type(&ty, name, expr.span);
                self.set_last_regions(&regions);
                result
            }
            ExprKind::Variant { name, payload } => {
                self.variant_expr(name, payload, expected, expr.span, dest)
            }
            ExprKind::Call { callee, args } => {
                self.call(callee, args, expected, expr.span, dest)
            }
            ExprKind::ExternCall { name, args } => {
                self.extern_call(name, args, expr.span)
            }
            ExprKind::Index { target, index } => {
                let ty = self.expr(target, &Ty::Unknown);
                let regions = self.last_regions.clone();
                let resolved_ty = self.resolved(&ty);
                if let Some((key_ty, val_ty)) = self.table_types(&resolved_ty) {
                    self.expr(index, &key_ty);
                    let result = Ty::Option(Box::new(val_ty));
                    if self.is_unboxed_option(&result) {
                        self.set_last_regions(&regions);
                    } else {
                        self.set_last_region(self.current_region());
                    }
                    return result;
                }
                self.size_expr(index);
                let result = self.element_type(&resolved_ty, expr.span);
                self.set_last_regions(&regions);
                result
            }
            ExprKind::Slice { target, start, end } => {
                self.slice_expr(target, start, end, expr.span)
            }
            ExprKind::Or { value, fallback } => {
                self.or_expr(value, fallback, expected, dest)
            }
            ExprKind::Fail => {
                self.error(expr.span, "`fail` is only valid as `or fail`");
                self.set_last_region(self.current_region());
                Ty::Unknown
            }
            ExprKind::If {
                branches,
                otherwise,
            } => self.if_expr(branches, otherwise, expected, dest),
            ExprKind::While { cond, body } => self.while_expr(cond, body),
            ExprKind::Match { value, arms } => {
                self.match_expr(value, arms, expected, dest)
            }
            ExprKind::Region { name, body } => self.region_expr(name, body, expr.span),
            ExprKind::Subregion { name, body } => self.subregion_expr(name, body, expr.span),
            ExprKind::Using { target, body } => self.using_expr(target, body, dest),
            ExprKind::Fn { params, body } => {
                let ty = self.closure_expr(params, body, expected, expr.span);
                if has_ptr(&self.resolved(&ty)) {
                    self.error(
                        expr.span,
                        "`ptr` cannot appear in a function or closure type",
                    );
                }
                ty
            }
            ExprKind::Type(_) => {
                self.error(expr.span, "a type is not a value");
                self.set_last_region(self.current_region());
                Ty::Unknown
            }
            ExprKind::NamedFields(fields) => {
                self.error(
                    expr.span,
                    "named fields are only valid as a `new` initializer",
                );
                for (_, value) in fields {
                    self.expr(value, &Ty::Unknown);
                }
                self.set_last_region(self.current_region());
                Ty::Unknown
            }
            ExprKind::List(values) => self.list_expr(values, expected, dest),
        }
    }

    pub(super) fn list_expr(
        &mut self,
        values: &[Expr],
        expected: &Ty,
        dest: Option<&[RegionId]>,
    ) -> Ty {
        let regions = self.fresh_regions(dest);
        let expected = self.resolved(expected);
        let (explicit_elem, result_array) = match &self.whnf(&expected) {
            Ty::Slice(item) | Ty::Growable(item) => (Some((**item).clone()), None),
            Ty::Array(len, item) => (Some((**item).clone()), Some(*len)),
            _ => (None, None),
        };
        let result_growable = matches!(self.whnf(&expected), Ty::Growable(_));
        if let Some(len) = result_array {
            if values.len() as u64 != len {
                self.error(
                    values
                        .first()
                        .map_or(Span::new(0, 0, 0, 0), |value| value.span),
                    format!(
                        "fixed array `{expected}` needs exactly {len} elements, found {}",
                        values.len()
                    ),
                );
            }
        }
        let mut elem_ty = explicit_elem.clone();
        for value in values {
            let actual = match &explicit_elem {
                Some(elem) => {
                    self.expr_with_dest(value, elem, Some(regions.clone()))
                }
                None => {
                    self.expr_with_dest(value, &Ty::Unknown, Some(regions.clone()))
                }
            };
            let actual = self.resolved(&actual);
            if has_ptr(&actual) {
                self.error(value.span, "`ptr` cannot be stored in a slice element");
            }
            self.mark_aliased(value, &actual);
            if let Some(elem) = &explicit_elem {
                self.typed_handle_value(value, elem);
            }
            self.ensure_store_outlives_many(
                value,
                &actual,
                &regions,
                None,
                "slice literal",
            );
            self.record_alloc_summary_store(value, &actual);
            if explicit_elem.is_none() {
                match &elem_ty {
                    None => elem_ty = Some(actual.clone()),
                    Some(existing) => {
                        elem_ty = Some(self.merge_list_elem(existing, &actual, value.span));
                    }
                }
            }
        }
        let elem_ty = elem_ty.unwrap_or(Ty::Unknown);
        self.set_last_regions(&regions);
        if let Some(len) = result_array {
            Ty::Array(len, Box::new(elem_ty))
        } else if result_growable {
            self.error(
                values.first().map_or(Span::new(0, 0, 0, 0), |value| value.span),
                "growable `[..]T` values must be created with `new`",
            );
            Ty::Growable(Box::new(elem_ty))
        } else {
            Ty::Array(values.len() as u64, Box::new(elem_ty))
        }
    }

    pub(super) fn merge_list_elem(&mut self, elem_ty: &Ty, actual: &Ty, span: Span) -> Ty {
        let elem_ty = self.resolved(elem_ty);
        let actual = self.resolved(actual);
        match (&elem_ty, &actual) {
            (Ty::Unknown, _) => return actual,
            (Ty::IntLit, Ty::Int(_) | Ty::Float(_)) => return actual,
            (Ty::Float(_) | Ty::Int(_), Ty::IntLit) => return elem_ty,
            _ => {}
        }
        let mark = self.infer.checkpoint();
        if self.unify_types(&elem_ty, &actual) {
            return self.resolved(&elem_ty);
        }
        self.infer.rollback(mark);
        self.error(
            span,
            format!("slice elements must have the same type; expected {elem_ty}, found {actual}"),
        );
        elem_ty
    }

    pub(super) fn name_expr(&mut self, name: &str, span: Span) -> Ty {
        if let Some((index, var)) = self
            .lookup_var_at(name)
            .map(|(index, var)| (index, var.clone()))
        {
            self.note_capture(index, name);
            if !var.alive {
                self.error(span, Self::moved_message(name, &var));
            }
            self.set_last_regions(&var.regions);
            return self.instantiate(&var.ty);
        }
        if let Some(def) = self.values.get(name).cloned() {
            if let Some(sig) = &def.sig {
                if !sig.type_params.is_empty() {
                    self.error(
                        span,
                        format!("generic function `{name}` needs type arguments"),
                    );
                }
            }
            self.set_last_region(MAIN_REGION);
            return self.instantiate(&def.ty);
        }
        if let Some(module) = self.modules.get(name) {
            self.error(
                span,
                format!(
                    "module `{name}` cannot be used as a value ({module}): module loading is not implemented"
                ),
            );
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        if self.types.contains_key(name) || builtin_type_name(name) {
            self.error(span, format!("type `{name}` cannot be used as a value"));
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        self.error(span, format!("unknown name `{name}`"));
        self.set_last_region(self.current_region());
        Ty::Unknown
    }

    pub(super) fn expect(&mut self, span: Span, expected: &Ty, actual: &Ty) {
        let expected = self.resolved(expected);
        let actual = self.resolved(actual);
        if matches!(self.whnf(&expected), Ty::Unknown) {
            return;
        }
        let closure_to_handle =
            matches!(actual, Ty::Closure(..)) && self.fn_ty(&expected).is_some();
        if closure_to_handle {
            self.error(
                span,
                "capturing closure cannot be stored in a typed function handle",
            );
        } else {
            let mark = self.infer.checkpoint();
            if !self.compatible_directional(&expected, &actual) {
                self.infer.rollback(mark);
                let option_inner = match self.whnf(&expected) {
                    Ty::Option(inner) => Some(self.resolved(&inner)),
                    _ => None,
                };
                if let Some(inner) = option_inner {
                    if !matches!(self.whnf(&actual), Ty::Option(_)) {
                        let mark = self.infer.checkpoint();
                        if self.compatible_directional(&inner, &actual) {
                            return;
                        }
                        self.infer.rollback(mark);
                    }
                }
                if has_unknown(&actual) {
                    self.error(
                        span,
                        format!(
                            "expected {expected}, found {actual}; add an annotation to resolve the unknown type"
                        ),
                    );
                } else {
                    self.error(span, format!("expected {expected}, found {actual}"));
                }
            }
        }
    }

    pub(super) fn compatible_directional(&mut self, expected: &Ty, actual: &Ty) -> bool {
        let expected = self.whnf(expected);
        let actual = self.whnf(actual);
        match (&expected, &actual) {
            (Ty::Slice(expected), Ty::Growable(actual)) => {
                self.compatible_directional(expected, actual)
            }
            (Ty::Slice(expected), Ty::Array(_, actual)) => {
                self.compatible_directional(expected, actual)
            }
            (Ty::Growable(_), Ty::Slice(_))
            | (Ty::Array(..), Ty::Slice(_)) => false,
            (Ty::Slice(expected), Ty::Slice(actual))
            | (Ty::Growable(expected), Ty::Growable(actual))
            | (Ty::Option(expected), Ty::Option(actual)) => {
                self.compatible_directional(expected, actual)
            }
            (Ty::Result(ok, err), Ty::Result(ok2, err2)) => {
                self.compatible_directional(ok, ok2)
                    && self.compatible_directional(err, err2)
            }
            _ => self.unify_types(&expected, &actual),
        }
    }

    pub(super) fn typed_handle_value(&mut self, value: &Expr, expected: &Ty) {
        if self.fn_ty(expected).is_some() {
            self.check_typed_handle_arg(value, value.span);
        }
    }

    pub(super) fn check_typed_handle_arg(&mut self, arg: &Expr, span: Span) {
        let ExprKind::Name(fn_name) = &arg.kind else {
            return;
        };
        let fn_name = fn_name.clone();
        if self.lookup_var(&fn_name).is_some() {
            return;
        }
        let Some(sig) = self
            .values
            .get(&fn_name)
            .and_then(|def| def.sig.as_ref())
        else {
            return;
        };
        let stores: Vec<(String, String)> = sig
            .summary
            .stores
            .iter()
            .filter_map(|&(dest, value)| match (dest, value) {
                (Origin::Param(dest), Origin::Param(source))
                | (Origin::Param(dest), Origin::Inside(source)) => {
                    let dest_name = sig.param_names.get(dest)?.clone();
                    let source_name = sig.param_names.get(source)?.clone();
                    Some((dest_name, source_name))
                }
                _ => None,
            })
            .collect();
        for (dest_name, source_name) in stores {
            self.error(
                span,
                format!(
                    "`{fn_name}` stores handle parameter `{source_name}` into handle parameter `{dest_name}`; it cannot be used as a typed function handle"
                ),
            );
        }
    }

    pub(super) fn table_types(&self, ty: &Ty) -> Option<(Ty, Ty)> {
        let ty = self.resolved(ty);
        let Ty::Named(name, args) = ty else {
            return None;
        };
        if name != "table" || args.len() != 2 {
            return None;
        }
        Some((args[0].clone(), args[1].clone()))
    }

    pub(super) fn valid_table_key(&self, ty: &Ty) -> bool {
        match self.resolved(ty) {
            Ty::Bool | Ty::Int(_) | Ty::IntLit | Ty::Float(_) => true,
            Ty::Slice(item) => matches!(self.resolved(&item), Ty::Int(Int::U8)),
            Ty::Unknown | Ty::Infer(_) | Ty::Param(_) | Ty::Generic(_) => true,
            _ => false,
        }
    }

    pub(super) fn field_type(&mut self, ty: &Ty, name: &str, span: Span) -> Ty {
        let ty = self.resolved(ty);
        if matches!(&ty, Ty::Named(type_name, _) if type_name == "table") {
            self.error(span, format!("cannot access field `{name}` on a table"));
            return Ty::Unknown;
        }
        if matches!(ty, Ty::Option(_)) {
            self.error(
                span,
                format!("cannot access field `{name}` on union {ty}; unpack it first"),
            );
            return Ty::Unknown;
        }
        match &ty {
            Ty::Unknown => Ty::Unknown,
            Ty::Infer(_) => {
                let mut owners = Vec::new();
                let mut names: Vec<_> = self.types.keys().cloned().collect();
                names.sort();
                for type_name in names {
                    if type_name == "table" || type_name == "table-entry" {
                        continue;
                    }
                    let Some(def) = self.types.get(&type_name) else {
                        continue;
                    };
                    if let TypeShape::Product(fields) = &def.shape {
                        if fields.iter().any(|(field, _)| field == name) {
                            owners.push(type_name);
                        }
                    }
                }
                if owners.len() != 1 {
                    if owners.is_empty() {
                        self.error(span, format!("type {ty} has no field `{name}`"));
                    } else {
                        self.error(
                            span,
                            format!("field `{name}` is ambiguous; annotate the value"),
                        );
                    }
                    return Ty::Unknown;
                }
                let type_name = owners.remove(0);
                let def = self.types[&type_name].clone();
                let args: Vec<Ty> = (0..def.params.len()).map(|_| self.fresh()).collect();
                let TypeShape::Product(fields) = &def.shape else {
                    return Ty::Unknown;
                };
                let field_ty = fields
                    .iter()
                    .find(|(field, _)| field == name)
                    .map(|(_, field_ty)| substitute(field_ty, &subst_for(&def.params, &args)))
                    .unwrap_or(Ty::Unknown);
                let receiver = Ty::Named(type_name, args);
                self.unify_types(&ty, &receiver);
                field_ty
            }
            Ty::Named(type_name, args) => {
                let Some(def) = self.types.get(type_name).cloned() else {
                    self.error(span, format!("unknown type `{type_name}`"));
                    return Ty::Unknown;
                };
                let TypeShape::Product(fields) = &def.shape else {
                    self.error(span, format!("type `{type_name}` has no fields"));
                    return Ty::Unknown;
                };
                let Some((_, field_ty)) = fields.iter().find(|(field, _)| field == name) else {
                    self.error(span, format!("type `{type_name}` has no field `{name}`"));
                    return Ty::Unknown;
                };
                let subst = subst_for(&def.params, args);
                substitute(field_ty, &subst)
            }
            _ => {
                self.error(span, format!("type {ty} has no field `{name}`"));
                Ty::Unknown
            }
        }
    }

    pub(super) fn element_type(&mut self, ty: &Ty, span: Span) -> Ty {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Slice(item) | Ty::Growable(item) | Ty::Array(_, item) => (**item).clone(),
            Ty::Infer(_) => {
                let item = self.fresh();
                let slice = Ty::Slice(Box::new(item.clone()));
                if self.unify_types(&ty, &slice) {
                    item
                } else {
                    Ty::Unknown
                }
            }
            Ty::Unknown => Ty::Unknown,
            _ => {
                self.error(span, format!("type {ty} cannot be indexed"));
                Ty::Unknown
            }
        }
    }
}
