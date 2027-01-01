use super::*;

impl<'a> Checker<'a> {
    pub(super) fn check_destination(&mut self, dest: &Expr) -> Option<RegionId> {
        let ExprKind::Name(region) = &dest.kind else {
            self.error(dest.span, "destination must be a region name");
            return None;
        };
        if let Some(id) = self.active_region_id(region) {
            return Some(id);
        }
        if self.declared_regions.contains(region) {
            self.error(dest.span, format!("region `{region}` is not in scope here"));
        } else {
            self.error(dest.span, format!("unknown region `{region}`"));
        }
        None
    }

    pub(super) fn handle_storage_ty(&self, ty: &Ty) -> bool {
        match self.resolved(ty) {
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) | Ty::Option(_) | Ty::Result(..) => {
                true
            }
            Ty::Named(name, _) => self.types.get(&name).map_or(false, |def| {
                def.owning || matches!(def.shape, TypeShape::Product(_) | TypeShape::Union(_))
            }),
            _ => false,
        }
    }

    pub(super) fn needs_deep_move(&self, ty: &Ty) -> bool {
        let ty = self.resolved(ty);
        match &ty {
            Ty::Slice(item) | Ty::Growable(item) | Ty::Array(_, item) | Ty::Option(item) => {
                self.handle_storage_ty(item)
            }
            Ty::Result(ok, err) => {
                self.handle_storage_ty(ok) || self.handle_storage_ty(err)
            }
            Ty::Named(name, args) => {
                let Some(def) = self.types.get(name) else {
                    return false;
                };
                let subst = subst_for(&def.params, args);
                match &def.shape {
                    TypeShape::Product(fields) => fields.iter().any(|(_, field)| {
                        self.handle_storage_ty(&substitute(field, &subst))
                    }),
                    TypeShape::Union(variants) => variants.iter().any(|(_, payload)| {
                        payload.as_ref().map_or(false, |payload| {
                            self.handle_storage_ty(&substitute(payload, &subst))
                        })
                    }),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    pub(super) fn take_source(&mut self, expr: &Expr, form: &str) -> Ty {
        let ExprKind::Name(name) = &expr.kind else {
            self.error(expr.span, format!("`{form}` needs a local binding"));
            return self.expr(expr, &Ty::Unknown);
        };
        let Some((scope_index, var)) = self
            .lookup_var_at(name)
            .map(|(index, var)| (index, var.clone()))
        else {
            if self.values.contains_key(name) {
                self.error(
                    expr.span,
                    format!("`{form}` needs a local binding; `{name}` is not one"),
                );
            } else {
                self.error(expr.span, format!("unknown binding `{name}`"));
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        if self.report {
            let ty = self.resolved(&var.ty);
            self.typed_exprs.insert(expr.span, ty);
        }
        self.note_capture(scope_index, name);
        if !var.alive {
            self.error(expr.span, Self::moved_message(name, &var));
            self.set_last_regions(&var.regions);
            return var.ty;
        }
        if self.outside_loop(scope_index) {
            self.error(
                expr.span,
                format!("`{form}` cannot move `{name}` inside a loop; it is declared outside the loop"),
            );
        }
        if !var.consume && !var.creator {
            self.error(
                expr.span,
                format!("`{form}` needs creator rights; `{name}` is not uniquely owned"),
            );
        } else if !var.unique {
            if var.self_ref {
                self.error(
                    expr.span,
                    format!(
                        "`{form}` needs a unique handle; `{name}` is aliased by a self-referential cycle"
                    ),
                );
            } else {
                self.error(
                    expr.span,
                    format!("`{form}` needs a unique handle; `{name}` is aliased"),
                );
            }
        }
        if let Some(var) = self.var_mut(name) {
            var.alive = false;
            var.dead = true;
        }
        self.set_last_regions(&var.regions);
        var.ty
    }

    pub(super) fn var_points_into_storage(&self, var: &Var, storage: RegionId) -> bool {
        var.regions
            .iter()
            .any(|region| self.is_ancestor(storage, *region))
            || var
                .places
                .iter()
                .chain(var.elem_places.iter())
                .any(|region| self.is_ancestor(storage, *region))
    }

    pub(super) fn var_stores_into_storage(&self, var: &Var, storage: RegionId) -> bool {
        var.refs
            .iter()
            .chain(var.stored.iter())
            .any(|region| self.is_ancestor(storage, *region))
            || var
                .field_places
                .values()
                .flatten()
                .any(|region| self.is_ancestor(storage, *region))
            || var
                .storage
                .map_or(false, |nested| nested != storage && self.is_ancestor(storage, nested))
    }

    pub(super) fn invalidate_storage(
        &mut self,
        storage: RegionId,
        owner: Option<&str>,
        span: Span,
        reject_escaped: bool,
    ) {
        let mut direct = Vec::new();
        let mut escaped = Vec::new();
        for (scope_index, scope) in self.scopes.iter().enumerate() {
            for (name, var) in scope {
                if owner == Some(name.as_str()) {
                    continue;
                }
                if self.var_points_into_storage(var, storage) {
                    direct.push((scope_index, name.clone()));
                } else if self.var_stores_into_storage(var, storage) {
                    if reject_escaped {
                        escaped.push(name.clone());
                    } else {
                        direct.push((scope_index, name.clone()));
                    }
                }
            }
        }
        if let Some(owner) = owner {
            if let Some(escaped) = escaped.first() {
                self.error(
                    span,
                    format!(
                        "cannot invalidate `{owner}` while a handle into its storage is stored in `{escaped}`"
                    ),
                );
                return;
            }
        }
        for (scope_index, name) in direct {
            if let Some(var) = self
                .scopes
                .get_mut(scope_index)
                .and_then(|scope| scope.get_mut(&name))
            {
                var.alive = false;
                var.dead = true;
                var.invalidated = true;
            }
        }
    }

    pub(super) fn invalidate_source(&mut self, expr: &Expr) -> Ty {
        if matches!(expr.kind, ExprKind::Field { .. } | ExprKind::Index { .. }) {
            if let Some(root) = lvalue_root(expr) {
                if let Some(var) = self.lookup_var(&root).cloned() {
                    if !var.alive {
                        self.error(expr.span, Self::moved_message(&root, &var));
                        self.set_last_regions(&var.regions);
                        return Ty::Unknown;
                    }
                    if !var.consume && !var.creator {
                        self.error(
                            expr.span,
                            format!(
                                "`invalidate` needs creator rights; `{root}` is not uniquely owned"
                            ),
                        );
                    }
                    let (ty, _) = self.lvalue(expr);
                    self.set_last_regions(&var.regions);
                    return self.resolved(&ty);
                } else if self.values.contains_key(&root) {
                    self.error(
                        expr.span,
                        format!("`invalidate` needs a local binding; `{root}` is not one"),
                    );
                    self.set_last_region(self.current_region());
                    return Ty::Unknown;
                }
            }
            return self.expr(expr, &Ty::Unknown);
        }
        self.take_source(expr, "invalidate")
    }

    pub(super) fn invalidate_expr(&mut self, args: &[Expr], span: Span) -> Ty {
        if !self.check_arity("invalidate", args, 1, span) {
            self.set_last_region(self.current_region());
            return Ty::Void;
        }
        if let Some(ty) = self.top_level_array_ty(&args[0]) {
            self.error(
                span,
                format!("`invalidate` is not supported for fixed array type {ty}"),
            );
            self.set_last_region(self.current_region());
            return Ty::Void;
        }
        let before = self.errors.len();
        let owner = match &args[0].kind {
            ExprKind::Name(name) => self
                .lookup_var(name)
                .and_then(|var| var.storage.map(|storage| (name.clone(), storage))),
            _ => None,
        };
        let ty = self.invalidate_source(&args[0]);
        let origins = self.summary_origins_of(&args[0], None).all();
        self.record_summary_invalidate(&origins);
        if self.errors.len() == before {
            if let Some((name, storage)) = owner {
                self.invalidate_storage(storage, Some(&name), span, true);
            }
        }
        if !matches!(ty, Ty::Unknown | Ty::Void) && !self.owns(&ty) && !self.has_handle(&ty) {
            self.error(
                span,
                format!("`invalidate` needs a handle-bearing value, found {ty}"),
            );
        }
        self.set_last_region(self.current_region());
        Ty::Void
    }

    pub(super) fn escape_expr(&mut self, args: &[Expr], span: Span) -> Ty {
        if !self.check_arity("escape", args, 1, span) {
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let Some(frame_index) = self.subregions.iter().rposition(|frame| !frame.escaped) else {
            if self.subregions.iter().any(|frame| frame.escaped) {
                self.error(span, "a subregion can escape only once");
            } else {
                self.error(span, "`escape` is only legal inside a subregion");
            }
            let ty = self.expr(&args[0], &Ty::Unknown);
            self.set_last_region(self.current_region());
            return ty;
        };
        let frame = self.subregions[frame_index].clone();
        if self.current_region() != frame.id {
            self.error(span, "`escape` is only legal directly inside a subregion");
            let ty = self.expr(&args[0], &Ty::Unknown);
            self.set_last_region(self.current_region());
            return ty;
        }
        if let Some(ty) = self.top_level_array_ty(&args[0]) {
            self.error(
                span,
                format!("`escape` is not supported for fixed array type {ty}"),
            );
            self.set_last_region(self.current_region());
            return ty;
        }
        let source = match &args[0].kind {
            ExprKind::Name(name) => self.lookup_var(name).cloned(),
            _ => None,
        };
        let ty = self.take_source(&args[0], "escape");
        if !matches!(ty, Ty::Unknown | Ty::Void) && !self.has_handle(&ty) {
            self.error(
                span,
                format!("`escape` needs a handle-bearing or owning value, found {ty}"),
            );
        } else if let Some(var) = source {
            if var.alive
                && var.regions.iter().any(|region| {
                    *region != frame.id && !self.is_ancestor(frame.id, *region)
                })
            {
                self.error(
                    args[0].span,
                    "cannot escape a value that was not created in this subregion",
                );
            } else if var.refs.iter().any(|ref_region| {
                self.is_ancestor(frame.id, *ref_region)
                    && !var
                        .storage
                        .map_or(false, |storage| self.is_ancestor(storage, *ref_region))
            }) {
                let label = self.region_label(frame.id);
                self.error(
                    args[0].span,
                    format!("cannot escape a value with handles into subregion `{label}`"),
                );
            } else if var.regions.iter().any(|id| self.regions[*id].kind == RegionKind::Block) {
                self.error(
                    args[0].span,
                    "cannot escape stack storage; use `new` to allocate in the subregion",
                );
            }
        }
        // A checkpoint retracts arena entries only. Independent stack
        // values in the enclosing lexical block are still valid.
        for scope in &mut self.scopes {
            for var in scope.values_mut() {
                if var.alive && (var.places.contains(&frame.id) || var.stored.contains(&frame.id)) {
                    var.alive = false;
                    var.dead = true;
                    var.invalidated = true;
                }
            }
        }
        self.subregions[frame_index].escaped = true;
        if let Some(position) = self.region_stack.iter().rposition(|id| *id == frame.id) {
            self.region_stack.remove(position);
        }
        self.region_names.retain(|(_, id)| *id != frame.id);
        self.set_last_region(frame.parent);
        ty
    }
}
