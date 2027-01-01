use super::*;

impl<'a> Checker<'a> {
    pub(super) fn region_value_ty(&self, ty: &Ty) -> bool {
        match self.resolved(ty) {
            Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) | Ty::Option(_) | Ty::Result(..) => {
                true
            }
            Ty::Named(name, _) => matches!(
                self.types.get(&name).map(|def| &def.shape),
                Some(TypeShape::Product(_) | TypeShape::Union(_) | TypeShape::Enum(_))
            ),
            _ => false,
        }
    }

    pub(super) fn is_inline_scalar_ty(&self, ty: &Ty) -> bool {
        matches!(
            self.resolved(ty),
            Ty::Void | Ty::Bool | Ty::Int(_) | Ty::IntLit | Ty::Float(_)
        )
    }

    pub(super) fn is_unboxed_option(&self, ty: &Ty) -> bool {
        let resolved = self.resolved(ty);
        let Ty::Option(item) = resolved else {
            return false;
        };
        match self.resolved(&item) {
            Ty::Result(..) => true,
            Ty::Named(name, _) => matches!(
                self.types.get(&name).map(|def| &def.shape),
                Some(TypeShape::Product(_) | TypeShape::Union(_) | TypeShape::Enum(_))
            ),
            _ => false,
        }
    }

    pub(super) fn push_region(out: &mut Vec<RegionId>, region: RegionId) {
        if !out.contains(&region) {
            out.push(region);
        }
    }

    pub(super) fn push_regions(out: &mut Vec<RegionId>, regions: &[RegionId]) {
        for region in regions {
            Self::push_region(out, *region);
        }
    }

    pub(super) fn set_last_region(&mut self, region: RegionId) {
        self.last_regions.clear();
        self.last_regions.push(region);
    }

    pub(super) fn set_last_regions(&mut self, regions: &[RegionId]) {
        self.last_regions.clear();
        Self::push_regions(&mut self.last_regions, regions);
    }

    pub(super) fn push_origin(out: &mut Vec<String>, origin: &str) {
        if !out.iter().any(|existing| existing == origin) {
            out.push(origin.to_string());
        }
    }

    pub(super) fn extend_origins(out: &mut Vec<String>, origins: &[String]) {
        for origin in origins {
            Self::push_origin(out, origin);
        }
    }

    pub(super) fn value_origins(&self, expr: &Expr) -> (Vec<String>, bool) {
        self.value_regions.get(&expr.span).map_or_else(
            || (Vec::new(), false),
            |info| (info.origins.clone(), info.origin_exact),
        )
    }

    pub(super) fn append_expr_full(&self, expr: &Expr, out: &mut Vec<RegionId>) {
        if let Some(info) = self.value_regions.get(&expr.span) {
            for region in &info.owns {
                Self::push_region(out, *region);
            }
            for region in &info.refs {
                Self::push_region(out, *region);
            }
        }
    }

    pub(super) fn block_result_expr(block: &Block) -> Option<&Expr> {
        match block.stmts.last().map(|stmt| &stmt.kind) {
            Some(StmtKind::Expr(expr)) => Some(expr),
            _ => None,
        }
    }

    pub(super) fn record_value_regions(&mut self, expr: &Expr, ty: &Ty, own_regions: &[RegionId]) {
        if !self.region_value_ty(ty) {
            return;
        }
        if let Some(alias) = self.escape_alias(expr) {
            if let Some(info) = self.value_regions.get(&alias.span).cloned() {
                self.value_regions.insert(expr.span, info);
                return;
            }
        }
        let mut owns = Vec::new();
        let mut refs = Vec::new();
        let mut places = Vec::new();
        let mut stored = Vec::new();
        let mut field_places: HashMap<String, Vec<RegionId>> = HashMap::new();
        let mut elem_places = Vec::new();
        let mut sources = Vec::new();
        let mut origins = Vec::new();
        let mut origin_exact = false;
        let mut explicit_places = false;
        match &expr.kind {
            ExprKind::Name(name) => {
                explicit_places = true;
                if let Some(var) = self.lookup_var(name) {
                    for region in &var.refs {
                        Self::push_region(&mut refs, *region);
                    }
                    for region in &var.places {
                        Self::push_region(&mut places, *region);
                    }
                    for region in &var.stored {
                        Self::push_region(&mut stored, *region);
                    }
                    field_places = var.field_places.clone();
                    elem_places = var.elem_places.clone();
                    Self::push_origin(&mut sources, name);
                    for source in &var.sources {
                        Self::push_origin(&mut sources, source);
                    }
                    origins = var.origins.clone();
                    origin_exact = var.origin_exact;
                }
            }
            ExprKind::Field { target, name } => {
                explicit_places = true;
                self.append_expr_full(target, &mut refs);
                if let Some(info) = self.value_regions.get(&target.span).cloned() {
                    origins = info.origins.clone();
                    origin_exact = info.origin_exact;
                    if let Some(field_regions) = info.field_places.get(name) {
                        for region in field_regions {
                            Self::push_region(&mut places, *region);
                        }
                    } else if !info.stored.is_empty() {
                        for region in &info.stored {
                            Self::push_region(&mut places, *region);
                        }
                    } else {
                        for region in &info.places {
                            Self::push_region(&mut places, *region);
                        }
                    }
                    for region in &info.stored {
                        Self::push_region(&mut stored, *region);
                    }
                    for source in &info.sources {
                        if let Some(var) = self.lookup_var(source) {
                            if let Some(field_regions) = var.field_places.get(name) {
                                for region in field_regions {
                                    Self::push_region(&mut places, *region);
                                }
                            }
                            if let Some(field_sources) = var.field_sources.get(name) {
                                for field_source in field_sources {
                                    Self::push_origin(&mut sources, field_source);
                                }
                            }
                        }
                    }
                }
            }
            ExprKind::Index { target, .. } => {
                explicit_places = true;
                self.append_expr_full(target, &mut refs);
                if let Some(info) = self.value_regions.get(&target.span).cloned() {
                    origins = info.origins.clone();
                    origin_exact = info.origin_exact;
                    if !info.elem_places.is_empty() {
                        for region in &info.elem_places {
                            Self::push_region(&mut places, *region);
                        }
                    } else if !info.stored.is_empty() {
                        for region in &info.stored {
                            Self::push_region(&mut places, *region);
                        }
                    } else {
                        for region in &info.places {
                            Self::push_region(&mut places, *region);
                        }
                    }
                    for region in &info.stored {
                        Self::push_region(&mut stored, *region);
                    }
                }
            }
            ExprKind::Slice { target, .. } => {
                explicit_places = true;
                if let Some(info) = self.value_regions.get(&target.span).cloned() {
                    origins = info.origins.clone();
                    origin_exact = info.origin_exact;
                    for region in &info.refs {
                        Self::push_region(&mut refs, *region);
                    }
                    for region in &info.places {
                        Self::push_region(&mut places, *region);
                    }
                    for region in &info.stored {
                        Self::push_region(&mut stored, *region);
                    }
                    field_places = info.field_places.clone();
                    elem_places = info.elem_places.clone();
                }
            }
            ExprKind::Str(_) => {
                explicit_places = true;
            }
            ExprKind::List(values) => {
                explicit_places = true;
                for value in values {
                    self.append_expr_full(value, &mut refs);
                    if let Some(info) = self.value_regions.get(&value.span).cloned() {
                        for region in info.places.iter().chain(info.stored.iter()) {
                            Self::push_region(&mut elem_places, *region);
                            Self::push_region(&mut stored, *region);
                        }
                    }
                }
            }
            ExprKind::Variant { name, payload } => {
                for arg in payload {
                    self.append_expr_full(arg, &mut refs);
                }
                explicit_places = true;
                let payload_info = payload
                    .first()
                    .and_then(|arg| self.value_regions.get(&arg.span).cloned());
                if self.is_unboxed_option(ty) {
                    if name != "none" {
                        if let Some(info) = payload_info {
                            for region in &info.places {
                                Self::push_region(&mut places, *region);
                            }
                            for region in &info.stored {
                                Self::push_region(&mut stored, *region);
                            }
                            origins = info.origins;
                            origin_exact = info.origin_exact;
                            field_places = info.field_places;
                            elem_places = info.elem_places;
                            sources = info.sources;
                        }
                    }
                } else {
                    Self::push_regions(&mut places, own_regions);
                    if let Some(info) = payload_info {
                        for region in info.places.iter().chain(info.stored.iter()) {
                            Self::push_region(&mut stored, *region);
                        }
                        field_places = info.field_places;
                        elem_places = info.elem_places;
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                let ExprKind::Name(name) = &callee.kind else {
                    explicit_places = true;
                    for arg in args {
                        self.append_expr_full(arg, &mut refs);
                        if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                            for region in info.places.iter().chain(info.stored.iter()) {
                                Self::push_region(&mut stored, *region);
                            }
                        }
                    }
                    return self.finish_value_regions(
                        expr,
                        ty,
                        own_regions,
                        RegionDepsSeed {
                            refs,
                            places,
                            stored,
                            field_places,
                            elem_places,
                            sources,
                            origins,
                            origin_exact,
                            explicit_places,
                        },
                    );
                };
                match name.as_str() {
                    "new" => {
                        if args.len() > 1 {
                            match &args[1].kind {
                                ExprKind::NamedFields(fields) => {
                                    for (field, value) in fields {
                                        self.append_expr_full(value, &mut refs);
                                        if let Some(info) = self.value_regions.get(&value.span).cloned() {
                                            let entry = field_places.entry(field.clone()).or_default();
                                            for region in info.places.iter().chain(info.stored.iter()) {
                                                Self::push_region(entry, *region);
                                                Self::push_region(&mut stored, *region);
                                            }
                                        }
                                    }
                                }
                                ExprKind::List(values) => {
                                    for value in values {
                                        self.append_expr_full(value, &mut refs);
                                        if let Some(info) = self.value_regions.get(&value.span).cloned() {
                                            for region in info.places.iter().chain(info.stored.iter()) {
                                                Self::push_region(&mut elem_places, *region);
                                                Self::push_region(&mut stored, *region);
                                            }
                                        }
                                    }
                                }
                                _ if !matches!(
                                    self.resolved(ty),
                                    Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..)
                                ) => {
                                    let resolved_ty = self.resolved(ty);
                                    let product = self.product_fields(&resolved_ty).unwrap_or_default();
                                    for (index, arg) in args[1..].iter().enumerate() {
                                        self.append_expr_full(arg, &mut refs);
                                        if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                                            let add_to_field = |field_places: &mut HashMap<String, Vec<RegionId>>, stored: &mut Vec<RegionId>| {
                                                if let Some((field, _)) = product.get(index) {
                                                    let entry = field_places.entry(field.clone()).or_default();
                                                    for region in info.places.iter().chain(info.stored.iter()) {
                                                        Self::push_region(entry, *region);
                                                        Self::push_region(stored, *region);
                                                    }
                                                } else {
                                                    for region in info.places.iter().chain(info.stored.iter()) {
                                                        Self::push_region(stored, *region);
                                                    }
                                                }
                                            };
                                            add_to_field(&mut field_places, &mut stored);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "copy" | "clone" => {
                        if let Some(arg) = args.first() {
                            if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                                if name == "copy" {
                                    self.append_expr_full(arg, &mut refs);
                                    explicit_places = true;
                                    for region in &info.places {
                                        Self::push_region(&mut places, *region);
                                    }
                                    for region in &info.stored {
                                        Self::push_region(&mut stored, *region);
                                    }
                                    if places.is_empty() {
                                        Self::push_regions(&mut places, own_regions);
                                    }
                                    field_places = info.field_places;
                                    elem_places = info.elem_places;
                                } else {
                                    // clone reallocates its handle graph in the destination region
                                    explicit_places = true;
                                    Self::push_regions(&mut places, own_regions);
                                    Self::push_regions(&mut stored, own_regions);
                                    if !info.elem_places.is_empty() {
                                        Self::push_regions(&mut elem_places, own_regions);
                                    }
                                }
                            }
                        }
                    }
                    "map" => {
                        if let Some(arg) = args.get(1) {
                            if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                                for region in &info.refs {
                                    Self::push_region(&mut refs, *region);
                                }
                            }
                        }
                    }
                    "table-entries" => {
                        Self::push_regions(&mut refs, own_regions);
                        let entry_types = match self.resolved(ty) {
                            Ty::Slice(item) => match &*item {
                                Ty::Named(name, args) if name == "table-entry" && args.len() == 2 => {
                                    Some((args[0].clone(), args[1].clone()))
                                }
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some((key_ty, val_ty)) = entry_types {
                            if self.has_handle(&key_ty) || self.has_handle(&val_ty) {
                                if let Some(arg) = args.first() {
                                    if let Some(info) =
                                        self.value_regions.get(&arg.span).cloned()
                                    {
                                        Self::push_regions(&mut refs, &info.owns);
                                        for region in info
                                            .refs
                                            .iter()
                                            .chain(info.places.iter())
                                            .chain(info.stored.iter())
                                            .chain(info.elem_places.iter())
                                        {
                                            Self::push_region(&mut refs, *region);
                                        }
                                        for regions in info.field_places.values() {
                                            for region in regions {
                                                Self::push_region(&mut refs, *region);
                                            }
                                        }
                                    }
                                    if let ExprKind::Name(name) = &arg.kind {
                                        if let Some(var) = self.lookup_var(name) {
                                            if let Some(storage) = var.storage {
                                                Self::push_region(&mut refs, storage);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    "escape" | "escape/deep" => {
                        // The result's top-level places have already been mapped to
                        // the parent. Never copy retired checkpoint ids back in.
                        Self::push_regions(&mut places, own_regions);
                    }
                    "transmute" | "transmute/deep" => {
                        explicit_places = true;
                        if let Some(arg) = args.first() {
                            if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                                for region in &info.refs {
                                    Self::push_region(&mut refs, *region);
                                }
                                if name == "transmute/deep" {
                                    Self::push_regions(&mut places, own_regions);
                                    field_places = info.field_places;
                                    elem_places = info.elem_places;
                                    for region in &info.stored {
                                        Self::push_region(&mut stored, *region);
                                    }
                                } else {
                                    for region in &info.places {
                                        Self::push_region(&mut places, *region);
                                    }
                                    if places.is_empty() {
                                        Self::push_regions(&mut places, own_regions);
                                    }
                                    field_places = info.field_places;
                                    elem_places = info.elem_places;
                                    for region in &info.stored {
                                        Self::push_region(&mut stored, *region);
                                    }
                                }
                            } else {
                                Self::push_regions(&mut places, own_regions);
                            }
                        }
                    }
                    _ if self.types.contains_key(name) => {
                        let resolved_ty = self.resolved(ty);
                        let product = self.product_fields(&resolved_ty).unwrap_or_default();
                        for (index, arg) in args.iter().enumerate() {
                            self.append_expr_full(arg, &mut refs);
                            if let Some(info) = self.value_regions.get(&arg.span).cloned() {
                                if let Some((field, _)) = product.get(index) {
                                    let entry = field_places.entry(field.clone()).or_default();
                                    for region in info.places.iter().chain(info.stored.iter()) {
                                        Self::push_region(entry, *region);
                                    }
                                }
                                for region in info.places.iter().chain(info.stored.iter()) {
                                    Self::push_region(&mut stored, *region);
                                }
                            }
                        }
                    }
                    _ => {
                        if let Some(sig) = self
                            .values
                            .get(name)
                            .and_then(|def| def.sig.as_ref())
                        {
                            if !sig.summary.returns.is_empty()
                                || !sig.summary.fresh_returns.is_empty()
                            {
                                let mut ret_places = Vec::new();
                                let mut ret_stored = Vec::new();
                                let mut ret_refs = Vec::new();
                                let mut ret_fields: HashMap<String, Vec<RegionId>> =
                                    HashMap::new();
                                let mut ret_elem = Vec::new();
                                let mut ret_sources = Vec::new();
                                for origin in &sig.summary.returns {
                                    match origin {
                                        Origin::Param(index) => {
                                            let Some(arg) = args.get(*index) else {
                                                continue;
                                            };
                                            if let Some(info) =
                                                self.value_regions.get(&arg.span).cloned()
                                            {
                                                for region in info.places {
                                                    Self::push_region(&mut ret_places, region);
                                                }
                                                for region in info.stored {
                                                    Self::push_region(&mut ret_stored, region);
                                                }
                                                for region in info.refs {
                                                    Self::push_region(&mut ret_refs, region);
                                                }
                                                for (field, regions) in info.field_places {
                                                    let entry =
                                                        ret_fields.entry(field).or_default();
                                                    for region in regions {
                                                        Self::push_region(entry, region);
                                                    }
                                                }
                                                for region in info.elem_places {
                                                    Self::push_region(&mut ret_elem, region);
                                                }
                                                for source in info.sources {
                                                    Self::push_origin(&mut ret_sources, &source);
                                                }
                                            } else {
                                                for region in self.argument_own_regions(arg) {
                                                    Self::push_region(&mut ret_places, region);
                                                }
                                            }
                                        }
                                        Origin::Inside(index) => {
                                            let Some(arg) = args.get(*index) else {
                                                continue;
                                            };
                                            let (loaded, stored) =
                                                self.loaded_out_metadata(arg);
                                            for region in loaded {
                                                Self::push_region(&mut ret_places, region);
                                            }
                                            for region in stored {
                                                Self::push_region(&mut ret_stored, region);
                                            }
                                            if let Some(info) =
                                                self.value_regions.get(&arg.span).cloned()
                                            {
                                                Self::push_regions(&mut ret_refs, &info.owns);
                                                for region in info.refs {
                                                    Self::push_region(&mut ret_refs, region);
                                                }
                                                for source in info.sources {
                                                    Self::push_origin(&mut ret_sources, &source);
                                                }
                                            }
                                        }
                                        other => {
                                            for region in
                                                self.summary_origin_regions(*other, args)
                                            {
                                                Self::push_region(&mut ret_places, region);
                                            }
                                        }
                                    }
                                }
                                if !sig.summary.fresh_returns.is_empty() {
                                    Self::push_regions(&mut ret_places, own_regions);
                                    let mut regions = Vec::new();
                                    for origin in &sig.summary.returns {
                                        for region in
                                            self.summary_origin_regions(*origin, args)
                                        {
                                            Self::push_region(&mut regions, region);
                                        }
                                    }
                                    Self::push_regions(&mut ret_stored, &regions);
                                }
                                if !ret_places.is_empty() || !ret_stored.is_empty() {
                                    explicit_places = true;
                                    places = ret_places;
                                    stored = ret_stored;
                                    refs = ret_refs;
                                    field_places = ret_fields;
                                    elem_places = ret_elem;
                                    sources = ret_sources;
                                }
                            }
                        }
                    }
                }
            }
            ExprKind::Or { value, fallback } => {
                explicit_places = true;
                self.append_expr_full(value, &mut refs);
                self.append_expr_full(fallback, &mut refs);
                for part in [value.as_ref(), fallback] {
                    if let Some(info) = self.value_regions.get(&part.span).cloned() {
                        let payload_regions = if !info.stored.is_empty() {
                            info.stored.clone()
                        } else if !info.places.is_empty() {
                            info.places.clone()
                        } else {
                            info.owns.clone()
                        };
                        Self::push_regions(&mut owns, &payload_regions);
                        for region in &payload_regions {
                            Self::push_region(&mut places, *region);
                            Self::push_region(&mut stored, *region);
                        }
                        for (field, regions) in info.field_places {
                            let entry = field_places.entry(field).or_default();
                            for region in regions {
                                Self::push_region(entry, region);
                            }
                        }
                        Self::push_regions(&mut elem_places, &info.elem_places);
                    }
                }
                let mut exact = true;
                let mut found = false;
                for part in [value.as_ref(), fallback] {
                    if matches!(part.kind, ExprKind::Fail) {
                        continue;
                    }
                    if let Some(info) = self.value_regions.get(&part.span) {
                        found = true;
                        Self::extend_origins(&mut origins, &info.origins);
                        exact &= info.origin_exact;
                    } else {
                        exact = false;
                    }
                }
                origin_exact = found && exact;
            }
            ExprKind::If { branches, otherwise } => {
                explicit_places = true;
                let mut results: Vec<&Expr> = Vec::new();
                for branch in branches {
                    if let Some(result) = Self::block_result_expr(&branch.body) {
                        results.push(result);
                    }
                }
                if let Some(otherwise) = otherwise {
                    if let Some(result) = Self::block_result_expr(otherwise) {
                        results.push(result);
                    }
                }
                for result in results {
                    if let Some(info) = self.value_regions.get(&result.span).cloned() {
                        Self::push_regions(&mut owns, &info.owns);
                        if !info.places.is_empty() {
                            Self::push_regions(&mut places, &info.places);
                        } else {
                            Self::push_regions(&mut places, &info.owns);
                        }
                        Self::push_regions(&mut refs, &info.refs);
                        Self::push_regions(&mut stored, &info.stored);
                        Self::push_regions(&mut elem_places, &info.elem_places);
                        Self::extend_origins(&mut sources, &info.sources);
                        for (field, regions) in info.field_places {
                            let entry = field_places.entry(field).or_default();
                            for region in regions {
                                Self::push_region(entry, region);
                            }
                        }
                    }
                }
                if owns.is_empty() && places.is_empty() {
                    Self::push_regions(&mut owns, own_regions);
                    Self::push_regions(&mut places, own_regions);
                }
                origins = self.last_origins.clone();
                origin_exact = self.last_origins_exact;
            }
            ExprKind::Match { arms, .. } => {
                explicit_places = true;
                for arm in arms {
                    if let Some(result) = Self::block_result_expr(&arm.body) {
                        if let Some(info) = self.value_regions.get(&result.span).cloned() {
                            Self::push_regions(&mut owns, &info.owns);
                            if !info.places.is_empty() {
                                Self::push_regions(&mut places, &info.places);
                            } else {
                                Self::push_regions(&mut places, &info.owns);
                            }
                            Self::push_regions(&mut refs, &info.refs);
                            Self::push_regions(&mut stored, &info.stored);
                            Self::push_regions(&mut elem_places, &info.elem_places);
                            Self::extend_origins(&mut sources, &info.sources);
                            for (field, regions) in info.field_places {
                                let entry = field_places.entry(field).or_default();
                                for region in regions {
                                    Self::push_region(entry, region);
                                }
                            }
                        }
                    }
                }
                if owns.is_empty() && places.is_empty() {
                    Self::push_regions(&mut owns, own_regions);
                    Self::push_regions(&mut places, own_regions);
                }
                origins = self.last_origins.clone();
                origin_exact = self.last_origins_exact;
            }
            ExprKind::Using { .. } => {
                origins = self.last_origins.clone();
                origin_exact = self.last_origins_exact;
            }
            _ => {}
        }
        if !explicit_places {
            Self::push_regions(&mut places, own_regions);
        }
        let owns = if self.is_unboxed_option(ty)
            && matches!(&expr.kind, ExprKind::Variant { name, .. } if name == "none")
        {
            places.clear();
            stored.clear();
            field_places.clear();
            elem_places.clear();
            sources.clear();
            Vec::new()
        } else {
            if owns.is_empty() {
                Self::push_regions(&mut owns, own_regions);
            }
            owns
        };
        if !owns.is_empty() || !places.is_empty() {
            let mut result_regions = Vec::new();
            Self::push_regions(&mut result_regions, &owns);
            Self::push_regions(&mut result_regions, &places);
            self.set_last_regions(&result_regions);
        }
        let summary_origins = if self.has_handle(ty) {
            self.summary_origins_of(expr, Some(ty))
        } else {
            OriginSplit::default()
        };
        let return_origins = if self.has_handle(ty) {
            self.return_origins_of(expr, &summary_origins)
        } else {
            OriginSplit::default()
        };
        self.value_regions.insert(
            expr.span,
            RegionDeps {
                owns,
                refs,
                places,
                stored,
                field_places,
                elem_places,
                sources,
                origins,
                origin_exact,
                summary_origins,
                return_origins,
            },
        );
    }

    pub(super) fn finish_value_regions(
        &mut self,
        expr: &Expr,
        ty: &Ty,
        own_regions: &[RegionId],
        seed: RegionDepsSeed,
    ) {
        let RegionDepsSeed {
            refs,
            places,
            stored,
            field_places,
            elem_places,
            sources,
            origins,
            origin_exact,
            explicit_places,
        } = seed;
        let mut places = places;
        if !explicit_places {
            Self::push_regions(&mut places, own_regions);
        }
        let owns = if self.is_unboxed_option(ty)
            && matches!(&expr.kind, ExprKind::Variant { name, .. } if name == "none")
        {
            Vec::new()
        } else {
            let mut owns = Vec::new();
            Self::push_regions(&mut owns, own_regions);
            owns
        };
        if !owns.is_empty() || !places.is_empty() {
            let mut result_regions = Vec::new();
            Self::push_regions(&mut result_regions, &owns);
            Self::push_regions(&mut result_regions, &places);
            self.set_last_regions(&result_regions);
        }
        let summary_origins = if self.has_handle(ty) {
            self.summary_origins_of(expr, Some(ty))
        } else {
            OriginSplit::default()
        };
        let return_origins = if self.has_handle(ty) {
            self.return_origins_of(expr, &summary_origins)
        } else {
            OriginSplit::default()
        };
        self.value_regions.insert(
            expr.span,
            RegionDeps {
                owns,
                refs,
                places,
                stored,
                field_places,
                elem_places,
                sources,
                origins,
                origin_exact,
                summary_origins,
                return_origins,
            },
        );
    }

    pub(super) fn closure_param_handle_name(&self, origin: &str) -> Option<String> {
        let name = origin.strip_prefix(CLOSURE_PARAM_ORIGIN)?;
        if let Some(var) = self.lookup_var(name) {
            if !self.has_handle(&var.ty) {
                return None;
            }
        }
        Some(name.to_string())
    }

    pub(super) fn check_closure_handle_store(
        &mut self,
        dest_origin: Option<&str>,
        source_origin: Option<&str>,
        span: Span,
    ) {
        if self.closure_frames.is_empty() {
            return;
        }
        let source = source_origin.and_then(|origin| self.closure_param_handle_name(origin));
        if let Some(name) = source {
            self.error(
                span,
                format!("closure cannot store handle parameter `{name}` into a handle"),
            );
            return;
        }
        let dest = dest_origin.and_then(|origin| self.closure_param_handle_name(origin));
        if let Some(name) = dest {
            self.error(
                span,
                format!("closure cannot store a handle into handle parameter `{name}`"),
            );
        }
    }

    pub(super) fn callee_alloc_expr(&self, expr: &Expr, ty: &Ty) -> bool {
        let resolved = self.resolved(ty);
        if !self.region_value_ty(&resolved) {
            return false;
        }
        match &expr.kind {
            ExprKind::Name(name) => self
                .lookup_var(name)
                .map_or(false, |var| var.callee_alloc),
            ExprKind::Str(_) | ExprKind::List(_) => self.current_region() == CALL_REGION,
            ExprKind::Call { callee, .. } => {
                matches!(&callee.kind, ExprKind::Name(name) if name == "new" || name == "format")
                    && self.current_region() == CALL_REGION
            }
            ExprKind::Variant { name, payload } => {
                if !self.is_unboxed_option(&resolved)
                    && name != "none"
                    && self.current_region() == CALL_REGION
                {
                    return true;
                }
                let payload_ty = self
                    .variants_of(&resolved)
                    .and_then(|variants| {
                        variants
                            .into_iter()
                            .find(|(variant, _)| variant == name)
                            .and_then(|(_, payload)| payload)
                    });
                payload.iter().enumerate().any(|(index, arg)| {
                    let ty = if index == 0 {
                        payload_ty.clone().unwrap_or(Ty::Unknown)
                    } else {
                        Ty::Unknown
                    };
                    self.callee_alloc_expr(arg, &ty)
                })
            }
            ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Slice { .. } => {
                lvalue_root(expr)
                    .and_then(|root| self.lookup_var(&root))
                    .map_or(false, |var| var.callee_alloc)
            }
            ExprKind::Or { value, fallback } => {
                self.callee_alloc_expr(value, &resolved)
                    || self.callee_alloc_expr(fallback, &resolved)
            }
            _ => false,
        }
    }

    pub(super) fn load_origins<I>(&self, origins: I) -> BTreeSet<Origin>
    where
        I: IntoIterator<Item = Origin>,
    {
        let mut out = BTreeSet::new();
        for origin in origins {
            let base = match origin {
                Origin::Param(i) | Origin::Inside(i) => Origin::Inside(i),
                other => other,
            };
            out.insert(base);
            if let Some(summary) = &self.current_summary {
                for &(dest, value) in &summary.stores {
                    let same_object = match (origin, dest) {
                        (Origin::Param(i) | Origin::Inside(i), Origin::Param(j) | Origin::Inside(j)) => {
                            i == j
                        }
                        _ => dest == origin,
                    };
                    if same_object {
                        out.insert(value);
                    }
                }
            }
        }
        out
    }

    pub(super) fn storage_origin(origin: Origin) -> Origin {
        match origin {
            Origin::Param(i) | Origin::Inside(i) | Origin::Storage(i) => Origin::Storage(i),
            other => other,
        }
    }

    pub(super) fn summary_param_index(origin: Origin) -> Option<usize> {
        match origin {
            Origin::Param(i) | Origin::Inside(i) | Origin::Storage(i) => Some(i),
            _ => None,
        }
    }

    pub(super) fn summary_alloc_origin(&self) -> Origin {
        if let Some(&Some(index)) = self.summary_using.last() {
            Origin::Storage(index)
        } else if self.current_region() == MAIN_REGION {
            Origin::Main
        } else {
            Origin::Local
        }
    }

    pub(super) fn rewrite_origin(
        &self,
        origin: Origin,
        args: &[BTreeSet<Origin>],
    ) -> BTreeSet<Origin> {
        match origin {
            Origin::Param(index) => args.get(index).cloned().unwrap_or_default(),
            Origin::Inside(index) => args
                .get(index)
                .map(|origins| self.load_origins(origins.iter().copied()))
                .unwrap_or_default(),
            Origin::Storage(index) => args
                .get(index)
                .map(|origins| {
                    origins
                        .iter()
                        .copied()
                        .map(Self::storage_origin)
                        .collect()
                })
                .unwrap_or_default(),
            Origin::Local => BTreeSet::from([Origin::Local]),
            Origin::Main => BTreeSet::from([Origin::Main]),
        }
    }

    pub(super) fn rewrite_fresh_origin(
        &self,
        origin: Origin,
        args: &[BTreeSet<Origin>],
    ) -> BTreeSet<Origin> {
        match origin {
            Origin::Local => BTreeSet::from([self.summary_alloc_origin()]),
            other => self.rewrite_origin(other, args),
        }
    }

    pub(super) fn return_origins_of(
        &self,
        expr: &Expr,
        summary: &OriginSplit,
    ) -> OriginSplit {
        match &expr.kind {
            ExprKind::Name(name) => self
                .lookup_var(name)
                .map(|var| var.summary_origins.clone())
                .unwrap_or_else(|| summary.clone()),
            ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Using { .. } | ExprKind::Subregion { .. } => {
                self.last_return_origins.clone()
            }
            ExprKind::Call { callee, args }
                if matches!(&callee.kind, ExprKind::Name(n) if n == "escape" || n == "escape/deep") =>
            {
                args.first()
                    .and_then(|arg| self.value_regions.get(&arg.span))
                    .map(|info| info.return_origins.clone())
                    .unwrap_or_else(|| summary.clone())
            }
            ExprKind::Or { value, fallback } => {
                let mut out = OriginSplit::default();
                let value_origins = self
                    .value_regions
                    .get(&value.span)
                    .map(|info| info.return_origins.clone())
                    .unwrap_or_else(|| self.summary_origins_of(value, None));
                out.union(&value_origins);
                if !matches!(fallback.kind, ExprKind::Fail) {
                    let fallback_origins = self
                        .value_regions
                        .get(&fallback.span)
                        .map(|info| info.return_origins.clone())
                        .unwrap_or_else(|| self.summary_origins_of(fallback, None));
                    out.union(&fallback_origins);
                }
                out
            }
            _ => summary.clone(),
        }
    }

    pub(super) fn summary_origins_of(&self, expr: &Expr, ty: Option<&Ty>) -> OriginSplit {
        if let Some(info) = self.value_regions.get(&expr.span) {
            return info.summary_origins.clone();
        }
        let mut out = OriginSplit::default();
        match &expr.kind {
            ExprKind::Name(name) => {
                if let Some(var) = self.lookup_var(name) {
                    out = var.summary_origins.region_only();
                } else if self.values.contains_key(name) {
                    out.region.insert(Origin::Main);
                }
            }
            ExprKind::Field { target, .. }
            | ExprKind::Index { target, .. }
            | ExprKind::Slice { target, .. } => {
                let target_origins = self.summary_origins_of(target, None).all();
                out.region.extend(self.load_origins(target_origins));
            }
            ExprKind::Variant { name, payload } => {
                let unboxed = ty.map_or(false, |ty| self.is_unboxed_option(ty));
                if unboxed {
                    if name != "none" {
                        if let Some(arg) = payload.first() {
                            out = self.summary_origins_of(arg, None);
                        }
                    }
                } else {
                    let payload_ty = ty
                        .and_then(|ty| self.variants_of(ty))
                        .and_then(|variants| {
                            variants
                                .into_iter()
                                .find(|(variant, _)| variant == name)
                                .and_then(|(_, payload)| payload)
                        });
                    let payload_origins = payload
                        .first()
                        .map(|arg| self.summary_origins_of(arg, payload_ty.as_ref()))
                        .unwrap_or_default();
                    out.fresh.insert(self.summary_alloc_origin());
                    out.region.extend(payload_origins.region);
                }
            }
            ExprKind::Call { callee, args } => {
                let ExprKind::Name(name) = &callee.kind else {
                    if matches!(callee.kind, ExprKind::Type(_)) {
                        out.fresh.insert(self.summary_alloc_origin());
                    }
                    return out;
                };
                match name.as_str() {
                    "new" | "format" => {
                        out.region.insert(self.summary_alloc_origin());
                    }
                    "copy" | "transmute" | "escape" | "escape/deep" => {
                        if let Some(arg) = args.first() {
                            out.region = self.summary_origins_of(arg, None).all();
                        }
                    }
                    "clone" | "transmute/deep" | "map" => {
                        out.region.insert(self.summary_alloc_origin());
                    }
                    "as" | "len" | "invalidate" | "append" | "table-entries"
                    | "not" | "+" | "-" | "*" | "/" | "%" | "<" | "<=" | ">" | ">="
                    | "=" | "not=" | "and" | "or" | "abs" | "min" | "max" | "clamp"
                    | "mod" | "print" | "println" | "assert" => {}
                    _ if self.types.contains_key(name) => {
                        out.fresh.insert(self.summary_alloc_origin());
                    }
                    _ => {
                        let Some(sig) = self
                            .values
                            .get(name)
                            .and_then(|def| def.sig.as_ref())
                        else {
                            return out;
                        };
                        let arg_origins: Vec<BTreeSet<Origin>> = args
                            .iter()
                            .map(|arg| self.summary_origins_of(arg, None).all())
                            .collect();
                        for origin in &sig.summary.fresh_returns {
                            out.fresh
                                .extend(self.rewrite_fresh_origin(*origin, &arg_origins));
                        }
                        for origin in &sig.summary.returns {
                            out.region.extend(self.rewrite_origin(*origin, &arg_origins));
                        }
                    }
                }
            }
            ExprKind::List(_) | ExprKind::Str(_) => {
                out.fresh.insert(self.summary_alloc_origin());
            }
            ExprKind::Or { value, fallback } => {
                out.union(&self.summary_origins_of(value, None));
                if !matches!(fallback.kind, ExprKind::Fail) {
                    out.union(&self.summary_origins_of(fallback, None));
                }
            }
            ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Using { .. } | ExprKind::Subregion { .. } => {
                out = self.last_summary_origins.clone();
            }
            _ => {}
        }
        out
    }

    pub(super) fn record_summary_store(&mut self, dest: &BTreeSet<Origin>, value: &BTreeSet<Origin>) {
        let Some(summary) = self.current_summary.as_mut() else {
            return;
        };
        for dest in dest {
            for value in value {
                summary.add_store(*dest, *value);
            }
        }
    }

    pub(super) fn record_summary_store_split(
        &mut self,
        dest: &BTreeSet<Origin>,
        value: &OriginSplit,
    ) {
        let Some(summary) = self.current_summary.as_mut() else {
            return;
        };
        for dest in dest {
            for origin in &value.fresh {
                summary.add_fresh_store(*dest, *origin);
            }
            for origin in &value.region {
                summary.add_store(*dest, *origin);
            }
        }
    }

    pub(super) fn record_summary_value_store(
        &mut self,
        dest: &BTreeSet<Origin>,
        value: &Expr,
        ty: &Ty,
    ) {
        if !self.has_handle(ty) {
            return;
        }
        let value_origins = self.summary_origins_of(value, Some(ty));
        self.record_summary_store_split(dest, &value_origins);
    }

    pub(super) fn record_alloc_summary_store(&mut self, value: &Expr, ty: &Ty) {
        let dest = BTreeSet::from([self.summary_alloc_origin()]);
        self.record_summary_value_store(&dest, value, ty);
    }

    pub(super) fn record_summary_invalidate(&mut self, origins: &BTreeSet<Origin>) {
        let Some(summary) = self.current_summary.as_mut() else {
            return;
        };
        for origin in origins {
            if let Origin::Param(index) = origin {
                summary.invalidates.insert(*index);
            }
        }
    }

    pub(super) fn apply_summary_call(&mut self, summary: &Summary, args: &[Expr]) {
        if self.current_summary.is_none() {
            return;
        }
        let arg_origins: Vec<BTreeSet<Origin>> = args
            .iter()
            .map(|arg| self.summary_origins_of(arg, None).all())
            .collect();
        for &(dest_origin, value_origin) in &summary.stores {
            let dest = self.rewrite_origin(dest_origin, &arg_origins);
            let pair = (dest_origin, value_origin);
            let fresh = summary.fresh_stores.contains(&pair);
            let region = summary.region_stores.contains(&pair) || !fresh;
            if fresh {
                let value = self.rewrite_fresh_origin(value_origin, &arg_origins);
                self.record_summary_store_split(
                    &dest,
                    &OriginSplit {
                        fresh: value,
                        region: BTreeSet::new(),
                    },
                );
            }
            if region {
                let value = self.rewrite_origin(value_origin, &arg_origins);
                self.record_summary_store_split(
                    &dest,
                    &OriginSplit {
                        fresh: BTreeSet::new(),
                        region: value,
                    },
                );
            }
        }
        let mut invalidates = BTreeSet::new();
        for &index in &summary.invalidates {
            if let Some(origins) = arg_origins.get(index) {
                for origin in origins {
                    if let Origin::Param(param) = origin {
                        invalidates.insert(*param);
                    }
                }
            }
        }
        if let Some(current) = self.current_summary.as_mut() {
            current.invalidates.extend(invalidates);
        }
    }

    pub(super) fn possible_places_at(&self, expr: &Expr) -> Vec<RegionId> {
        let mut out = Vec::new();
        match &expr.kind {
            ExprKind::Name(name) => {
                if let Some(var) = self.lookup_var(name) {
                    for region in &var.places {
                        Self::push_region(&mut out, *region);
                    }
                    Self::push_regions(&mut out, &var.regions);
                }
            }
            _ => {
                if let Some(info) = self.value_regions.get(&expr.span) {
                    for region in info.places.iter().chain(info.stored.iter()) {
                        Self::push_region(&mut out, *region);
                    }
                }
                if out.is_empty() {
                    if let Some(root) = lvalue_root(expr) {
                        if let Some(var) = self.lookup_var(&root) {
                            for region in &var.stored {
                                Self::push_region(&mut out, *region);
                            }
                            Self::push_regions(&mut out, &var.regions);
                        }
                    }
                }
            }
        }
        out
    }

    pub(super) fn store_source_parts(&self, value: &Expr) -> (Vec<RegionId>, Option<RegionId>) {
        let source_storage = match &value.kind {
            ExprKind::Name(name) => self.lookup_var(name).and_then(|var| var.storage),
            _ => None,
        };
        let Some(info) = self.value_regions.get(&value.span) else {
            return (Vec::new(), source_storage);
        };
        let mut deps = Vec::new();
        if !info.places.is_empty() {
            for region in &info.places {
                Self::push_region(&mut deps, *region);
            }
        } else if !info.owns.is_empty() || !info.refs.is_empty() {
            Self::push_regions(&mut deps, &info.owns);
            for region in &info.refs {
                Self::push_region(&mut deps, *region);
            }
        }
        (deps, source_storage)
    }

    pub(super) fn ensure_store_regions_outlive(
        &mut self,
        span: Span,
        deps: &[RegionId],
        source_storage: Option<RegionId>,
        dests: &[RegionId],
        owner_storage: Option<RegionId>,
        what: &str,
    ) {
        for dest in dests {
            for dep in deps {
                if let Some(storage) = source_storage {
                    if self.is_ancestor(storage, *dep) {
                        continue;
                    }
                }
                if let Some(storage) = owner_storage {
                    if self.is_ancestor(storage, *dep) {
                        continue;
                    }
                }
                let outlives = self.is_ancestor(*dep, *dest)
                    || (self.regions.get(*dep).map(|node| &node.kind)
                        == Some(&RegionKind::Storage)
                        && self
                            .regions
                            .get(*dep)
                            .and_then(|node| node.parent)
                            .map_or(false, |header| self.is_ancestor(header, *dest)));
                if !outlives {
                    self.error(
                        span,
                        format!(
                            "`{what}` stores a handle from region `{}` that does not outlive destination region `{}`",
                            self.region_label(*dep),
                            self.region_label(*dest)
                        ),
                    );
                    return;
                }
            }
        }
    }

    pub(super) fn ensure_store_outlives_many(
        &mut self,
        value: &Expr,
        ty: &Ty,
        dests: &[RegionId],
        owner_storage: Option<RegionId>,
        what: &str,
    ) {
        if self.is_inline_scalar_ty(ty) {
            return;
        }
        if self.returning_expr
            && !dests.is_empty()
            && dests.iter().all(|dest| *dest == CALL_REGION)
            && self.is_copyable_value_ty(ty, &mut Vec::new())
        {
            return;
        }
        let Some(info) = self.value_regions.get(&value.span) else {
            return;
        };
        if info.places.is_empty() && info.owns.is_empty() && info.refs.is_empty() {
            return;
        }
        let (deps, source_storage) = self.store_source_parts(value);
        self.ensure_store_regions_outlive(
            value.span,
            &deps,
            source_storage,
            dests,
            owner_storage,
            what,
        );
    }

    pub(super) fn ensure_store_outlives(
        &mut self,
        value: &Expr,
        ty: &Ty,
        dest: RegionId,
        owner_storage: Option<RegionId>,
        what: &str,
    ) {
        self.ensure_store_outlives_many(value, ty, &[dest], owner_storage, what);
    }

    pub(super) fn mark_store_self_ref(&mut self, root: &str) {
        if let Some(var) = self.var_mut(root) {
            var.self_ref = true;
            var.unique = false;
        }
    }

    pub(super) fn record_store_root(
        &mut self,
        root: &str,
        field_name: Option<&str>,
        is_index: bool,
        table_target: bool,
        stores_handle: bool,
        places_to_store: &[RegionId],
        value_places_to_store: &[RegionId],
        source_names: &[String],
        refs: &[RegionId],
        record_refs: bool,
    ) {
        if let Some(var) = self.var_mut(root) {
            for place in places_to_store {
                Self::push_region(&mut var.stored, *place);
            }
            if let Some(field_name) = field_name {
                let entry = var.field_places.entry(field_name.to_string()).or_default();
                for place in places_to_store {
                    Self::push_region(entry, *place);
                }
                if stores_handle && !source_names.is_empty() {
                    let source_entry = var
                        .field_sources
                        .entry(field_name.to_string())
                        .or_default();
                    for source in source_names {
                        Self::push_origin(source_entry, source);
                    }
                }
            }
            if is_index {
                Self::extend_origins(&mut var.children, source_names);
                let places = if table_target {
                    value_places_to_store
                } else {
                    places_to_store
                };
                for place in places {
                    Self::push_region(&mut var.elem_places, *place);
                }
            }
        }
        if record_refs {
            if let Some(var) = self.var_mut(root) {
                for region in refs {
                    Self::push_region(&mut var.refs, *region);
                }
            }
        }
    }

    pub(super) fn arg_storage_region(&self, arg: &Expr) -> Option<RegionId> {
        if let Some(root) = lvalue_root(arg) {
            if let Some(storage) = self.lookup_var(&root).and_then(|var| var.storage) {
                return Some(storage);
            }
        }
        self.value_regions.get(&arg.span).and_then(|info| {
            info.owns.iter().copied().find(|region| {
                self.regions
                    .get(*region)
                    .map_or(false, |node| node.kind == RegionKind::Storage)
            })
        })
    }

    pub(super) fn loaded_out_metadata(&self, arg: &Expr) -> (Vec<RegionId>, Vec<RegionId>) {
        let info = self.value_regions.get(&arg.span);
        let mut loaded = Vec::new();
        if let Some(info) = info {
            for regions in info.field_places.values() {
                for region in regions {
                    Self::push_region(&mut loaded, *region);
                }
            }
            for region in &info.stored {
                Self::push_region(&mut loaded, *region);
            }
            for region in &info.elem_places {
                Self::push_region(&mut loaded, *region);
            }
        }
        if loaded.is_empty() {
            for region in self.possible_places_at(arg) {
                Self::push_region(&mut loaded, region);
            }
        }
        let stored = info.map(|info| info.stored.clone()).unwrap_or_default();
        (loaded, stored)
    }

    pub(super) fn summary_origin_regions(&self, origin: Origin, args: &[Expr]) -> Vec<RegionId> {
        match origin {
            Origin::Param(index) => args
                .get(index)
                .map(|arg| self.argument_own_regions(arg))
                .unwrap_or_default(),
            Origin::Inside(index) => args
                .get(index)
                .map(|arg| self.loaded_out_metadata(arg).0)
                .unwrap_or_default(),
            Origin::Local => vec![self.current_region()],
            Origin::Storage(index) => args
                .get(index)
                .and_then(|arg| self.arg_storage_region(arg))
                .into_iter()
                .collect(),
            Origin::Main => vec![MAIN_REGION],
        }
    }

    pub(super) fn map_summary_dest(
        &self,
        origin: Origin,
        args: &[Expr],
        caller_region: RegionId,
    ) -> MappedStoreDest {
        match origin {
            Origin::Param(index) => {
                let arg = args.get(index);
                let regions = arg
                    .map(|arg| self.possible_places_at(arg))
                    .unwrap_or_default();
                let root = arg.and_then(lvalue_root);
                let owner_storage = root
                    .as_deref()
                    .and_then(|root| self.lookup_var(root))
                    .and_then(|var| var.storage);
                MappedStoreDest {
                    regions,
                    owner_storage,
                    root,
                }
            }
            Origin::Inside(index) => {
                let regions = args
                    .get(index)
                    .map(|arg| self.loaded_out_metadata(arg).0)
                    .unwrap_or_default();
                let root = args.get(index).and_then(lvalue_root);
                MappedStoreDest {
                    regions,
                    owner_storage: None,
                    root,
                }
            }
            Origin::Local => MappedStoreDest {
                regions: vec![caller_region],
                owner_storage: None,
                root: None,
            },
            Origin::Storage(index) => {
                let region = args
                    .get(index)
                    .and_then(|arg| self.arg_storage_region(arg))
                    .unwrap_or(caller_region);
                let root = args.get(index).and_then(lvalue_root);
                MappedStoreDest {
                    regions: vec![region],
                    owner_storage: None,
                    root,
                }
            }
            Origin::Main => MappedStoreDest {
                regions: vec![MAIN_REGION],
                owner_storage: None,
                root: None,
            },
        }
    }

    pub(super) fn map_summary_value(
        &self,
        origin: Origin,
        args: &[Expr],
        caller_region: RegionId,
    ) -> MappedStoreValue {
        match origin {
            Origin::Param(index) => {
                let arg = args.get(index);
                let (deps, source_storage) = arg
                    .map(|arg| self.store_source_parts(arg))
                    .unwrap_or_default();
                let info = arg.and_then(|arg| self.value_regions.get(&arg.span));
                let places = info
                    .map(|info| info.places.clone())
                    .filter(|places| !places.is_empty())
                    .unwrap_or_else(|| deps.clone());
                let stored = info.map(|info| info.stored.clone()).unwrap_or_default();
                let mut refs = Vec::new();
                if let Some(info) = info {
                    Self::push_regions(&mut refs, &info.owns);
                    for region in &info.refs {
                        Self::push_region(&mut refs, *region);
                    }
                }
                let sources = info.map(|info| info.sources.clone()).unwrap_or_default();
                MappedStoreValue {
                    deps,
                    source_storage,
                    places,
                    stored,
                    refs,
                    sources,
                    alias_arg: Some(index),
                    reference_arg: Some(index),
                }
            }
            Origin::Inside(index) => {
                let arg = args.get(index);
                let (loaded, stored) = arg
                    .map(|arg| self.loaded_out_metadata(arg))
                    .unwrap_or_default();
                let info = arg.and_then(|arg| self.value_regions.get(&arg.span));
                let mut refs = Vec::new();
                if let Some(info) = info {
                    Self::push_regions(&mut refs, &info.owns);
                    for region in &info.refs {
                        Self::push_region(&mut refs, *region);
                    }
                }
                let sources = info.map(|info| info.sources.clone()).unwrap_or_default();
                MappedStoreValue {
                    deps: loaded.clone(),
                    source_storage: None,
                    places: loaded,
                    stored,
                    refs,
                    sources,
                    alias_arg: None,
                    reference_arg: None,
                }
            }
            Origin::Local => MappedStoreValue {
                deps: vec![caller_region],
                source_storage: None,
                places: vec![caller_region],
                stored: Vec::new(),
                refs: vec![caller_region],
                sources: Vec::new(),
                alias_arg: None,
                reference_arg: None,
            },
            Origin::Storage(index) => {
                let region = args
                    .get(index)
                    .and_then(|arg| self.arg_storage_region(arg))
                    .unwrap_or(caller_region);
                MappedStoreValue {
                    deps: vec![region],
                    source_storage: None,
                    places: vec![region],
                    stored: Vec::new(),
                    refs: vec![region],
                    sources: Vec::new(),
                    alias_arg: None,
                    reference_arg: None,
                }
            }
            Origin::Main => MappedStoreValue {
                deps: vec![MAIN_REGION],
                source_storage: None,
                places: vec![MAIN_REGION],
                stored: Vec::new(),
                refs: vec![MAIN_REGION],
                sources: Vec::new(),
                alias_arg: None,
                reference_arg: None,
            },
        }
    }

    pub(super) fn apply_summary_stores(
        &mut self,
        name: &str,
        sig: &FnSig,
        args: &[Expr],
        arg_tys: &[Option<Ty>],
        span: Span,
    ) {
        if sig.summary.stores.is_empty() {
            return;
        }
        let caller_region = self.current_region();
        for &(dest_origin, value_origin) in &sig.summary.stores {
            let dest = self.map_summary_dest(dest_origin, args, caller_region);
            let mut value = self.map_summary_value(value_origin, args, caller_region);
            let value_span = Self::summary_param_index(value_origin)
                .and_then(|index| args.get(index))
                .map_or(span, |arg| arg.span);
            let pair = (dest_origin, value_origin);
            let fresh = sig.summary.fresh_stores.contains(&pair);
            let region = sig.summary.region_stores.contains(&pair) || !fresh;
            let mut fresh_dynamic = true;
            if fresh && !dest.regions.is_empty() {
                if dest
                    .regions
                    .iter()
                    .any(|region| !self.is_dynamic_region(*region))
                {
                    fresh_dynamic = false;
                    self.error(
                        value_span,
                        format!(
                            "call to `{name}` stores a fresh literal into a value in a non-dynamic region; pass a dynamic argument"
                        ),
                    );
                }
            }
            if region && !dest.regions.is_empty() {
                self.ensure_store_regions_outlive(
                    value_span,
                    &value.deps,
                    value.source_storage,
                    &dest.regions,
                    dest.owner_storage,
                    &format!("call to {name}"),
                );
            }
            if fresh && fresh_dynamic && !dest.regions.is_empty() {
                if region {
                    for region in &dest.regions {
                        Self::push_region(&mut value.deps, *region);
                        Self::push_region(&mut value.places, *region);
                        Self::push_region(&mut value.refs, *region);
                    }
                } else {
                    value.deps = dest.regions.clone();
                    value.places = dest.regions.clone();
                    value.refs = dest.regions.clone();
                }
            }
            if let Some(index) = value.alias_arg {
                if let (Some(arg), Some(ty)) =
                    (args.get(index), arg_tys.get(index).and_then(|ty| ty.clone()))
                {
                    self.mark_aliased(arg, &ty);
                }
            }
            if let Some(root) = dest.root.as_deref() {
                let references = value.reference_arg.and_then(|index| args.get(index)).map_or(
                    false,
                    |arg| expr_references_name(arg, root),
                );
                if references {
                    self.mark_store_self_ref(root);
                }
                let mut places_to_store = Vec::new();
                for region in value.places.iter().chain(value.stored.iter()) {
                    Self::push_region(&mut places_to_store, *region);
                }
                let record_refs = self
                    .lookup_var(root)
                    .map_or(false, |var| self.region_value_ty(&var.ty));
                self.record_store_root(
                    root,
                    None,
                    false,
                    false,
                    true,
                    &places_to_store,
                    &places_to_store,
                    &value.sources,
                    &value.refs,
                    record_refs && !value.refs.is_empty(),
                );
            }
        }
    }
}
