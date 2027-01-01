use super::*;

impl<'a> Checker<'a> {
    pub(super) fn special_form(&mut self, name: &str, args: &[Expr], span: Span) -> Option<Ty> {
        match name {
            "new" => Some(self.new_expr(name, args, span)),
            "copy" | "clone" | "transmute" | "transmute/deep" => {
                Some(self.movement(name, args, span))
            }
            "append" => Some(self.append_expr(args, span)),
            "map" => Some(self.map_expr(args, span)),
            "invalidate" => Some(self.invalidate_expr(args, span)),
            "escape" | "escape/deep" => Some(self.escape_expr(name, args, span)),
            "as" => Some(self.cast_expr(args, span)),
            _ => None,
        }
    }

    pub(super) fn cast_expr(&mut self, args: &[Expr], span: Span) -> Ty {
        if args.len() != 2 {
            self.error(
                span,
                format!(
                    "`as` takes a type and a value, not {} arguments",
                    args.len()
                ),
            );
            for arg in args.iter().skip(1) {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let type_params = self.type_params.clone();
        let target = self.expr_as_type(&args[0], &type_params);
        let target = self.resolved(&target);
        if !matches!(target, Ty::Unknown) && !is_cast_scalar(&target) {
            self.error(
                args[0].span,
                format!("`as` target must be a primitive scalar type, found {target}"),
            );
        }
        let source = self.expr(&args[1], &Ty::Unknown);
        let source = self.resolved(&source);
        if matches!(source, Ty::Unknown | Ty::Infer(_) | Ty::Param(_)) {
            self.error(
                args[1].span,
                "cannot determine the source type of `as`; add an annotation",
            );
        } else if !is_cast_scalar(&source) && !matches!(source, Ty::IntLit) {
            self.error(
                args[1].span,
                format!("`as` needs a primitive scalar value, found {source}"),
            );
        }
        self.set_last_region(self.current_region());
        if is_cast_scalar(&target) {
            target
        } else {
            Ty::Unknown
        }
    }

    pub(super) fn product_fields(&self, ty: &Ty) -> Option<Vec<(String, Ty)>> {
        let ty = self.resolved(ty);
        let Ty::Named(name, args) = &ty else {
            return None;
        };
        let def = self.types.get(name)?;
        let TypeShape::Product(fields) = &def.shape else {
            return None;
        };
        let subst = subst_for(&def.params, args);
        Some(
            fields
                .iter()
                .map(|(field, field_ty)| (field.clone(), substitute(field_ty, &subst)))
                .collect(),
        )
    }

    pub(super) fn check_initializer_value(&mut self, value: &Expr, ty: &Ty) {
        let dest = self.current_region();
        let actual = self.expr_with_dest(value, ty, Some(vec![dest]));
        let actual = self.resolved(&actual);
        if has_ptr(&actual) {
            self.error(
                value.span,
                "`ptr` cannot be stored in a field or initializer",
            );
        }
        self.mark_aliased(value, &actual);
        self.typed_handle_value(value, ty);
        self.ensure_store_outlives_many(value, &actual, &[dest], None, "initializer");
        self.record_alloc_summary_store(value, &actual);
    }

    pub(super) fn new_expr(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.is_empty() {
            self.error(
                span,
                format!("`{name}` takes a type and an optional initializer"),
            );
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let type_params = self.type_params.clone();
        let ty = self.expr_as_type(&args[0], &type_params);
        let ty = self.resolved(&ty);
        if matches!(ty, Ty::Void) {
            self.error(
                args[0].span,
                format!("cannot allocate `void` with `{name}`"),
            );
        }
        self.set_last_region(self.current_region());
        if self.at_top_level {
            self.error(span, "top-level values cannot allocate in a region with `new`");
            for arg in &args[1..] {
                self.check_initializer_arg_unknown(arg);
            }
            self.set_last_region(self.current_region());
            return ty;
        }
        if is_cast_scalar(&ty) || matches!(ty, Ty::IntLit | Ty::Ptr) {
            self.error(
                args[0].span,
                format!("`new` cannot allocate scalar type {ty}. Use a value or wrap it in a struct"),
            );
            for arg in &args[1..] {
                self.check_initializer_arg_unknown(arg);
            }
            self.set_last_region(self.current_region());
            return ty;
        }
        if matches!(&ty, Ty::Array(..)) {
            self.error(
                span,
                "`new` cannot allocate a fixed array; fixed arrays are stack or static values",
            );
            for arg in &args[1..] {
                self.check_initializer_arg_unknown(arg);
            }
            self.set_last_region(self.current_region());
            return ty;
        }
        if matches!(&ty, Ty::Named(name, _) if name == "table-entry") {
            self.error(
                span,
                "`new` cannot construct a table entry; use `(table-entries t)`",
            );
            for arg in &args[1..] {
                self.check_initializer_arg_unknown(arg);
            }
            self.set_last_region(self.current_region());
            return ty;
        }
        if args.len() == 1 {
            return ty;
        }
        if matches!(&ty, Ty::Named(name, _) if name == "table") {
            self.error(
                span,
                "`new` table initializer does not accept values; tables start empty",
            );
            for arg in &args[1..] {
                self.check_initializer_arg_unknown(arg);
            }
            self.set_last_region(self.current_region());
            return ty;
        }
        let named_count = args[1..]
            .iter()
            .filter(|arg| matches!(arg.kind, ExprKind::NamedFields(_)))
            .count();
        if named_count > 0 {
            if named_count > 1 || args.len() != 2 {
                self.error(span, "named fields cannot be mixed with positional values");
                for arg in &args[1..] {
                    self.check_initializer_arg_unknown(arg);
                }
                self.set_last_region(self.current_region());
                return ty;
            }
            let ExprKind::NamedFields(fields) = &args[1].kind else {
                unreachable!();
            };
            let Some(product) = self.product_fields(&ty) else {
                self.error(
                    args[1].span,
                    format!("named field initializer needs a product type, found {ty}"),
                );
                for (_, value) in fields {
                    self.expr(value, &Ty::Unknown);
                }
                self.set_last_region(self.current_region());
                return ty;
            };
            let mut seen = HashSet::new();
            for (field, value) in fields {
                if !seen.insert(field.clone()) {
                    self.error(
                        value.span,
                        format!("field `{field}` is initialized more than once"),
                    );
                }
                if let Some((_, field_ty)) = product.iter().find(|(name, _)| name == field) {
                    let field_ty = field_ty.clone();
                    self.check_initializer_value(value, &field_ty);
                } else {
                    self.error(value.span, format!("type {ty} has no field `{field}`"));
                    self.expr(value, &Ty::Unknown);
                }
            }
            self.set_last_region(self.current_region());
            return ty;
        }
        let product = self.product_fields(&ty);
        match &ty {
            Ty::Array(len, item) => {
                if args.len() != 2 {
                    self.error(
                        span,
                        format!(
                            "`{name}` fixed array initializer takes one list, not {} values",
                            args.len() - 1
                        ),
                    );
                    for arg in &args[1..] {
                        self.expr(arg, &Ty::Unknown);
                    }
                    self.set_last_region(self.current_region());
                    return ty;
                }
                if matches!(args[1].kind, ExprKind::List(_)) {
                    let _ = item;
                    self.expr(&args[1], &ty);
                } else {
                    self.error(
                        args[1].span,
                        format!(
                            "`{name}` fixed array `[{len}]...` initializer must be a list of {len} elements"
                        ),
                    );
                    self.expr(&args[1], &Ty::Unknown);
                }
                self.set_last_region(self.current_region());
                ty
            }
            Ty::Slice(item) | Ty::Growable(item) => {
                if args.len() != 2 {
                    self.error(
                        span,
                        format!(
                            "`{name}` slice initializer takes one size or list, not {} values",
                            args.len() - 1
                        ),
                    );
                    for arg in &args[1..] {
                        self.expr(arg, &Ty::Unknown);
                    }
                    self.set_last_region(self.current_region());
                    return ty;
                }
                let elem_ty = (**item).clone();
                let alloc_region = self.current_region();
                match &args[1].kind {
                    ExprKind::List(values) => {
                        for value in values {
                            let actual = self.expr_with_dest(
                                value,
                                &elem_ty,
                                Some(vec![alloc_region]),
                            );
                            let actual = self.resolved(&actual);
                            self.mark_aliased(value, &actual);
                            self.typed_handle_value(value, &actual);
                            self.ensure_store_outlives_many(
                                value,
                                &actual,
                                &[alloc_region],
                                None,
                                "slice initializer",
                            );
                            self.record_alloc_summary_store(value, &actual);
                        }
                    }
                    ExprKind::Str(_) if matches!(elem_ty, Ty::Int(Int::U8)) => {
                        let bytes = Ty::Slice(Box::new(Ty::Int(Int::U8)));
                        self.expr_with_dest(&args[1], &bytes, Some(vec![alloc_region]));
                    }
                    _ => {
                        self.size_expr(&args[1]);
                    }
                }
                self.set_last_region(self.current_region());
                ty
            }
            _ if product.is_some() => {
                let fields = product.unwrap();
                let provided = &args[1..];
                if provided.len() > fields.len() {
                    self.error(
                        span,
                        format!(
                            "`{name}` initializes {} values for {ty}, which has {} fields",
                            provided.len(),
                            fields.len()
                        ),
                    );
                }
                if let Some(indexes) = positional_field_indexes(&fields, provided) {
                    for (arg, index) in provided.iter().zip(indexes) {
                        let field_ty = fields[index].1.clone();
                        self.check_initializer_value(arg, &field_ty);
                    }
                } else {
                    for (arg, (_, field_ty)) in provided.iter().zip(fields.iter()) {
                        let field_ty = field_ty.clone();
                        self.check_initializer_value(arg, &field_ty);
                    }
                    for arg in provided.iter().skip(fields.len()) {
                        self.expr(arg, &Ty::Unknown);
                    }
                }
                self.set_last_region(self.current_region());
                ty
            }
            _ => {
                self.error(
                    args[1].span,
                    format!(
                        "`{name}` initializer needs a slice or product type, found {ty}"
                    ),
                );
                for arg in &args[1..] {
                    self.expr(arg, &Ty::Unknown);
                }
                self.set_last_region(self.current_region());
                ty
            }
        }
    }

    pub(super) fn check_initializer_arg_unknown(&mut self, arg: &Expr) {
        match &arg.kind {
            ExprKind::NamedFields(fields) => {
                for (_, value) in fields {
                    self.expr(value, &Ty::Unknown);
                }
            }
            _ => {
                self.expr(arg, &Ty::Unknown);
            }
        }
    }

    pub(super) fn movement(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.len() != 2 {
            self.error(
                span,
                format!("`{name}` takes a value and a destination region"),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let destination = self.check_destination(&args[1]);
        if let Some(dest) = destination {
            let action = match name {
                "clone" => "cloning",
                "copy" => "copying",
                _ => "transmuting",
            };
            self.arena_allocation(dest, action, span);
        }
        let fallback_region = self.current_region();
        match name {
            "copy" => {
                let ty = self.expr(&args[0], &Ty::Unknown);
                let source_regions = self.last_regions.clone();
                if self.has_owning(&ty) {
                    self.error(
                        span,
                        format!("`copy` cannot copy owning type {ty}; use `clone`"),
                    );
                } else if self.has_nested_handle(&ty, &mut Vec::new()) {
                    if let Some(dest) = destination {
                        if source_regions
                            .iter()
                            .any(|region| !self.is_ancestor(*region, dest))
                        {
                            self.error(
                                span,
                                format!(
                                    "`copy` cannot prove source storage outlives destination region; use `clone`"
                                ),
                            );
                        }
                    }
                }
                self.set_last_region(destination.unwrap_or(fallback_region));
                ty
            }
            "clone" => {
                let ty = self.expr(&args[0], &Ty::Unknown);
                if matches!(self.resolved(&ty), Ty::Array(..)) {
                    self.error(
                        span,
                        format!("`clone` is not supported for fixed array type {ty}"),
                    );
                }
                self.set_last_region(destination.unwrap_or(fallback_region));
                ty
            }
            "transmute" => {
                if let Some(ty) = self.top_level_array_ty(&args[0]) {
                    self.error(
                        span,
                        format!("`transmute` is not supported for fixed array type {ty}"),
                    );
                    self.set_last_region(destination.unwrap_or(fallback_region));
                    return ty;
                }
                let ty = self.take_source(&args[0], name);
                if matches!(self.resolved(&ty), Ty::Array(..)) {
                    self.error(
                        span,
                        format!("`transmute` is not supported for fixed array type {ty}"),
                    );
                    self.set_last_region(destination.unwrap_or(fallback_region));
                    return ty;
                }
                let source_regions = self.last_regions.clone();
                if !self.owns(&ty)
                    && self.needs_deep_move(&ty)
                    && destination.map_or(false, |dest| {
                        source_regions
                            .iter()
                            .any(|region| !self.is_ancestor(*region, dest))
                    })
                {
                    self.error(
                        span,
                        "`transmute` would move a handle across regions; use `transmute/deep`",
                    );
                }
                self.set_last_region(destination.unwrap_or(fallback_region));
                ty
            }
            _ => {
                if let Some(ty) = self.top_level_array_ty(&args[0]) {
                    self.error(
                        span,
                        format!("`{name}` is not supported for fixed array type {ty}"),
                    );
                    self.set_last_region(destination.unwrap_or(fallback_region));
                    return ty;
                }
                let ty = self.take_source(&args[0], name);
                if matches!(self.resolved(&ty), Ty::Array(..)) {
                    self.error(
                        span,
                        format!("`{name}` is not supported for fixed array type {ty}"),
                    );
                }
                self.set_last_region(destination.unwrap_or(fallback_region));
                ty
            }
        }
    }

    pub(super) fn top_level_array_ty(&mut self, expr: &Expr) -> Option<Ty> {
        let ExprKind::Name(name) = &expr.kind else {
            return None;
        };
        if self.lookup_var(name).is_some() {
            return None;
        }
        let ty = self.values.get(name)?.ty.clone();
        let ty = self.instantiate(&ty);
        let ty = self.resolved(&ty);
        if matches!(ty, Ty::Array(..)) {
            Some(ty)
        } else {
            None
        }
    }

    pub(super) fn append_expr(&mut self, args: &[Expr], span: Span) -> Ty {
        let fallback = self.current_region();
        if !self.check_arity("append", args, 2, span) {
            self.set_last_region(fallback);
            return Ty::Unknown;
        }
        if let Some(ty) = self.top_level_array_ty(&args[0]) {
            let Ty::Array(_, item) = &ty else {
                unreachable!();
            };
            self.error(
                args[0].span,
                format!(
                    "`append` cannot grow fixed array `{ty}`; declare a growable `[..]{item}` instead"
                ),
            );
            let item = (**item).clone();
            self.expr(&args[1], &item);
            self.set_last_region(fallback);
            return ty;
        }
        let is_lvalue = matches!(
            args[0].kind,
            ExprKind::Name(_) | ExprKind::Field { .. } | ExprKind::Index { .. }
        );
        let before = self.errors.len();
        let (slice_ty, mutable) = if is_lvalue {
            let info = self.lvalue_info(&args[0]);
            if info.table.is_some() {
                self.error(
                    args[0].span,
                    "`append` cannot target a table entry; assign a new value instead",
                );
            }
            if let ExprKind::Name(name) = &args[0].kind {
                if self
                    .lookup_var(name)
                    .map_or(false, |var| var.decl_span.is_none())
                {
                    self.error(
                        args[0].span,
                        format!(
                            "`append` cannot target parameter `{name}`; parameters are immutable"
                        ),
                    );
                }
            }
            (info.ty, info.mutable)
        } else {
            let ty = self.expr(&args[0], &Ty::Unknown);
            self.error(args[0].span, "`append` needs a mutable slice lvalue");
            (ty, false)
        };
        if !mutable && self.errors.len() == before {
            self.error(args[0].span, "`append` needs a mutable slice binding");
        }
        let slice_ty = self.resolved(&slice_ty);
        let elem_ty = match &slice_ty {
            Ty::Growable(item) => Some((**item).clone()),
            Ty::Slice(item) => {
                self.error(
                    args[0].span,
                    format!(
                        "`append` needs a growable slice; `{slice_ty}` is a slice view, declare it `[..]{item}` instead"
                    ),
                );
                None
            }
            Ty::Array(len, item) => {
                self.error(
                    args[0].span,
                    format!(
                        "`append` cannot grow fixed array `[{len}]{item}`; declare a growable `[..]{item}` instead"
                    ),
                );
                None
            }
            Ty::Infer(_) => {
                let item = self.fresh();
                let slice = Ty::Growable(Box::new(item.clone()));
                self.unify_types(&slice_ty, &slice);
                Some(item)
            }
            Ty::Unknown => None,
            other => {
                self.error(
                    args[0].span,
                    format!("`append` needs a slice `[..]T`, found {other}"),
                );
                None
            }
        };
        let (dest_regions, owner_storage) = match &args[0].kind {
            ExprKind::Name(_) => (self.possible_places_at(&args[0]), None),
            ExprKind::Field { target: base, .. } => {
                let root = lvalue_root(&args[0]);
                let var = root.as_deref().and_then(|root| self.lookup_var(root));
                (
                    self.possible_places_at(base),
                    var.and_then(|var| var.storage),
                )
            }
            ExprKind::Index { target: base, .. } => (self.possible_places_at(base), None),
            _ => (Vec::new(), None),
        };
        if elem_ty.is_some() {
            self.store_allocation(&args[0], "appending", span);
        }
        let value_expected = elem_ty.clone().unwrap_or(Ty::Unknown);
        let value_dest = if dest_regions.is_empty() {
            None
        } else {
            Some(dest_regions.clone())
        };
        let value_ty = self.expr_with_dest(&args[1], &value_expected, value_dest);
        let value_ty = self.resolved(&value_ty);
        if has_ptr(&value_ty) {
            self.error(args[1].span, "`ptr` cannot be stored in a slice element");
        }
        if let Some(elem_ty) = elem_ty {
            self.mark_aliased(&args[1], &value_ty);
            self.typed_handle_value(&args[1], &elem_ty);
            if !dest_regions.is_empty() {
                self.ensure_store_outlives_many(
                    &args[1],
                    &value_ty,
                    &dest_regions,
                    owner_storage,
                    "append",
                );
            }
            let value_info = self.value_regions.get(&args[1].span).cloned();
            if let (Some(root), Some(info)) = (lvalue_root(&args[0]), value_info) {
                let mut refs = Vec::new();
                Self::push_regions(&mut refs, &info.owns);
                for region in &info.refs {
                    Self::push_region(&mut refs, *region);
                }
                let mut places = Vec::new();
                for region in info.places.iter().chain(info.stored.iter()) {
                    Self::push_region(&mut places, *region);
                }
                let children = self.escape_children(&args[1]);
                if let Some(var) = self.var_mut(&root) {
                    Self::extend_origins(&mut var.children, &children);
                    for region in refs {
                        Self::push_region(&mut var.refs, region);
                    }
                    for region in &places {
                        Self::push_region(&mut var.stored, *region);
                    }
                    match &args[0].kind {
                        ExprKind::Field { name, .. } => {
                            let entry = var.field_places.entry(name.clone()).or_default();
                            for region in &places {
                                Self::push_region(entry, *region);
                            }
                        }
                        ExprKind::Index { .. } | ExprKind::Name(_) => {
                            for region in &places {
                                Self::push_region(&mut var.elem_places, *region);
                            }
                        }
                        _ => {}
                    }
                }
            }
            let value_handle_origin = if self.has_handle(&value_ty) {
                self.expr_handle_origin(&args[1])
            } else {
                None
            };
            let target_origin = self.expr_handle_origin(&args[0]);
            if self.has_handle(&value_ty) {
                self.check_closure_handle_store(
                    target_origin.as_deref(),
                    value_handle_origin.as_deref(),
                    span,
                );
            }
            if self.has_handle(&value_ty) {
                let dest_origins = self.summary_origins_of(&args[0], None).all();
                self.record_summary_value_store(&dest_origins, &args[1], &value_ty);
            }
        }
        self.set_last_region(fallback);
        Ty::Void
    }

    pub(super) fn map_expr(&mut self, args: &[Expr], span: Span) -> Ty {
        if !self.check_arity("map", args, 2, span) {
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let result_region = self.current_region();
        let fn_ty = self.expr(&args[0], &Ty::Unknown);
        let fn_ty = self.resolved(&fn_ty);
        let slice_ty = self.expr(&args[1], &Ty::Unknown);
        let slice_ty = self.resolved(&slice_ty);
        let elem_ty = match &slice_ty {
            Ty::Slice(item) | Ty::Growable(item) => Some((**item).clone()),
            Ty::Infer(_) => {
                let item = self.fresh();
                let slice = Ty::Slice(Box::new(item.clone()));
                if self.unify_types(&slice_ty, &slice) {
                    Some(self.resolved(&item))
                } else {
                    None
                }
            }
            Ty::Unknown => None,
            other => {
                self.error(
                    args[1].span,
                    format!("`map` needs a slice, found {other}"),
                );
                None
            }
        };
        let fn_parts = if matches!(self.whnf(&fn_ty), Ty::Infer(_)) {
            let param = self.fresh();
            let ret = self.fresh();
            let expected = Ty::Fn(vec![param.clone()], Box::new(ret.clone()));
            if self.unify_types(&fn_ty, &expected) {
                Some((vec![param], ret))
            } else {
                None
            }
        } else if matches!(self.whnf(&fn_ty), Ty::Unknown) {
            None
        } else {
            let parts = self.callable(&fn_ty);
            if parts.is_none() {
                self.error(
                    args[0].span,
                    format!("`map` needs a function, found {fn_ty}"),
                );
            }
            parts
        };
        let out_ty = if let Some((params, ret)) = fn_parts {
            if params.len() != 1 {
                self.error(
                    args[0].span,
                    format!(
                        "`map` function takes {} arguments, not 1",
                        params.len()
                    ),
                );
            } else if let Some(elem_ty) = &elem_ty {
                if !matches!(elem_ty, Ty::Unknown | Ty::Infer(_)) {
                    if !self.unify_types(&params[0], elem_ty) {
                        let param = self.resolved(&params[0]);
                        self.error(
                            args[0].span,
                            format!(
                                "`map` function takes {param}, found slice of {elem_ty}"
                            ),
                        );
                    }
                } else if matches!(elem_ty, Ty::Infer(_)) {
                    self.unify_types(&params[0], elem_ty);
                }
            }
            self.indirect_allocations(&args[0], &params, &ret, &args[1..], span, true);
            let out = self.resolved(&ret);
            if has_ptr(&out) {
                self.error(span, "`ptr` cannot be stored in a slice element");
            }
            out
        } else {
            Ty::Unknown
        };
        if let Some(elem_ty) = &elem_ty {
            if (self.has_handle(elem_ty) || self.has_owning(elem_ty))
                && !matches!(elem_ty, Ty::Unknown | Ty::Infer(_))
            {
                self.mark_aliased(&args[1], &slice_ty);
            }
        }
        self.set_last_region(result_region);
        Ty::Slice(Box::new(out_ty))
    }
}
