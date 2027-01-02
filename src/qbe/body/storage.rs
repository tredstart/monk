use super::super::*;
use super::FnBuilder;

// Each function returning a handle or view receives room for the fresh
// objects in its result. Forwarded handles keep their identity. Compile-time
// offsets give siblings distinct slots, even when they have the same type.
const ENTRY_SIZE: u64 = 88;

#[derive(Clone)]
enum Destination {
    Arena(String),
    // Resolve only when an expression actually needs fresh backing.
    OfHandle(String),
}

#[derive(Default)]
pub(super) struct Storage {
    pub globals: bool,
    pub scope: Option<String>,
    dest: Option<Destination>,
    pub returning: bool,
    pub results: HashSet<Span>,
    pub bytes: Size,
    pub outer_scopes: Vec<String>,
    // Flatten indices of nested fixed-array initialization loops.
    pub elements: Option<(u64, String)>,
}

impl Storage {
    // Follow the result back through local bindings too. The checker has
    // already rejected non-copyable references to the callee's frame.
    pub fn mark_results(&mut self, body: &Block) {
        let mut names = HashSet::new();
        self.block(body, &mut names);
    }

    fn block(&mut self, body: &Block, names: &mut HashSet<String>) {
        for (i, stmt) in body.stmts.iter().enumerate().rev() {
            match &stmt.kind {
                StmtKind::Expr(e) if i + 1 == body.stmts.len() => self.mark(e, names),
                StmtKind::Let { value, .. } | StmtKind::Expr(value) if matches!(&value.kind, ExprKind::Or { fallback, .. } if matches!(fallback.kind, ExprKind::Fail)) => {
                    self.mark(value, names)
                }
                StmtKind::Let { name, value, .. } if names.contains(name) => {
                    self.mark(value, names)
                }
                StmtKind::Assign { target, value } => {
                    let mut base = target;
                    while let ExprKind::Field { target, .. } | ExprKind::Index { target, .. } =
                        &base.kind
                    {
                        base = target;
                    }
                    if matches!(&base.kind, ExprKind::Name(n) if names.contains(n)) {
                        self.mark(value, names);
                    }
                }
                _ => {}
            }
        }
    }

    fn mark(&mut self, expr: &Expr, names: &mut HashSet<String>) {
        self.results.insert(expr.span);
        match &expr.kind {
            ExprKind::Name(n) => {
                names.insert(n.clone());
            }
            ExprKind::Call { callee, args } => {
                // Both escapes can forward an older binding unchanged. Mark
                // its initializer so returned literals get caller backing.
                if matches!(&callee.kind, ExprKind::Name(n) if matches!(n.as_str(),
                    "new" | "copy" | "clone" | "transmute" | "transmute/deep" | "format" | "map"))
                {
                    return;
                }
                for e in args {
                    self.mark(e, names);
                }
            }
            ExprKind::Variant { payload, .. } | ExprKind::List(payload) => {
                for e in payload {
                    self.mark(e, names);
                }
            }
            ExprKind::If {
                branches,
                otherwise,
            } => {
                for b in branches {
                    self.block(&b.body, names);
                }
                if let Some(b) = otherwise {
                    self.block(b, names);
                }
            }
            ExprKind::Match { value, arms } => {
                self.mark(value, names);
                for a in arms {
                    self.block(&a.body, names);
                }
            }
            ExprKind::Field { target, .. }
            | ExprKind::Slice { target, .. }
            | ExprKind::Index { target, .. } => self.mark(target, names),
            ExprKind::Using { body, .. } | ExprKind::Subregion { body, .. } => {
                self.block(body, names)
            }
            ExprKind::Or { value, fallback } => {
                self.mark(value, names);
                self.mark(fallback, names);
            }
            _ => {}
        }
    }
}

impl FnBuilder<'_, '_> {
    pub(super) fn scope_slot(&mut self) -> String {
        if let Some(scope) = &self.storage.scope {
            return scope.clone();
        }
        // The cleanup-list head is internal scope bookkeeping, not a value
        // slot; it must stay readable until bamm_scope_end has consumed it.
        let slot = self.b.alloc_slot(8);
        self.b
            .allocs
            .push(Line::Text(format!("  storel 0, {slot}")));
        self.storage.scope = Some(slot.clone());
        slot
    }

