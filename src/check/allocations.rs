use super::*;

impl<'a> Checker<'a> {
    pub(super) fn boxes_option(&self, expected: &Ty, actual: &Ty) -> bool {
        matches!(self.resolved(expected), Ty::Option(_))
            && !matches!(self.resolved(actual), Ty::Option(_))
            && !self.is_unboxed_option(expected)
    }

    // A subregion freezes its dynamic parent, not every lexical ancestor.
    // The caller's arena may coincide with main or a required named region.
    fn check_allocation(&mut self, regions: &[RegionId], action: &str, span: Span) {
        if self.subregions.iter().any(|frame| {
            // An escape in one branch leaves the checkpoint open on other paths.
            let escaped = frame
                .escape_block
                .is_some_and(|block| self.is_ancestor(block, self.current_lifetime()));
            !escaped
                && regions.iter().any(|&dest| {
                    dest == frame.parent
                        || matches!(
                            (self.regions[frame.parent].kind, self.regions[dest].kind),
                            (RegionKind::Caller, RegionKind::Root | RegionKind::Required)
                                | (RegionKind::Root | RegionKind::Required, RegionKind::Caller)
                        )
                })
        }) {
            self.error(
                span,
                format!("{action} into parent region is unsound. use escape"),
            );
        }
    }

    pub(super) fn arena_allocation(&mut self, dest: RegionId, action: &str, span: Span) {
        self.check_allocation(&[dest], action, span);
        let origin = match dest {
            MAIN_REGION => Origin::Main,
            CALL_REGION => Origin::Local,
            _ if self.regions[dest].kind == RegionKind::Storage => {
                let Some(&Some(index)) = self.summary_using.last() else {
                    return;
                };
                Origin::Storage(index)
            }
            _ => {
                if let Some(name) = self.required_region_name(dest) {
                    if let Some(summary) = &mut self.current_summary {
                        summary.allocates_named.insert(name);
                    }
                }
                return;
            }
        };
        if let Some(frame) = self.closure_frames.last_mut() {
            frame.effects.summary.allocates.insert(origin);
        } else if let Some(summary) = &mut self.current_summary {
            summary.allocates.insert(origin);
        }
    }

    // Only effects visible outside this function belong in its summary.
    // A local value can live on the stack or in a private region.
    fn value_allocation(
        &mut self,
        regions: &[RegionId],
        origins: BTreeSet<Origin>,
        action: &str,
        span: Span,
    ) {
        self.check_allocation(regions, action, span);
        if let Some(summary) = &mut self.current_summary {
            summary.allocates.extend(
                origins
                    .into_iter()
                    .filter(|origin| *origin != Origin::Local || regions.contains(&CALL_REGION)),
            );
        }
    }

    // bamm_handle_region selects the owner's storage for a store. For
    // append, the destination is the existing slice's backing instead.
    pub(super) fn store_allocation(&mut self, base: &Expr, action: &str, span: Span) {
        let mut origins = self.summary_origins_of(base, None).all();
        let mut regions = self.possible_places_at(base);
        let root = lvalue_root(base).and_then(|name| self.lookup_var(&name));
        if let Some(var) = root {
            let places = match &base.kind {
                ExprKind::Field { target, name } if matches!(target.kind, ExprKind::Name(_)) => {
                    var.field_places.get(name)
                }
                ExprKind::Index { target, .. } if matches!(target.kind, ExprKind::Name(_)) => {
                    Some(&var.elem_places)
                }
                _ => None,
            };
            if let Some(places) = places.filter(|p| !p.is_empty()) {
                regions = places.clone();
            } else if self.owns(&var.ty) {
                regions = var.storage.into_iter().collect();
                if matches!(base.kind, ExprKind::Name(_)) {
                    origins = origins.into_iter().map(Self::storage_origin).collect();
                }
            }
        }
        self.note_callback_target(base, &regions);
        self.value_allocation(&regions, origins, action, span);
    }

    fn lookup_owner(&self, arg: &Expr) -> Option<&Var> {
        let ExprKind::Name(name) = &arg.kind else {
            return None;
        };
        self.lookup_var(name).filter(|v| self.owns(&v.ty))
    }

