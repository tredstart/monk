use super::*;

impl<'a> Checker<'a> {
    pub(super) fn builtin_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
        expected: &Ty,
    ) -> Option<Ty> {
        match name {
            "print" | "println" => Some(self.print_call(name, args, span)),
            "format" => Some(self.format_call(args, span)),
            "assert" => Some(self.assert_call(args, span)),
            "abs" | "min" | "max" | "clamp" | "mod" => {
                Some(self.numeric_builtin_call(name, args, span, expected))
            }
            "len" => Some(self.len_call(args, span)),
            "table-entries" => Some(self.table_entries_call(args, span)),
            "+" | "-" | "*" | "/" | "%" => Some(self.arith_call(name, args, span)),
            "<" | "<=" | ">" | ">=" => Some(self.compare_call(name, args, span)),
            "=" | "not=" => Some(self.equality_call(name, args, span)),
            "and" | "or" => Some(self.bool_call(name, args, span)),
            "not" => Some(self.not_call(args, span)),
            _ => None,
        }
    }

    pub(super) fn print_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        self.check_format_call(name, args, span);
        self.set_last_region(self.current_region());
        Ty::Void
    }

    pub(super) fn assert_call(&mut self, args: &[Expr], span: Span) -> Ty {
        if !self.check_arity("assert", args, 2, span) {
            self.set_last_region(self.current_region());
            return Ty::Void;
        }
        self.expr(&args[0], &Ty::Bool);
        let actual = self.expr(&args[1], &Ty::Unknown);
        let actual = self.resolved(&actual);
        if !matches!(actual, Ty::Unknown | Ty::Slice(_))
            || matches!(&actual, Ty::Slice(inner) if !matches!(self.resolved(inner), Ty::Int(Int::U8)))
        {
            self.error(
                args[1].span,
                format!("`assert` needs a byte-slice message, found {actual}"),
            );
        }
        self.set_last_region(self.current_region());
        Ty::Void
    }

    pub(super) fn format_call(&mut self, args: &[Expr], span: Span) -> Ty {
        self.check_format_call("format", args, span);
        self.set_last_region(self.current_region());
        Ty::Slice(Box::new(Ty::Int(Int::U8)))
    }

    pub(super) fn check_format_call(&mut self, name: &str, args: &[Expr], span: Span) {
        if args.is_empty() {
            self.error(span, format!("`{name}` takes at least 1 argument"));
            return;
        }
        if let ExprKind::Str(template) = &args[0].kind {
            let template = template.clone();
            self.expr(&args[0], &Ty::Unknown);
            let placeholders = match parse_template(&template) {
                Ok(parts) => Some(
                    parts
                        .iter()
                        .filter(|part| matches!(part, TemplatePart::Placeholder))
                        .count(),
                ),
                Err(message) => {
                    self.error(args[0].span, message);
                    None
                }
            };
            if let Some(count) = placeholders {
                let runtime = args.len() - 1;
                if count != runtime {
                    self.error(
                        span,
                        format!(
                            "format template has {count} placeholder(s), but {runtime} argument(s) were given"
                        ),
                    );
                }
            }
            for arg in &args[1..] {
                self.check_format_arg(arg);
            }
        } else if args.len() > 1 {
            self.error(
                span,
                "format template must be a string literal when multiple arguments are given",
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
        } else {
            self.check_format_arg(&args[0]);
        }
    }

    pub(super) fn check_format_arg(&mut self, arg: &Expr) {
        let ty = self.expr(arg, &Ty::Unknown);
        let ty = self.resolved(&ty);
        if matches!(ty, Ty::Unknown) || self.format_value_ok(&ty) {
            return;
        }
        self.error(
            arg.span,
            format!(
                "cannot format value of type {ty}; expected a byte slice, integer, float, or bool"
            ),
        );
    }

    pub(super) fn format_value_ok(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Bool | Ty::Int(_) | Ty::IntLit | Ty::Float(_) => true,
            Ty::Slice(inner) | Ty::Growable(inner) | Ty::Array(_, inner) => {
                matches!(self.resolved(inner), Ty::Int(Int::U8))
            }
            _ => false,
        }
    }

    pub(super) fn numeric_builtin_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
        expected: &Ty,
    ) -> Ty {
        let arity = match name {
            "abs" => 1,
            "min" | "max" | "mod" => 2,
            "clamp" => 3,
            _ => 0,
        };
        if !self.check_arity(name, args, arity, span) {
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let mut resolved_args = Vec::with_capacity(args.len());
        for arg in args {
            let ty = self.expr(arg, &Ty::Unknown);
            resolved_args.push(self.resolved(&ty));
        }
        let mut seed: Option<Ty> = None;
        let mut invalid = false;
        let mut unknown = false;
        for (arg, ty) in args.iter().zip(resolved_args.iter()) {
            let int_literal = matches!(ty, Ty::IntLit);
            let float_literal =
                matches!(arg.kind, ExprKind::Float(_)) && matches!(ty, Ty::Float(_));
            if int_literal || float_literal {
                continue;
            }
            match ty {
                Ty::Unknown => unknown = true,
                Ty::Param(_) | Ty::Generic(_) | Ty::Infer(_) => {
                    self.error(
                        arg.span,
                        format!(
                            "`{name}` needs concrete numeric types, found {ty}; add an annotation"
                        ),
                    );
                    invalid = true;
                }
                Ty::Int(_) | Ty::Float(_) => {
                    if let Some(existing) = &seed {
                        if existing != ty {
                            self.error(
                                span,
                                format!(
                                    "`{name}` needs matching numeric types, found {existing} and {ty}"
                                ),
                            );
                            invalid = true;
                        }
                    } else {
                        seed = Some(ty.clone());
                    }
                }
                _ => {
                    self.error(
                        arg.span,
                        format!("`{name}` needs numeric arguments, found {ty}"),
                    );
                    invalid = true;
                }
            }
        }
        if let Some(existing) = &seed {
            if !matches!(existing, Ty::Float(_)) {
                for (arg, ty) in args.iter().zip(resolved_args.iter()) {
                    if matches!(arg.kind, ExprKind::Float(_)) && matches!(ty, Ty::Float(_)) {
                        self.error(
                            span,
                            format!(
                                "`{name}` needs matching numeric types, found {existing} and {ty}"
                            ),
                        );
                        invalid = true;
                        break;
                    }
                }
            }
        }
        let expected_ty = self.resolved(expected);
        let result = if let Some(seed_ty) = seed {
            seed_ty
        } else if invalid || unknown {
            Ty::Unknown
        } else {
            let has_float = args.iter().zip(resolved_args.iter()).any(|(arg, ty)| {
                matches!(arg.kind, ExprKind::Float(_)) && matches!(ty, Ty::Float(_))
            });
            match &expected_ty {
                Ty::Int(_) if !has_float => expected_ty.clone(),
                Ty::Float(_) => expected_ty.clone(),
                _ if has_float => Ty::Float(Float::F64),
                _ => Ty::IntLit,
            }
        };
        let resolved_result = self.resolved(&result);
        if !invalid {
            if name == "abs"
                && matches!(
                    resolved_result,
                    Ty::Int(Int::U8 | Int::U16 | Int::U32 | Int::U64)
                )
            {
                self.error(
                    span,
                    format!("`abs` needs a signed integer or float, found {resolved_result}"),
                );
            }
            if name == "mod" && matches!(resolved_result, Ty::Float(_)) {
                self.error(
                    span,
                    format!("`mod` needs integer types, found {resolved_result}"),
                );
            }
        }
        self.set_last_region(self.current_region());
        result
    }

    pub(super) fn check_arity(&mut self, name: &str, args: &[Expr], count: usize, span: Span) -> bool {
        if args.len() == count {
            return true;
        }
        let noun = if count == 1 { "argument" } else { "arguments" };
        self.error(
            span,
            format!("`{name}` takes {count} {noun}, not {}", args.len()),
        );
        for arg in args {
            self.expr(arg, &Ty::Unknown);
        }
        false
    }

    pub(super) fn len_call(&mut self, args: &[Expr], span: Span) -> Ty {
        if self.check_arity("len", args, 1, span) {
            let ty = self.expr(&args[0], &Ty::Unknown);
            let ty = self.resolved(&ty);
            if self.table_types(&ty).is_some() {
                self.set_last_region(self.current_region());
                return Ty::Int(Int::U64);
            }
            match &ty {
                Ty::Slice(_) | Ty::Growable(_) | Ty::Array(..) | Ty::Unknown => {}
                Ty::Param(_) => {
                    self.error(
                        span,
                        format!("`len` needs a slice, found {ty}; annotate it as a slice type"),
                    );
                }
                Ty::Infer(_) => {
                    let slice = Ty::Slice(Box::new(self.fresh()));
                    self.unify_types(&ty, &slice);
                }
                _ => self.error(span, format!("`len` needs a slice, found {ty}")),
            }
        }
        self.set_last_region(self.current_region());
        Ty::Int(Int::U64)
    }

    pub(super) fn table_entries_call(&mut self, args: &[Expr], span: Span) -> Ty {
        if !self.check_arity("table-entries", args, 1, span) {
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let table_ty = self.expr(&args[0], &Ty::Unknown);
        let table_ty = self.resolved(&table_ty);
        if let Some((key_ty, val_ty)) = self.table_types(&table_ty) {
            self.mark_aliased(&args[0], &table_ty);
            self.set_last_region(self.current_region());
            let entry = Ty::Named("table-entry".to_string(), vec![key_ty, val_ty]);
            return Ty::Slice(Box::new(entry));
        }
        if !matches!(table_ty, Ty::Unknown) {
            self.error(
                span,
                format!("`table-entries` needs a table, found {table_ty}"),
            );
        }
        self.set_last_region(self.current_region());
        Ty::Unknown
    }

    pub(super) fn arith_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.len() < 2 {
            self.error(
                span,
                format!("`{name}` takes at least 2 arguments, not {}", args.len()),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        }
        let mut result = self.expr(&args[0], &Ty::Unknown);
        for arg in &args[1..] {
            let right = self.expr(arg, &Ty::Unknown);
            result = self.numeric_result(name, &result, &right, span);
        }
        self.set_last_region(self.current_region());
        result
    }

    pub(super) fn numeric_unify(&mut self, left: &Ty, right: &Ty) -> (Ty, Ty) {
        let left = self.resolved(left);
        let right = self.resolved(right);
        if !matches!(left, Ty::Infer(_)) && !matches!(right, Ty::Infer(_)) {
            return (left, right);
        }
        let mark = self.infer.checkpoint();
        if !self.unify_types(&left, &right) {
            self.infer.rollback(mark);
            return (left, right);
        }
        let mut left_now = self.resolved(&left);
        let mut right_now = self.resolved(&right);
        let numeric = |ty: &Ty| {
            matches!(
                ty,
                Ty::Int(_) | Ty::IntLit | Ty::Float(_) | Ty::Infer(_) | Ty::Unknown | Ty::Param(_)
            )
        };
        if !numeric(&left_now) || !numeric(&right_now) {
            self.infer.rollback(mark);
            return (self.resolved(&left), self.resolved(&right));
        }
        if matches!(left_now, Ty::Infer(_)) {
            self.unify_types(&left_now, &Ty::IntLit);
            left_now = self.resolved(&left_now);
            right_now = left_now.clone();
        }
        (left_now, right_now)
    }

    pub(super) fn numeric_result(&mut self, name: &str, left: &Ty, right: &Ty, span: Span) -> Ty {
        let (left, right) = self.numeric_unify(left, right);
        use Ty::*;
        match (&left, &right) {
            (Unknown, _) | (_, Unknown) => Unknown,
            (Param(_), _) | (_, Param(_)) => {
                self.error(
                    span,
                    format!(
                        "`{name}` needs concrete numeric types, found {left} and {right}; add an annotation"
                    ),
                );
                Unknown
            }
            (IntLit, IntLit) => IntLit,
            (IntLit, Int(int)) | (Int(int), IntLit) => Int(*int),
            (Int(a), Int(b)) if a == b => Int(*a),
            (Float(a), Float(b)) if a == b => Float(*a),
            (IntLit, Float(float)) | (Float(float), IntLit) => Float(*float),
            _ => {
                self.error(
                    span,
                    format!("`{name}` needs matching numeric types, found {left} and {right}"),
                );
                Unknown
            }
        }
    }

    pub(super) fn widen_int(&self, a: Int, b: Int) -> Option<Int> {
        if a == b {
            return Some(a);
        }
        if a.bits() > b.bits() {
            Some(a)
        } else if b.bits() > a.bits() {
            Some(b)
        } else {
            None
        }
    }

    pub(super) fn comparison_numeric(&mut self, name: &str, left: &Ty, right: &Ty, span: Span) -> Ty {
        let (left, right) = self.numeric_unify(left, right);
        use Ty::*;
        match (&left, &right) {
            (Unknown, _) => right.clone(),
            (_, Unknown) => left.clone(),
            (Param(_), _) | (_, Param(_)) => {
                self.error(
                    span,
                    format!(
                        "`{name}` needs concrete numeric types, found {left} and {right}; add an annotation"
                    ),
                );
                Unknown
            }
            (IntLit, IntLit) => IntLit,
            (IntLit, Int(int)) | (Int(int), IntLit) => Int(*int),
            (Int(a), Int(b)) => {
                if let Some(wider) = self.widen_int(*a, *b) {
                    Int(wider)
                } else {
                    self.error(
                        span,
                        format!(
                            "`{name}` needs integer types of comparable width, found {left} and {right}"
                        ),
                    );
                    Unknown
                }
            }
            (Float(a), Float(b)) if a == b => Float(*a),
            (IntLit, Float(float)) | (Float(float), IntLit) => Float(*float),
            _ => {
                self.error(
                    span,
                    format!("`{name}` needs matching numeric types, found {left} and {right}"),
                );
                Unknown
            }
        }
    }

    pub(super) fn comparable_types(&mut self, name: &str, left: &Ty, right: &Ty, span: Span) -> Ty {
        use Ty::*;
        let mut left = self.resolved(left);
        let mut right = self.resolved(right);
        if matches!(left, Infer(_)) || matches!(right, Infer(_)) {
            if self.unify_types(&left, &right) {
                left = self.resolved(&left);
                right = self.resolved(&right);
            }
        }
        let numeric = |ty: &Ty| matches!(ty, Int(_) | IntLit | Float(_));
        if numeric(&left) || numeric(&right) {
            return self.comparison_numeric(name, &left, &right, span);
        }
        if matches!(left, Unknown) {
            return right;
        }
        if matches!(right, Unknown) {
            return Unknown;
        }
        if matches!(left, Param(_)) || matches!(right, Param(_)) {
            self.error(
                span,
                format!(
                    "`{name}` needs concrete matching types, found {left} and {right}; add an annotation"
                ),
            );
            return Unknown;
        }
        if self.compatible(&left, &right) {
            return left;
        }
        self.error(
            span,
            format!("`{name}` needs matching types, found {left} and {right}"),
        );
        Unknown
    }

    pub(super) fn compare_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.len() < 2 {
            self.error(
                span,
                format!("`{name}` takes at least 2 arguments, not {}", args.len()),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Bool;
        }
        let mut result = self.expr(&args[0], &Ty::Unknown);
        for arg in &args[1..] {
            let right = self.expr(arg, &Ty::Unknown);
            result = self.comparison_numeric(name, &result, &right, span);
        }
        self.set_last_region(self.current_region());
        Ty::Bool
    }

    pub(super) fn equality_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.len() < 2 {
            self.error(
                span,
                format!("`{name}` takes at least 2 arguments, not {}", args.len()),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Bool;
        }
        let mut left = self.expr(&args[0], &Ty::Unknown);
        let mut left_resolved = self.resolved(&left);
        for arg in &args[1..] {
            let expected = if matches!(
                left_resolved,
                Ty::Int(_) | Ty::IntLit | Ty::Float(_) | Ty::Unknown
            ) {
                Ty::Unknown
            } else {
                left_resolved.clone()
            };
            let right = self.expr(arg, &expected);
            left = self.comparable_types(name, &left, &right, span);
            left_resolved = self.resolved(&left);
        }
        self.set_last_region(self.current_region());
        Ty::Bool
    }

    pub(super) fn bool_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        if args.len() < 2 {
            self.error(
                span,
                format!("`{name}` takes at least 2 arguments, not {}", args.len()),
            );
            for arg in args {
                self.expr(arg, &Ty::Bool);
            }
            self.set_last_region(self.current_region());
            return Ty::Bool;
        }
        for arg in args {
            self.expr(arg, &Ty::Bool);
        }
        self.set_last_region(self.current_region());
        Ty::Bool
    }

    pub(super) fn not_call(&mut self, args: &[Expr], span: Span) -> Ty {
        if self.check_arity("not", args, 1, span) {
            self.expr(&args[0], &Ty::Bool);
        }
        self.set_last_region(self.current_region());
        Ty::Bool
    }

    pub(super) fn expr_as_type(&mut self, expr: &Expr, params: &[String]) -> Ty {
        match &expr.kind {
            ExprKind::Type(te) => self.resolve_type(te, params),
            ExprKind::Call { callee, args } => {
                let Some(path) = expr_path(callee) else {
                    self.error(expr.span, "expected a type");
                    return Ty::Unknown;
                };
                let name = path.join(".");
                let mut tys = Vec::new();
                for arg in args {
                    tys.push(self.expr_as_type(arg, params));
                }
                self.resolve_apply(&name, tys, expr.span, params)
            }
            ExprKind::Name(_) | ExprKind::Field { .. } => {
                let Some(path) = expr_path(expr) else {
                    self.error(expr.span, "expected a type");
                    return Ty::Unknown;
                };
                self.resolve_named_type(&path.join("."), expr.span, params)
            }
            _ => {
                self.error(expr.span, "expected a type");
                Ty::Unknown
            }
        }
    }

    pub(super) fn ffi_intrinsic(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        let bytes = Ty::Slice(Box::new(Ty::Int(Int::U8)));
        if !self.ffi_modules.contains(&self.current_module) {
            self.error(
                span,
                format!(
                    "`{name}` is only allowed in a module that declares extern functions"
                ),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return if name == "cstr" { Ty::Ptr } else { bytes };
        }
        match name {
            "cstr" => {
                if self.check_arity("cstr", args, 1, span) {
                    self.expr(&args[0], &bytes);
                }
                self.set_last_region(self.current_region());
                Ty::Ptr
            }
            "ffi-copy" => {
                if self.check_arity("ffi-copy", args, 2, span) {
                    self.expr(&args[0], &Ty::Ptr);
                    self.expr(&args[1], &Ty::Int(Int::U64));
                }
                self.set_last_region(self.current_region());
                bytes
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn extern_call(&mut self, name: &str, args: &[Expr], span: Span) -> Ty {
        let Some(def) = self.externs.get(name).cloned() else {
            self.error(span, format!("unknown extern `{name}`"));
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return Ty::Unknown;
        };
        if args.len() != def.params.len() {
            self.error(
                span,
                format!(
                    "extern `{}` takes {} arguments, not {}",
                    def.symbol,
                    def.params.len(),
                    args.len()
                ),
            );
            for arg in args {
                self.expr(arg, &Ty::Unknown);
            }
            self.set_last_region(self.current_region());
            return def.ret;
        }
        for (arg, param) in args.iter().zip(&def.params) {
            self.expr(arg, param);
        }
        self.set_last_region(self.current_region());
        def.ret
    }
}
