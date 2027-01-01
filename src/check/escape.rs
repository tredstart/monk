use super::*;

impl<'a> Checker<'a> {
    // An older value survives under its original name. Treat its result
    // just like a second reference to that name, including creator rights.
    pub(super) fn escape_alias<'b>(&self, expr: &'b Expr) -> Option<&'b Expr> {
        let ExprKind::Call { callee, args } = &expr.kind else {
            return None;
        };
        if !matches!(&callee.kind, ExprKind::Name(n) if n == "escape" || n == "escape/deep") {
            return None;
        }
        let arg = args.first()?;
        let ExprKind::Name(name) = &arg.kind else {
            return None;
        };
        self.lookup_var(name)
            .is_none_or(|var| var.alive)
            .then_some(arg)
    }

    // Keep the names behind constructor arguments so later mutations of a
    // child are visible when checking the graph at the checkpoint.
    pub(super) fn escape_children(&self, expr: &Expr) -> Vec<String> {
        let mut children = Vec::new();
        if self.subregions.is_empty() {
            return children;
        }
        let mut work = vec![expr];
        while let Some(value) = work.pop() {
            if let Some(info) = self.value_regions.get(&value.span) {
                Self::extend_origins(&mut children, &info.sources);
            }
            match &value.kind {
                ExprKind::Call { callee, args } => {
                    if let ExprKind::Name(name) = &callee.kind {
                        if name == "new" || self.types.contains_key(name) {
                            work.extend(args);
                        }
                    }
                }
                ExprKind::List(values) => work.extend(values),
                ExprKind::NamedFields(fields) => work.extend(fields.iter().map(|(_, v)| v)),
                ExprKind::Variant { payload, .. } => work.extend(payload),
                _ => {}
            }
        }
        children
    }

    fn short_escape_child(&self, root: &Var, frame: &SubregionFrame) -> Option<RegionId> {
        let mut work = vec![root];
        let mut seen = HashSet::new();
        let mut storage = HashSet::new();
        let mut deps = Vec::new();
        while let Some(var) = work.pop() {
            storage.extend(var.storage);
            deps.extend(var.refs.iter().chain(&var.stored).copied());
            for name in var
                .children
                .iter()
                .chain(&var.sources)
                .chain(var.field_sources.values().flatten())
            {
                if !seen.insert(name) {
                    continue;
                }
                if let Some(child) = self.lookup_var(name) {
                    if child.regions.iter().any(|&r| self.is_ancestor(frame.id, r)) {
                        work.push(child);
                    }
                }
            }
        }
        deps.into_iter().find(|&dep| {
            dep != frame.id
                && !self.is_ancestor(dep, frame.parent)
                && !storage.iter().any(|&s| self.is_ancestor(s, dep))
        })
    }

    // These are the fields stored in the allocation itself. Even a product
    // of scalars is a handle when it appears as a field or slice element.
    fn escape_fields(&self, ty: &Ty) -> Vec<Ty> {
        match self.resolved(ty) {
            Ty::Array(_, item) | Ty::Growable(item) | Ty::Slice(item) | Ty::Option(item) => {
                vec![*item]
            }
            Ty::Result(ok, err) => vec![*ok, *err],
            Ty::Named(name, args) => {
                let Some(def) = self.types.get(&name) else {
                    return vec![];
                };
                let subst = subst_for(&def.params, &args);
                match &def.shape {
                    TypeShape::Product(fields) => fields
                        .iter()
                        .map(|(_, ty)| substitute(ty, &subst))
                        .collect(),
                    TypeShape::Union(variants) => variants
                        .iter()
                        .filter_map(|(_, ty)| ty.as_ref().map(|ty| substitute(ty, &subst)))
                        .collect(),
                    _ => vec![],
                }
            }
            _ => vec![],
        }
    }

    fn traceable(&self, ty: &Ty, seen: &mut Vec<Ty>) -> bool {
        let ty = self.resolved(ty);
        if self.table_types(&ty).is_some() || self.callable(&ty).is_some() {
            return false;
        }
        if seen.contains(&ty) {
            return true;
        }
        seen.push(ty.clone());
        self.escape_fields(&ty)
            .iter()
            .all(|field| self.traceable(field, seen))
    }

    pub(super) fn escape_expr(&mut self, form: &str, args: &[Expr], span: Span) -> Ty {
        if !self.check_arity(form, args, 1, span) {
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let deep = form == "escape/deep";
        if deep && self.report {
            if let Some(name) = &self.current_fn {
                self.deep_escapes.push((name.clone(), span));
            }
        }
        let Some(frame) = self.subregions.last().cloned() else {
            self.error(span, format!("`{form}` is only legal inside a subregion"));
            return self.expr(&args[0], &Ty::Unknown);
        };
        if frame.escape_block.is_some() {
            self.error(span, "a subregion can escape only once");
            return self.expr(&args[0], &Ty::Unknown);
        }
        if self.current_region() != frame.id {
            self.error(
                span,
                format!("`{form}` is only legal directly inside a subregion"),
            );
            return self.expr(&args[0], &Ty::Unknown);
        }

        let arg = &args[0];
        let ty = self.expr(arg, &Ty::Unknown);
        if deep && !self.traceable(&ty, &mut Vec::new()) {
            self.error(
                span,
                "escape/deep does not support closures, function handles or tables",
            );
        } else if !matches!(ty, Ty::Unknown | Ty::Void) && !self.has_handle(&ty) {
            self.error(
                span,
                format!("`{form}` needs a handle-bearing or owning value, found {ty}"),
            );
        } else if !deep
            && self
                .escape_fields(&ty)
                .iter()
                .any(|field| !self.is_inline_scalar_ty(field))
        {
            self.error(span, "value is not flat. use escape/deep");
        }
        let mut result = Vec::new();
        if let ExprKind::Name(name) = &arg.kind {
            if let Some(var) = self.lookup_var(name).cloned() {
                for &region in &var.regions {
                    if region == frame.id {
                        Self::push_region(&mut result, frame.parent);
                    } else if self.is_ancestor(frame.id, region) {
                        if self.regions[region].kind == RegionKind::Block {
                            self.error(arg.span, "cannot escape stack storage; use `new` to allocate in the subregion");
                        } else {
                            self.error(
                                arg.span,
                                "escape source does not outlive its temporary owner",
                            );
                        }
                    } else {
                        Self::push_region(&mut result, region);
                    }
                }
                if deep && var.regions.contains(&frame.id) {
                    if let Some(dep) = self.short_escape_child(&var, &frame) {
                        self.error(
                            arg.span,
                            format!(
                                "child in region `{}` does not outlive escape destination",
                                self.region_label(dep)
                            ),
                        );
                    }
                }
                if var.consume {
                    if let Some(source) = self.var_mut(name) {
                        source.alive = false;
                        source.dead = true;
                    }
                } else if !var.regions.contains(&frame.id) {
                    self.mark_aliased(arg, &ty);
                }
            } else {
                Self::push_regions(&mut result, &self.last_regions);
            }
        } else {
            self.error(arg.span, format!("`{form}` needs a local binding"));
        }
        // The entire checkpoint ends together. Aliases within the graph are
        // safe, but bindings from the retracted scope cannot be used again.
        let retired: HashSet<_> = (frame.id..self.regions.len())
            .filter(|&region| {
                self.regions[region].kind != RegionKind::Block && self.is_ancestor(frame.id, region)
            })
            .collect();
        for scope in &mut self.scopes {
            for var in scope.values_mut() {
                if var.alive
                    && var
                        .regions
                        .iter()
                        .chain(&var.places)
                        .chain(&var.stored)
                        .any(|r| retired.contains(r))
                {
                    var.alive = false;
                    var.dead = true;
                    var.invalidated = true;
                }
            }
        }
        self.subregions.last_mut().unwrap().escape_block = Some(self.current_lifetime());
        self.region_stack.pop();
        self.region_names.retain(|(_, id)| *id != frame.id);
        self.set_last_regions(&result);
        ty
    }

    pub(super) fn warn_recursive_escapes(&mut self) {
        for (name, span) in &self.deep_escapes {
            let mut work = vec![name];
            let mut seen = HashSet::new();
            while let Some(caller) = work.pop() {
                if !seen.insert(caller) {
                    continue;
                }
                let Some(callees) = self.call_graph.get(caller) else {
                    continue;
                };
                if callees.contains(name) {
                    self.checked.warnings.push(Error::new("escape/deep in recursion revisits values at every level. Consider a wrapper region and one clone at the end.", *span));
                    break;
                }
                work.extend(callees);
            }
        }
    }
}
