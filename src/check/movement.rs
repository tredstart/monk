use super::*;

impl<'a> Checker<'a> {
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
        let arg = &args[0];
        let ty = self.expr(arg, &Ty::Unknown);
        let ty = self.resolved(&ty);
        if name != "copy" && matches!(ty, Ty::Array(..)) {
            self.error(
                span,
                format!("`{name}` is not supported for fixed array type {ty}"),
            );
        } else if name == "copy" && self.has_owning(&ty) {
            self.error(
                span,
                format!("`copy` cannot copy owning type {ty}; use `clone`"),
            );
        } else if name != "clone" {
            if let Some(dest) = destination {
                self.check_move_children(name, arg, &ty, dest);
            }
            if name != "copy" {
                self.take_source(arg, name);
            } else if matches!(ty, Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..)) {
                self.mark_aliased(arg, &ty);
            }
        }
        self.set_last_region(destination.unwrap_or_else(|| self.current_region()));
        ty
    }

    pub(super) fn copied_view(&self, expr: &Expr, ty: &Ty) -> bool {
        matches!(
            self.resolved(ty),
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..)
        ) && matches!(&expr.kind, ExprKind::Call { callee, .. }
                if matches!(&callee.kind, ExprKind::Name(n) if n == "copy"))
    }

    pub(super) fn apply_moves(&mut self, summary: &Summary, args: &[Expr], types: &[Option<Ty>]) {
        for (index, destination, deep) in &summary.moves {
            // The callee's private regions are shorter-lived than its arguments.
            // A move into one can still invalidate a caller's live alias.
            let dest = destination
                .as_deref()
                .and_then(|d| self.active_region_id(d))
                .unwrap_or_else(|| self.current_lifetime());
            let (Some(arg), Some(Some(ty))) = (args.get(*index), types.get(*index)) else {
                continue;
            };
            let form = if *deep { "transmute/deep" } else { "transmute" };
            self.check_move_children(form, arg, ty, dest);
        }
    }

    // A header containing only scalar fields is flat even if it is itself
    // accessed through a handle. A product field is always a handle.
    fn has_handle_fields(&self, ty: &Ty) -> bool {
        if self.is_unboxed_option(ty) {
            if let Ty::Option(item) = self.resolved(ty) {
                return self.has_handle_fields(&item);
            }
        }
        self.handle_fields(ty)
            .iter()
            .any(|field| !self.is_inline_scalar_ty(field))
    }

    fn check_move_children(&mut self, form: &str, arg: &Expr, ty: &Ty, dest: RegionId) {
        let deep = form == "transmute/deep";
        let copy = form == "copy";
        let Some(info) = self.value_regions.get(&arg.span).cloned() else {
            return;
        };
        let binding = match &arg.kind {
            ExprKind::Name(name) => self.lookup_var(name).map(|v| (name, v.clone())),
            _ => None,
        };
        let storage = binding.as_ref().and_then(|(_, v)| v.storage);
        let source = &info.owns;
        let descriptor = copy && matches!(ty, Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..));
        if let Some((name, var)) = &binding {
            // The caller knows the actual argument's children and their aliases.
            if var.consume && !copy {
                if let Some(index) = self.current_fn_params.iter().position(|p| p == *name) {
                    let destination = self
                        .required_region_name(dest)
                        .or_else(|| (dest == MAIN_REGION).then(|| "main".to_string()));
                    if let Some(summary) = self.current_summary.as_mut() {
                        summary.moves.insert((index, destination, deep));
                    }
                }
            }
            if deep {
                self.check_graph_aliases(name, var, arg.span);
            }
        }
        if !descriptor && !self.has_handle_fields(ty) {
            return;
        }
        let mut deps = info.stored.clone();
        Self::push_regions(&mut deps, &info.refs);
        // Omitted fields get fresh default entries alongside the header,
        // or inside an owning header's tied storage.
        let implicit = self.product_fields(ty).map_or(deps.is_empty(), |fields| {
            fields.iter().any(|(name, field)| {
                !self.is_inline_scalar_ty(field) && !info.field_places.contains_key(name)
            })
        });
        let consumed = binding.as_ref().is_some_and(|(_, v)| v.consume);
        if descriptor || (implicit && !self.owns(ty) && !consumed) {
            Self::push_regions(&mut deps, source);
        }
        let short = deps.iter().any(|&child| {
            if storage.is_some_and(|s| self.is_ancestor(s, child)) {
                return false;
            }
            source
                .iter()
                .any(|&root| !(deep && child == root) && !self.is_ancestor(child, dest))
        });
        if short {
            let suggestion = match form {
                "transmute" => "transmute/deep",
                _ => "clone",
            };
            let message = format!(
                "`{form}` cannot prove every child outlives destination region; use `{suggestion}`"
            );
            self.error(arg.span, message);
        }
    }

    // Reading an explicitly older field keeps its original lifetime.
    // The loaded handle cannot lead back into the shorter source region.
    fn older_field(&self, value: &Expr) -> bool {
        let ExprKind::Field { target, name } = &value.kind else {
            return false;
        };
        let Some(base) = self.value_regions.get(&target.span) else {
            return false;
        };
        let Some(places) = base.field_places.get(name) else {
            return false;
        };
        !places.is_empty()
            && places.iter().all(|&child| {
                base.owns.iter().all(|&owner| {
                    !self.may_share_arena(child, owner) && self.is_ancestor(child, owner)
                })
            })
    }

    // Keep the names behind constructor arguments so later mutations of a
    // child are visible when checking a move or an escape.
    pub(super) fn graph_children(&self, expr: &Expr) -> Vec<String> {
        let mut children = Vec::new();
        let mut work = vec![expr];
        while let Some(value) = work.pop() {
            if let Some(info) = self.value_regions.get(&value.span) {
                Self::extend_origins(&mut children, &info.sources);
            }
            match &value.kind {
                ExprKind::Call { callee, args } => {
                    let ExprKind::Name(name) = &callee.kind else {
                        continue;
                    };
                    if name == "new" || self.types.contains_key(name) {
                        work.extend(args);
                    } else if matches!(name.as_str(), "copy" | "transmute") {
                        // Shallow results retain the original graph's edges.
                        let Some(arg) = args.first() else { continue };
                        let Some(root) = lvalue_root(arg).and_then(|n| self.lookup_var(&n)) else {
                            continue;
                        };
                        if self.has_handle_fields(&root.ty)
                            || matches!(root.ty, Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..))
                        {
                            Self::extend_origins(&mut children, &root.children);
                            work.push(arg);
                        }
                    } else if let Some(sig) = self.values.get(name).and_then(|v| v.sig.as_ref()) {
                        for &(dest, child) in &sig.summary.stores {
                            if !sig.summary.returns.contains(&dest) {
                                continue;
                            }
                            if let Some(arg) =
                                Self::summary_param_index(child).and_then(|i| args.get(i))
                            {
                                work.push(arg);
                            }
                        }
                    }
                }
                ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Slice { .. } => {
                    if self.older_field(value) {
                        continue;
                    }
                    if self.value_regions.contains_key(&value.span) {
                        if let Some(name) = lvalue_root(value) {
                            Self::push_origin(&mut children, &name);
                        }
                    }
                }
                ExprKind::Fn { .. } => {
                    if let Some(effects) = self.callbacks.get(&value.span) {
                        Self::extend_origins(&mut children, &effects.borrowed);
                    }
                }
                ExprKind::If {
                    branches,
                    otherwise,
                } => {
                    work.extend(
                        branches
                            .iter()
                            .filter_map(|b| Self::block_result_expr(&b.body)),
                    );
                    work.extend(otherwise.as_ref().and_then(Self::block_result_expr));
                }
                ExprKind::Match { arms, .. } => {
                    work.extend(arms.iter().filter_map(|a| Self::block_result_expr(&a.body)));
                }
                ExprKind::Using { body, .. } | ExprKind::Subregion { body, .. } => {
                    work.extend(Self::block_result_expr(body));
                }
                ExprKind::Or { value, fallback } => {
                    work.push(value);
                    work.push(fallback);
                }
                ExprKind::List(values) => work.extend(values),
                ExprKind::NamedFields(fields) => work.extend(fields.iter().map(|(_, v)| v)),
                ExprKind::Variant { payload, .. } => work.extend(payload),
                _ => {}
            }
        }
        children
    }

    fn check_graph_aliases(&mut self, name: &str, root: &Var, span: Span) {
        let moves = |region: &RegionId| {
            root.regions
                .iter()
                .any(|&r| self.may_share_arena(r, *region))
                || root.storage.is_some_and(|s| self.is_ancestor(s, *region))
        };
        // A live name for a child is itself an incoming edge. A reference
        // from the root back to itself is internal and will be rewritten.
        for (other, var) in self.scopes.iter().flat_map(|scope| scope.iter()) {
            if !var.alive || other == name {
                continue;
            }
            let incoming = var.children.iter().chain(&var.sources).any(|s| {
                s == name
                    || (root.children.contains(s)
                        && self
                            .lookup_var(s)
                            .is_some_and(|shared| shared.regions.iter().any(moves)))
            });
            let outgoing = root
                .children
                .iter()
                .chain(&root.sources)
                .any(|s| s == other);
            if (outgoing && var.regions.iter().any(moves)) || incoming {
                self.error(span, format!(
                    "`transmute/deep` cannot move an aliased graph; `{other}` may refer into `{name}`"
                ));
                return;
            }
        }
    }
}