    pub(super) fn apply_allocations(&mut self, summary: &Summary, args: &[Expr], span: Span) {
        for name in &summary.allocates_named {
            if let Some(region) = self.active_region_id(name) {
                self.arena_allocation(region, "allocating", span);
            }
        }
        for &origin in &summary.allocates {
            let index = match origin {
                Origin::Main => {
                    self.arena_allocation(MAIN_REGION, "allocating", span);
                    continue;
                }
                Origin::Local => {
                    self.arena_allocation(self.current_region(), "allocating", span);
                    continue;
                }
                Origin::Param(i) | Origin::Inside(i) | Origin::Storage(i) => i,
            };
            let Some(arg) = args.get(index) else { continue };
            let mut origins = self.summary_origins_of(arg, None).all();
            let mut regions = self.argument_own_regions(arg);
            if let Some(info) = self.value_regions.get(&arg.span) {
                Self::push_regions(&mut regions, &info.places);
            }
            match origin {
                Origin::Inside(_) => {
                    // A default-initialized field lives with the argument even
                    // when some other field has explicit backing elsewhere.
                    origins = self.load_origins(origins);
                    if let Some(owner) = self.lookup_owner(arg) {
                        // Default fields of an owner live in its storage. Explicit
                        // fields can reference a backing supplied by the caller.
                        regions = owner.storage.into_iter().collect();
                        for places in owner.field_places.values() {
                            Self::push_regions(&mut regions, places);
                        }
                    } else {
                        Self::push_regions(&mut regions, &self.loaded_out_metadata(arg).0);
                    }
                }
                Origin::Storage(_) => {
                    origins = origins.into_iter().map(Self::storage_origin).collect();
                    regions = self.arg_storage_region(arg).into_iter().collect();
                }
                _ => {}
            }
            self.note_callback_target(arg, &regions);
            self.value_allocation(&regions, origins, "allocating", span);
        }
    }
}

impl<'a> Checker<'a> {
    fn note_callback_target(&mut self, target: &Expr, regions: &[RegionId]) {
        if self.closure_frames.is_empty() {
            return;
        }
        let Some(name) = lvalue_root(target) else {
            return;
        };
        let Some((scope, _)) = self.lookup_var_at(&name) else {
            return;
        };
        for frame in &mut self.closure_frames {
            if scope < frame.base {
                frame.effects.captures.extend(regions);
            } else if scope == frame.base {
                if let Some(i) = frame.params.iter().position(|p| *p == name) {
                    let origin = if matches!(target.kind, ExprKind::Name(_)) {
                        Origin::Param(i)
                    } else {
                        Origin::Inside(i)
                    };
                    frame.effects.summary.allocates.insert(origin);
                }
            }
        }
    }

    pub(super) fn callback_effects(&self, expr: &Expr) -> Option<CallbackEffects> {
        match &expr.kind {
            ExprKind::Fn { .. } => self.callbacks.get(&expr.span).cloned(),
            ExprKind::Name(name) => {
                if let Some(var) = self.lookup_var(name) {
                    return self.callbacks.get(&var.decl_span?).cloned();
                }
                let sig = self.values.get(name)?.sig.as_ref()?;
                Some(CallbackEffects {
                    summary: sig.summary.clone(),
                    ..Default::default()
                })
            }
            _ => None,
        }
    }

    pub(super) fn indirect_allocations(
        &mut self,
        callee: &Expr,
        params: &[Ty],
        ret: &Ty,
        args: &[Expr],
        span: Span,
        mapped: bool,
    ) {
        let effects = self.callback_effects(callee).unwrap_or_else(|| {
            // A typed function parameter can refer to any matching function.
            let ty = Ty::Fn(params.to_vec(), Box::new(ret.clone()));
            let mut possible = CallbackEffects::default();
            for def in self.values.values() {
                if def.ty == ty {
                    if let Some(sig) = &def.sig {
                        possible.summary.union(&sig.summary);
                    }
                }
            }
            possible
        });
        let regions: Vec<_> = effects.captures.into_iter().collect();
        self.check_allocation(&regions, "allocating", span);
        let mut summary = effects.summary;
        if mapped {
            // map invokes the callback on an element loaded from the slice.
            summary.allocates = summary
                .allocates
                .into_iter()
                .map(|origin| match origin {
                    Origin::Param(i) | Origin::Storage(i) => Origin::Inside(i),
                    other => other,
                })
                .collect();
        }
        self.apply_allocations(&summary, args, span);
    }
}