    fn storage_slot(&mut self, bytes: Size) -> (String, String, String) {
        if self.storage.globals {
            let name = format!("$monk_static_{}", self.md.outputs.len());
            self.md.outputs.push(Output::Static(name.clone(), bytes));
            return (name, "0".into(), "0".into());
        }
        let dest = match self.storage.dest.clone() {
            Some(Destination::Arena(id)) => Some(id),
            Some(Destination::OfHandle(handle)) => {
                let arg = self.handle_arg(&handle);
                let dest = self.b.temp();
                self.b.lines.push(Line::Region(dest.clone(), arg, bytes));
                Some(dest)
            }
            None => None,
        };
        if self.storage.returning {
            let offset = self.storage.bytes;
            self.storage.bytes = self.md.frames.sum(offset, bytes);
            let ptr = match offset {
                Size::Fixed(n) => self.temp_ptr_offset("%backing", n),
                Size::Node(_) => {
                    let ptr = self.b.temp();
                    self.b.lines.push(Line::Offset(ptr.clone(), offset));
                    ptr
                }
            };
            (
                ptr,
                "%caller_scope".into(),
                dest.unwrap_or_else(|| "%caller_dest".into()),
            )
        } else {
            (
                self.reserve_slot(bytes),
                self.scope_slot(),
                dest.unwrap_or_else(|| "0".into()),
            )
        }
    }

    pub(super) fn stack_handle(&mut self, size: u64, align: u64) -> Result<String, String> {
        self.fresh_handle(size, align, false)
    }

    pub(super) fn fresh_handle(
        &mut self,
        size: u64,
        align: u64,
        owning: bool,
    ) -> Result<String, String> {
        if let Some(Destination::Arena(dest)) = &self.storage.dest {
            let alloc = if owning {
                "$bamm_alloc_owner_in"
            } else {
                "$bamm_alloc_in"
            };
            return Ok(self.call_handle(
                alloc,
                &[
                    format!("l {dest}"),
                    format!("l {size}"),
                    format!("l {align}"),
                ],
            ));
        }
        let extent = size
            .max(1)
            .checked_add(ENTRY_SIZE)
            .filter(|n| *n <= i32::MAX as u64)
            .ok_or("stack value too large")?;
        let stride = align_up(extent, 8);
        let count = self
            .storage
            .elements
            .as_ref()
            .map_or(1, |(count, _)| *count);
        let bytes = stride
            .checked_mul(count)
            .filter(|&n| n <= i32::MAX as u64)
            .ok_or("array backing size overflow")?;
        let (base_slot, scope, dest) = self.storage_slot(Size::Fixed(bytes.max(8)));
        let mut slot = base_slot.clone();
        if let Some((_, index)) = &self.storage.elements {
            let offset = self.b.temp();
            self.b.emit(format!("{offset} =l mul {index}, {stride}"));
            let element = self.b.temp();
            self.b.emit(format!("{element} =l add {slot}, {offset}"));
            slot = element;
        }
        let handle = self.call_handle(
            "$bamm_local_init",
            &[
                format!("l {slot}"),
                format!("l {size}"),
                format!("l {align}"),
                format!("l {dest}"),
                format!("l {scope}"),
                format!("w {}", owning as u8),
            ],
        );
        if dest == "0" && base_slot.starts_with("%s") {
            self.link_dep(&handle, &base_slot);
        }
        Ok(handle)
    }

    pub(super) fn result_args(
        &mut self,
        args: &mut Vec<String>,
        ty: &Ty,
        symbol: Option<&str>,
    ) -> Result<Option<String>, String> {
        if !self.md.needs_backing(ty) {
            return Ok(None);
        }
        let key = symbol.map(str::to_owned).unwrap_or_else(|| type_key(ty));
        let size = self.md.frames.call(key);
        let (slot, scope, dest) = self.storage_slot(size);
        let link = (dest == "0" && slot.starts_with("%s")).then(|| slot.clone());
        args.extend([
            format!("l {slot}"),
            format!("l {scope}"),
            format!("l {dest}"),
        ]);
        Ok(link)
    }

    pub(super) fn lower_in_arena(
        &mut self,
        expr: &Expr,
        ty: &Ty,
        id: String,
    ) -> Result<Val, String> {
        self.lower_in_dest(expr, ty, Destination::Arena(id))
    }

    fn lower_in_dest(&mut self, expr: &Expr, ty: &Ty, dest: Destination) -> Result<Val, String> {
        let saved = self.storage.dest.replace(dest);
        let value = self.lower_typed(expr, Some(ty));
        self.storage.dest = saved;
        value
    }

    pub(super) fn lower_store_value(
        &mut self,
        expr: &Expr,
        ty: &Ty,
        handle: &str,
    ) -> Result<Val, String> {
        if !self.md.needs_backing(ty) {
            return self.lower_typed(expr, Some(ty));
        }
        self.lower_in_dest(expr, ty, Destination::OfHandle(handle.to_owned()))
    }
}
