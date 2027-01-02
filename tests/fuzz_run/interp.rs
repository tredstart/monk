use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use monk::ast::*;
use monk::check::{Checked, Float, Int, ParamTy, Ty, TypeShape};
use monk::template::{parse_template, TemplatePart};

use super::value::*;

type Env = Vec<HashMap<String, Val>>;

const FAIL_SENTINEL: &str = "\0monk-fail";

pub struct Interpreter<'a> {
    checked: &'a Checked,
    fns: HashMap<String, (&'a [Param], &'a Block)>,
    globals: HashMap<String, Val>,
    pending_fail: Option<(Val, Ty)>,
    pub out: Vec<u8>,
    depth: usize,
    loops: usize,
}

impl<'a> Interpreter<'a> {
    pub fn new(program: &'a Program, checked: &'a Checked) -> Result<Self, String> {
        let mut fns = HashMap::new();
        for item in &program.items {
            if let ItemKind::Fn { name, params, body } = &item.kind {
                fns.insert(name.clone(), (params.as_slice(), body));
            }
        }
        let mut interp = Self {
            checked,
            fns,
            globals: HashMap::new(),
            pending_fail: None,
            out: Vec::new(),
            depth: 0,
            loops: 0,
        };
        for item in &program.items {
            if let ItemKind::Let { name, value } = &item.kind {
                let env: Env = vec![interp.globals.clone()];
                let mut env = env;
                let val = interp.eval(value, &mut env)?;
                let ty = checked
                    .values
                    .get(name)
                    .map(|v| v.ty.clone())
                    .unwrap_or(Ty::Unknown);
                let val = interp.coerce(val, &interp.expr_ty(value), &ty)?;
                interp.globals.insert(name.clone(), val);
            }
        }
        Ok(interp)
    }

    pub fn run(&mut self) -> Result<(), String> {
        if self.fns.contains_key("main") {
            self.call_user("main", Vec::new(), &Ty::Void)?;
            return Ok(());
        }
        if let Some(Val::Closure(_)) = self.globals.get("main").cloned() {
            let callee = self.globals["main"].clone();
            self.call_value(callee, Vec::new(), None, None)?;
            return Ok(());
        }
        Err("program has no `main`".into())
    }

    fn expr_ty(&self, expr: &Expr) -> Ty {
        self.checked
            .expr_types
            .get(&expr.span)
            .cloned()
            .unwrap_or(Ty::Unknown)
    }

    fn binding_ty(&self, stmt: &Stmt, value: &Expr) -> Ty {
        self.checked
            .binding_types
            .get(&stmt.span)
            .cloned()
            .or_else(|| {
                let ty = self.expr_ty(value);
                (!matches!(ty, Ty::Unknown)).then_some(ty)
            })
            .unwrap_or(Ty::Unknown)
    }

    fn block_tail_ty(&self, block: &Block) -> Ty {
        match block.stmts.last().map(|stmt| &stmt.kind) {
            Some(StmtKind::Expr(expr)) => self.expr_ty(expr),
            Some(StmtKind::Let { .. } | StmtKind::Assign { .. }) | None => Ty::Void,
        }
    }

    fn eval_block(&mut self, block: &Block, env: &mut Env) -> Result<Val, String> {
        env.push(HashMap::new());
        let result = self.eval_block_in_place(block, env);
        env.pop();
        result
    }

    fn eval_block_typed(
        &mut self,
        block: &Block,
        env: &mut Env,
        expected: &Ty,
    ) -> Result<Val, String> {
        env.push(HashMap::new());
        let result = self.eval_block_in_place(block, env);
        env.pop();
        let value = result?;
        if matches!(expected, Ty::Void | Ty::Unknown) || value.is_void() {
            return Ok(value);
        }
        self.coerce(value, &self.block_tail_ty(block), expected)
    }

    fn eval_block_in_place(&mut self, block: &Block, env: &mut Env) -> Result<Val, String> {
        let mut result = Val::Void;
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::Let { name, value, .. } => {
                    let val = self.eval(value, env)?;
                    let ty = self.binding_ty(stmt, value);
                    let val = self.coerce(val, &self.expr_ty(value), &ty)?;
                    env.last_mut()
                        .ok_or("missing scope")?
                        .insert(name.clone(), val);
                    result = Val::Void;
                }
                StmtKind::Assign { target, value } => {
                    if let ExprKind::Name(name) = &target.kind
                        && self.lookup_var(name, env).is_none()
                    {
                        let val = self.eval(value, env)?;
                        let ty = self.binding_ty(stmt, value);
                        let val = self.coerce(val, &self.expr_ty(value), &ty)?;
                        env.last_mut()
                            .ok_or("missing scope")?
                            .insert(name.clone(), val);
                        result = Val::Void;
                        continue;
                    }
                    let raw = self.eval(value, env)?;
                    let target_ty = self.expr_ty(target);
                    let val = self.coerce(raw, &self.expr_ty(value), &target_ty)?;
                    self.assign(target, val, env)?;
                    result = Val::Void;
                }
                StmtKind::Expr(expr) => {
                    result = self.eval(expr, env)?;
                }
            }
        }
        Ok(result)
    }

    fn lookup_var(&self, name: &str, env: &Env) -> Option<Val> {
        for scope in env.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v.clone());
            }
        }
        self.globals.get(name).cloned()
    }

    fn lookup(&self, name: &str, env: &Env) -> Option<Val> {
        if let Some(v) = self.lookup_var(name, env) {
            return Some(v);
        }
        if self.fns.contains_key(name) {
            return Some(Val::FnRef(name.to_string()));
        }
        None
    }

    fn eval(&mut self, expr: &Expr, env: &mut Env) -> Result<Val, String> {
        let ty = self.expr_ty(expr);
        match &expr.kind {
            ExprKind::Int(v) => Ok(Val::Int(IntVal::from_ty(&ty, *v as i128))),
            ExprKind::Float(v) => Ok(Val::Float(FloatVal::from_ty(&ty, *v))),
            ExprKind::Str(s) => Ok(Val::seq(
                s.as_bytes()
                    .iter()
                    .map(|b| Val::Int(IntVal::from_ty(&Ty::Int(Int::U8), *b as i128)))
                    .collect(),
            )),
            ExprKind::Char(c) => Ok(Val::Int(IntVal::from_ty(
                &Ty::Int(Int::U8),
                char_byte(*c) as i128,
            ))),
            ExprKind::Bool(b) => Ok(Val::Bool(*b)),
            ExprKind::Null => Ok(Val::Int(IntVal::from_ty(&Ty::Int(Int::U64), 0))),
            ExprKind::Name(name) => self
                .lookup(name, env)
                .ok_or_else(|| format!("unknown name `{name}`")),
            ExprKind::Field { target, name } => {
                let val = self.eval(target, env)?;
                self.field_get(&val, name)
            }
            ExprKind::Variant { name, payload } => {
                self.eval_variant(name, payload, &ty, env)
            }
            ExprKind::Call { callee, args } => self.eval_call(expr, callee, args, env),
            ExprKind::ExternCall { .. } => Err("extern calls are not supported".into()),
            ExprKind::Index { target, index } => self.eval_index(target, index, env),
            ExprKind::Slice { target, start, end } => {
                self.eval_slice(target, start, end, env)
            }
            ExprKind::Type(_) => Err("type used as value".into()),
            ExprKind::NamedFields(_) => {
                Err("named fields are only valid in `new`".into())
            }
            ExprKind::List(values) => {
                let item_ty = match &ty {
                    Ty::Slice(item) | Ty::Growable(item) | Ty::Array(_, item) => {
                        Some((**item).clone())
                    }
                    _ => None,
                };
                let mut vals = Vec::with_capacity(values.len());
                for value in values {
                    let raw = self.eval(value, env)?;
                    let val = match &item_ty {
                        Some(item) => {
                            self.coerce(raw, &self.expr_ty(value), item)?
                        }
                        None => raw,
                    };
                    vals.push(val);
                }
                Ok(Val::seq(vals))
            }
            ExprKind::Or { value, fallback } => {
                self.eval_or(expr, value, fallback, env)
            }
            ExprKind::Fail => Err("bare `fail`".into()),
            ExprKind::If {
                branches,
                otherwise,
            } => self.eval_if(expr, branches, otherwise.as_ref(), env),
            ExprKind::While { cond, body } => {
                self.eval_while(cond, body, env)
            }
            ExprKind::Match { value, arms } => self.eval_match(expr, value, arms, env),
            ExprKind::Region { body, .. } => {
                let _ = self.eval_block_typed(body, env, &Ty::Void)?;
                Ok(Val::Void)
            }
            ExprKind::Subregion { body, .. } => {
                self.eval_block_typed(body, env, &ty)
            }
            ExprKind::Using { target, body } => self.eval_using(expr, target, body, env),
            ExprKind::Fn { params, body } => Ok(Val::Closure(Rc::new(ClosureVal {
                params: params.clone(),
                body: body.clone(),
                captured: self.snapshot(env),
                ty,
            }))),
        }
    }

    fn eval_variant(
        &mut self,
        name: &str,
        payload: &[Expr],
        ty: &Ty,
        env: &mut Env,
    ) -> Result<Val, String> {
        let variants = self.variants_of(ty);
        let payload_ty = variants
            .and_then(|list| {
                list.into_iter()
                    .find(|(variant, _)| variant == name)
                    .and_then(|(_, ty)| ty)
            });
        let value = match (&payload_ty, payload.len()) {
            (Some(inner), 1) => {
                let raw = self.eval(&payload[0], env)?;
                let val = self.coerce(raw, &self.expr_ty(&payload[0]), inner)?;
                Some(Box::new(val))
            }
            (None, 0) => None,
            _ => return Err(format!("bad variant payload for `.{name}`")),
        };
        Ok(Val::Variant {
            name: name.to_string(),
            payload: value,
        })
    }

    fn eval_or(
        &mut self,
        expr: &Expr,
        value: &Expr,
        fallback: &Expr,
        env: &mut Env,
    ) -> Result<Val, String> {
        let val = self.eval(value, env)?;
        let value_ty = self.expr_ty(value);
        let result_ty = self.expr_ty(expr);
        match val {
            Val::Variant { ref name, .. } if name == "some" || name == "ok" => {
                let Val::Variant {
                    payload: Some(p), ..
                } = val
                else {
                    return Err("variant is missing its payload".into());
                };
                let inner_ty = match &value_ty {
                    Ty::Option(inner) => (**inner).clone(),
                    Ty::Result(ok, _) => (**ok).clone(),
                    _ => result_ty.clone(),
                };
                self.coerce(*p, &inner_ty, &result_ty)
            }
            Val::Variant { ref name, .. } if name == "none" => {
                let raw = self.eval(fallback, env)?;
                self.coerce(raw, &self.expr_ty(fallback), &result_ty)
            }
            Val::Variant {
                name: ref n,
                payload,
            } if n == "err" => {
                if matches!(fallback.kind, ExprKind::Fail) {
                    let err_ty = match &value_ty {
                        Ty::Result(_, err) => (**err).clone(),
                        _ => Ty::Unknown,
                    };
                    self.pending_fail = Some((
                        payload.map(|p| *p).unwrap_or(Val::Void),
                        err_ty,
                    ));
                    return Err(FAIL_SENTINEL.to_string());
                }
                let raw = self.eval(fallback, env)?;
                self.coerce(raw, &self.expr_ty(fallback), &result_ty)
            }
            _ => Err("`or` needs an option or result".into()),
        }
    }

    fn eval_if(
        &mut self,
        expr: &Expr,
        branches: &[IfBranch],
        otherwise: Option<&Block>,
        env: &mut Env,
    ) -> Result<Val, String> {
        let ty = self.expr_ty(expr);
        for branch in branches {
            let cond = self.eval(&branch.cond, env)?;
            if cond.as_bool() {
                return self.eval_block_typed(&branch.body, env, &ty);
            }
        }
        if let Some(block) = otherwise {
            self.eval_block_typed(block, env, &ty)
        } else {
            Ok(Val::Void)
        }
    }

    fn eval_while(&mut self, cond: &Expr, body: &Block, env: &mut Env) -> Result<Val, String> {
        self.loops += 1;
        if self.loops > 32 {
            return Err("loop nesting too deep".into());
        }
        let mut iterations = 0usize;
        loop {
            let cond = self.eval(cond, env)?;
            if !cond.as_bool() {
                break;
            }
            iterations += 1;
            if iterations > 100_000 {
                return Err("loop did not terminate".into());
            }
            self.eval_block_typed(body, env, &Ty::Void)?;
        }
        self.loops -= 1;
        Ok(Val::Void)
    }

    fn eval_match(
        &mut self,
        expr: &Expr,
        value: &Expr,
        arms: &[MatchArm],
        env: &mut Env,
    ) -> Result<Val, String> {
        let ty = self.expr_ty(expr);
        let val = self.eval(value, env)?;
        for arm in arms {
            let mut bindings = Vec::new();
            if match_pattern(&arm.pattern, &val, &mut bindings) {
                env.push(bindings.into_iter().collect());
                let result = self.eval_block_in_place(&arm.body, env);
                env.pop();
                let result = result?;
                if matches!(ty, Ty::Void | Ty::Unknown) || result.is_void() {
                    return Ok(result);
                }
                return self.coerce(result, &self.block_tail_ty(&arm.body), &ty);
            }
        }
        Err("non-exhaustive match at runtime".into())
    }

    fn eval_using(
        &mut self,
        expr: &Expr,
        target: &Expr,
        body: &Block,
        env: &mut Env,
    ) -> Result<Val, String> {
        if let ExprKind::Name(name) = &target.kind {
            if self.lookup_var(name, env).is_some() {
                let _ = self.eval(target, env)?;
            }
        } else {
            let _ = self.eval(target, env)?;
        }
        let result = self.eval_block_in_place(body, env)?;
        let ty = self.expr_ty(expr);
        if matches!(ty, Ty::Void | Ty::Unknown) || result.is_void() {
            return Ok(result);
        }
        self.coerce(result, &self.block_tail_ty(body), &ty)
    }

    fn eval_index(
        &mut self,
        target: &Expr,
        index: &Expr,
        env: &mut Env,
    ) -> Result<Val, String> {
        let target_ty = self.expr_ty(target);
        let target_val = self.eval(target, env)?;
        let idx_val = self.eval(index, env)?;
        if let Some((key_ty, _)) = self.table_args(&target_ty) {
            let key = self.coerce(idx_val, &self.expr_ty(index), &key_ty)?;
            if let Val::Table(entries) = &target_val {
                let found = entries
                    .borrow()
                    .iter()
                    .find_map(|(k, v)| key_eq(k, &key).then(|| v.clone()));
                return Ok(match found {
                    Some(v) => Val::Variant {
                        name: "some".into(),
                        payload: Some(Box::new(v)),
                    },
                    None => Val::Variant {
                        name: "none".into(),
                        payload: None,
                    },
                });
            }
            return Err("table index on non-table".into());
        }
        let idx = idx_val.as_int().v as usize;
        Ok(seq_get(&target_val, idx))
    }

    fn eval_slice(
        &mut self,
        target: &Expr,
        start: &Option<Box<Expr>>,
        end: &Option<Box<Expr>>,
        env: &mut Env,
    ) -> Result<Val, String> {
        let val = self.eval(target, env)?;
        let n = seq_len(&val);
        let start_i = match start {
            Some(e) => self.eval(e, env)?.as_int().v as usize,
            None => 0,
        };
        let end_i = match end {
            Some(e) => self.eval(e, env)?.as_int().v as usize,
            None => n,
        };
        let len = end_i.saturating_sub(start_i);
        match val {
            Val::Seq { items, start, .. } => Ok(Val::Seq {
                items,
                start: start + start_i,
                len,
            }),
            Val::Grow(items) => {
                let vals = items.borrow()[start_i..end_i].to_vec();
                Ok(Val::seq(vals))
            }
            _ => Err("cannot slice non-slice".into()),
        }
    }

    fn field_names(&self, name: &str) -> Option<Vec<String>> {
        let def = self.checked.types.get(name)?;
        let TypeShape::Product(fields) = &def.shape else {
            return None;
        };
        Some(fields.iter().map(|(field, _)| field.clone()).collect())
    }

    fn field_get(&self, val: &Val, name: &str) -> Result<Val, String> {
        let Val::Product {
            name: type_name,
            fields,
            ..
        } = val
        else {
            return Err(format!("no field `{name}` on non-product"));
        };
        let names = self
            .field_names(type_name)
            .ok_or_else(|| format!("unknown product `{type_name}`"))?;
        let index = names
            .iter()
            .position(|field| field == name)
            .ok_or_else(|| format!("type `{type_name}` has no field `{name}`"))?;
        Ok(fields.borrow()[index].clone())
    }

    fn assign(&mut self, target: &Expr, value: Val, env: &mut Env) -> Result<(), String> {
        match &target.kind {
            ExprKind::Name(name) => {
                for scope in env.iter_mut().rev() {
                    if scope.contains_key(name) {
                        scope.insert(name.clone(), value);
                        return Ok(());
                    }
                }
                if self.globals.contains_key(name) {
                    self.globals.insert(name.clone(), value);
                    return Ok(());
                }
                Err(format!("cannot assign to unknown `{name}`"))
            }
            ExprKind::Field { target: base, name } => {
                let base_ty = self.expr_ty(base);
                let base_val = self.eval(base, env)?;
                let _ = base_ty;
                let Val::Product {
                    name: type_name,
                    fields,
                    ..
                } = &base_val
                else {
                    return Err(format!("no field `{name}` on non-product"));
                };
                let names = self
                    .field_names(type_name)
                    .ok_or_else(|| format!("unknown product `{type_name}`"))?;
                let index = names
                    .iter()
                    .position(|field| field == name)
                    .ok_or_else(|| format!("type `{type_name}` has no field `{name}`"))?;
                fields.borrow_mut()[index] = value;
                Ok(())
            }
            ExprKind::Index { target: base, index } => {
                let base_ty = self.expr_ty(base);
                let base_val = self.eval(base, env)?;
                let idx_val = self.eval(index, env)?;
                if let Some((key_ty, val_ty)) = self.table_args(&base_ty) {
                    let key = self.coerce(idx_val, &self.expr_ty(index), &key_ty)?;
                    let val = self.coerce(value, &self.expr_ty(target), &val_ty)?;
                    let Val::Table(entries) = &base_val else {
                        return Err("table assignment on non-table".into());
                    };
                    let mut list = entries.borrow_mut();
                    if let Some(entry) = list.iter_mut().find(|(k, _)| key_eq(k, &key)) {
                        entry.1 = val;
                    } else {
                        list.push((key, val));
                    }
                    return Ok(());
                }
                let elem_ty = match base_ty {
                    Ty::Slice(item) | Ty::Growable(item) | Ty::Array(_, item) => *item,
                    _ => return Err("index assignment on non-slice".into()),
                };
                let val = self.coerce(value, &self.expr_ty(target), &elem_ty)?;
                let index = idx_val.as_int().v as usize;
                let len = seq_len(&base_val);
                if index >= len {
                    return Err("index out of bounds".into());
                }
                seq_set(&base_val, index, val);
                Ok(())
            }
            _ => Err("unsupported assignment target".into()),
        }
    }

    fn write_lvalue(
        &mut self,
        target: &Expr,
        value: Val,
        env: &mut Env,
    ) -> Result<(), String> {
        self.assign(target, value, env)
    }

    fn append_value(
        &mut self,
        target: &Expr,
        value: Val,
        elem_ty: &Ty,
        env: &mut Env,
    ) -> Result<(), String> {
        let current = self.eval(target, env)?;
        if let Val::Grow(items) = &current {
            items.borrow_mut().push(value);
            return Ok(());
        }
        let Val::Seq { items, start, len } = &current else {
            return Err("append needs a growable slice".into());
        };
        let mut vals: Vec<Val> = items.borrow()[*start..*start + *len].to_vec();
        let value = self.coerce(value, &self.expr_ty(target), elem_ty)?;
        vals.push(value);
        let updated = Val::seq(vals);
        self.write_lvalue(target, updated, env)
    }

    fn table_args(&self, ty: &Ty) -> Option<(Ty, Ty)> {
        match ty {
            Ty::Named(name, args) if name == "table" && args.len() == 2 => {
                Some((args[0].clone(), args[1].clone()))
            }
            _ => None,
        }
    }

    fn variants_of(&self, ty: &Ty) -> Option<Vec<(String, Option<Ty>)>> {
        match ty {
            Ty::Option(inner) => Some(vec![
                ("none".to_string(), None),
                ("some".to_string(), Some((**inner).clone())),
            ]),
            Ty::Result(ok, err) => Some(vec![
                ("ok".to_string(), Some((**ok).clone())),
                ("err".to_string(), Some((**err).clone())),
            ]),
            Ty::Named(name, args) => {
                let def = self.checked.types.get(name)?;
                match &def.shape {
                    TypeShape::Union(variants) => {
                        let mut map = HashMap::new();
                        for (param, arg) in def.params.iter().zip(args) {
                            map.insert(param.clone(), arg.clone());
                        }
                        Some(
                            variants
                                .iter()
                                .map(|(vn, vt)| {
                                    (vn.clone(), vt.as_ref().map(|t| subst_ty(t, &map)))
                                })
                                .collect(),
                        )
                    }
                    TypeShape::Enum(names) => Some(
                        names
                            .iter()
                            .map(|v| (v.clone(), None))
                            .collect(),
                    ),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn product_fields(&self, ty: &Ty) -> Option<Vec<(String, Ty)>> {
        let Ty::Named(name, args) = ty else {
            return None;
        };
        let def = self.checked.types.get(name)?;
        let TypeShape::Product(fields) = &def.shape else {
            return None;
        };
        let mut map = HashMap::new();
        for (param, arg) in def.params.iter().zip(args) {
            map.insert(param.clone(), arg.clone());
        }
        Some(
            fields
                .iter()
                .map(|(field, ft)| (field.clone(), subst_ty(ft, &map)))
                .collect(),
        )
    }

    fn default_val(&self, ty: &Ty) -> Result<Val, String> {
        match ty {
            Ty::Void => Ok(Val::Void),
            Ty::Bool => Ok(Val::Bool(false)),
            Ty::Int(_) | Ty::IntLit => Ok(Val::Int(IntVal::from_ty(ty, 0))),
            Ty::Float(_) => Ok(Val::Float(FloatVal::from_ty(ty, 0.0))),
            Ty::Ptr => Ok(Val::Int(IntVal::from_ty(&Ty::Int(Int::U64), 0))),
            Ty::Slice(_) => Ok(Val::seq(Vec::new())),
            Ty::Growable(_) => Ok(Val::grow(Vec::new())),
            Ty::Array(len, item) => {
                let mut vals = Vec::with_capacity(*len as usize);
                for _ in 0..*len {
                    vals.push(self.default_val(item)?);
                }
                Ok(Val::seq(vals))
            }
            Ty::Option(_) => Ok(Val::Variant {
                name: "none".into(),
                payload: None,
            }),
            Ty::Result(ok, _) => Ok(Val::Variant {
                name: "ok".into(),
                payload: Some(Box::new(self.default_val(ok)?)),
            }),
            Ty::Named(name, args) => {
                if name == "table" {
                    return Ok(Val::Table(Rc::new(RefCell::new(Vec::new()))));
                }
                if let Some(fields) = self.product_fields(ty) {
                    let mut vals = Vec::with_capacity(fields.len());
                    for (_, field_ty) in fields {
                        vals.push(self.default_val(&field_ty)?);
                    }
                    return Ok(Val::Product {
                        name: name.clone(),
                        args: args.clone(),
                        fields: Rc::new(RefCell::new(vals)),
                    });
                }
                let variants = self
                    .variants_of(ty)
                    .ok_or_else(|| format!("cannot default type {ty}"))?;
                let (vname, payload_ty) = variants
                    .into_iter()
                    .next()
                    .ok_or_else(|| format!("type {ty} has no variants"))?;
                let payload = match payload_ty {
                    Some(pt) => Some(Box::new(self.default_val(&pt)?)),
                    None => None,
                };
                Ok(Val::Variant {
                    name: vname,
                    payload,
                })
            }
            Ty::Fn(..) | Ty::Closure(..) => Ok(Val::FnRef(String::new())),
            other => Err(format!("cannot default value of type {other}")),
        }
    }

    fn coerce(&self, val: Val, from: &Ty, to: &Ty) -> Result<Val, String> {
        if matches!(from, Ty::Void | Ty::Unknown) || matches!(to, Ty::Void | Ty::Unknown) {
            return Ok(val);
        }
        if from == to {
            return Ok(val);
        }
        if let Ty::Option(inner) = to {
            if !matches!(from, Ty::Option(_)) {
                let payload = self.coerce(val, from, inner)?;
                return Ok(Val::Variant {
                    name: "some".into(),
                    payload: Some(Box::new(payload)),
                });
            }
        }
        if is_scalar(from) && is_scalar(to) {
            return Ok(convert_scalar(val, from, to));
        }
        Ok(val)
    }

    fn snapshot(&self, env: &Env) -> Vec<(String, Val)> {
        let mut map = self.globals.clone();
        for scope in env {
            for (k, v) in scope {
                map.insert(k.clone(), v.clone());
            }
        }
        map.into_iter().collect()
    }

    fn eval_call(
        &mut self,
        expr: &Expr,
        callee: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        if matches!(callee.kind, ExprKind::Type(_)) {
            return Err("type constructor call is not supported".into());
        }
        if let ExprKind::Name(name) = &callee.kind {
            if let Some(result) = self.eval_builtin(expr, name, args, env)? {
                return Ok(result);
            }
            if self.lookup_var(name, env).is_none() {
                if self.fns.contains_key(name) {
                    return self.eval_direct_call(expr, name, args, env);
                }
                if let Some(def) = self.checked.types.get(name)
                    && matches!(def.shape, TypeShape::Product(_))
                {
                    return self.eval_product_constructor(expr, name, args, env);
                }
            }
        }
        let callee_val = self.eval(callee, env)?;
        let info = self.checked.calls.get(&expr.span).cloned();
        let ret_ty = info
            .as_ref()
            .map(|i| i.ret.clone())
            .unwrap_or_else(|| self.expr_ty(expr));
        let param_tys: Vec<Ty> = info
            .as_ref()
            .map(|i| i.params.clone())
            .unwrap_or_default();
        let mut vals = Vec::with_capacity(args.len());
        for (index, arg) in args.iter().enumerate() {
            let raw = self.eval(arg, env)?;
            let actual = self.expr_ty(arg);
            let val = match param_tys.get(index) {
                Some(expected) => self.coerce(raw, &actual, expected)?,
                None => raw,
            };
            vals.push(val);
        }
        let result = self.call_value(callee_val, vals, Some(&param_tys), Some(&ret_ty))?;
        if result.is_void() {
            return Ok(result);
        }
        self.coerce(result, &ret_ty, &self.expr_ty(expr))
    }

    fn eval_direct_call(
        &mut self,
        expr: &Expr,
        name: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let info = self.checked.calls.get(&expr.span).cloned();
        let param_tys: Vec<Ty> = match &info {
            Some(info) => info.params.clone(),
            None => self
                .fn_sig_tys(name)
                .map(|(params, _)| params)
                .unwrap_or_default(),
        };
        let ret_ty = info
            .as_ref()
            .map(|i| i.ret.clone())
            .unwrap_or_else(|| self.expr_ty(expr));
        let count = param_tys.len().min(args.len());
        let start = args.len() - count;
        let mut vals = Vec::with_capacity(count);
        for (arg, expected) in args[start..].iter().zip(param_tys.iter()) {
            let raw = self.eval(arg, env)?;
            let actual = self.expr_ty(arg);
            vals.push(self.coerce(raw, &actual, expected)?);
        }
        let result = self.call_user(name, vals, &ret_ty)?;
        let result_ty = self
            .checked
            .values
            .get(name)
            .and_then(|v| v.sig.as_ref())
            .map(|sig| sig.ret.clone())
            .unwrap_or_else(|| ret_ty.clone());
        let _ = result_ty;
        if result.is_void() {
            return Ok(result);
        }
        self.coerce(result, &ret_ty, &self.expr_ty(expr))
    }

    fn eval_product_constructor(
        &mut self,
        expr: &Expr,
        name: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let ty = self.expr_ty(expr);
        let fields = self
            .product_fields(&ty)
            .or_else(|| {
                let def = self.checked.types.get(name)?;
                let TypeShape::Product(raw) = &def.shape else {
                    return None;
                };
                Some(
                    raw.iter()
                        .map(|(n, t)| {
                            let mut map = HashMap::new();
                            for p in &def.params {
                                map.insert(p.clone(), Ty::Int(Int::I32));
                            }
                            (n.clone(), subst_ty(t, &map))
                        })
                        .collect(),
                )
            })
            .ok_or_else(|| format!("`{name}` is not a product type"))?;
        if fields.len() != args.len() {
            return Err(format!("`{name}` takes {} fields", fields.len()));
        }
        let mut vals = Vec::with_capacity(fields.len());
        for ((_, field_ty), arg) in fields.iter().zip(args) {
            let raw = self.eval(arg, env)?;
            vals.push(self.coerce(raw, &self.expr_ty(arg), field_ty)?);
        }
        let type_args = match ty {
            Ty::Named(_, type_args) => type_args,
            _ => Vec::new(),
        };
        Ok(Val::Product {
            name: name.to_string(),
            args: type_args,
            fields: Rc::new(RefCell::new(vals)),
        })
    }

    fn eval_builtin(
        &mut self,
        expr: &Expr,
        name: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Option<Val>, String> {
        match name {
            "new" => return self.eval_new(expr, args, env).map(Some),
            "print" | "println" | "format" => {
                return self.eval_format_call(expr, name, args, env).map(Some)
            }
            "assert" => {
                return self.eval_assert(args, env).map(Some);
            }
            "abs" | "min" | "max" | "clamp" | "mod" => {
                return self.eval_numeric_builtin(expr, name, args, env).map(Some)
            }
            "len" => return self.eval_len(expr, args, env).map(Some),
            "table-entries" => {
                return self.eval_table_entries(expr, args, env).map(Some)
            }
            "+" | "-" | "*" | "/" | "%" => {
                return self.eval_arith(expr, name, args, env).map(Some)
            }
            "<" | "<=" | ">" | ">=" => {
                return self.eval_compare_call(expr, name, args, env).map(Some)
            }
            "=" | "not=" => {
                return self.eval_equality_call(expr, name, args, env).map(Some)
            }
            "and" | "or" => {
                return self.eval_bool_call(expr, name, args, env).map(Some)
            }
            "not" => return self.eval_not(expr, args, env).map(Some),
            "copy" => {
                let raw = self.eval(&args[0], env)?;
                return Ok(Some(copy_val(&raw)));
            }
            "clone" => {
                let raw = self.eval(&args[0], env)?;
                return Ok(Some(clone_deep(&raw)));
            }
            "transmute" | "transmute/deep" | "escape" | "escape/deep" => {
                let raw = self.eval(&args[0], env)?;
                return Ok(Some(raw));
            }
            "invalidate" => {
                let _ = self.eval(&args[0], env)?;
                return Ok(Some(Val::Void));
            }
            "append" => {
                return self.eval_append(expr, args, env).map(Some)
            }
            "as" => {
                return self.eval_as(expr, args, env).map(Some)
            }
            "map" => {
                return self.eval_map(expr, args, env).map(Some)
            }
            "cstr" | "ffi-copy" => {
                return Err(format!("`{name}` is not supported by the interpreter"));
            }
            _ => {}
        }
        Ok(None)
    }

    fn eval_as(&mut self, expr: &Expr, args: &[Expr], env: &mut Env) -> Result<Val, String> {
        let target_ty = self.expr_ty(expr);
        let source_ty = self.expr_ty(&args[1]);
        let raw = self.eval(&args[1], env)?;
        Ok(convert_scalar(raw, &source_ty, &target_ty))
    }

    fn eval_assert(&mut self, args: &[Expr], env: &mut Env) -> Result<Val, String> {
        let cond = self.eval(&args[0], env)?;
        if !cond.as_bool() {
            let msg = self.eval(&args[1], env)?;
            let text = bytes_text(&msg);
            return Err(format!("assertion failed: {text}"));
        }
        Ok(Val::Void)
    }

    fn eval_new(
        &mut self,
        expr: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let ty = self.expr_ty(expr);
        if args.len() == 1 {
            return self.default_val(&ty);
        }
        match &ty {
            Ty::Named(name, _) if name == "table" => {
                Err("`new` table takes no initializer".into())
            }
            Ty::Slice(item) | Ty::Growable(item) => {
                let grow = matches!(ty, Ty::Growable(_));
                let elem_ty = (**item).clone();
                let make = |vals: Vec<Val>| {
                    if grow {
                        Val::grow(vals)
                    } else {
                        Val::seq(vals)
                    }
                };
                match &args[1].kind {
                    ExprKind::List(values) => {
                        let mut vals = Vec::with_capacity(values.len());
                        for value in values {
                            let raw = self.eval(value, env)?;
                            vals.push(self.coerce(raw, &self.expr_ty(value), &elem_ty)?);
                        }
                        Ok(make(vals))
                    }
                    ExprKind::Str(_) if matches!(elem_ty, Ty::Int(Int::U8)) => {
                        let raw = self.eval(&args[1], env)?;
                        Ok(raw)
                    }
                    _ => {
                        let raw = self.eval(&args[1], env)?;
                        let count = raw.as_int().v.max(0) as usize;
                        if count > 1_000_000 {
                            return Err("new slice count too large".into());
                        }
                        let mut vals = Vec::with_capacity(count);
                        for _ in 0..count {
                            vals.push(self.default_val(&elem_ty)?);
                        }
                        Ok(make(vals))
                    }
                }
            }
            Ty::Array(len, item) => {
                if let ExprKind::List(values) = &args[1].kind {
                    let mut vals = Vec::with_capacity(values.len());
                    for value in values {
                        let raw = self.eval(value, env)?;
                        vals.push(self.coerce(raw, &self.expr_ty(value), item)?);
                    }
                    if vals.len() as u64 != *len {
                        return Err("fixed array initializer length mismatch".into());
                    }
                    Ok(Val::seq(vals))
                } else {
                    Err("fixed array initializer must be a list".into())
                }
            }
            _ => self.eval_new_product(expr, args, env),
        }
    }

    fn eval_new_product(
        &mut self,
        expr: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let ty = self.expr_ty(expr);
        let Ty::Named(name, type_args) = &ty else {
            return Err(format!("`new` needs an aggregate, found {ty}"));
        };
        let fields = self
            .product_fields(&ty)
            .ok_or_else(|| format!("`new` needs a product, found {ty}"))?;
        let mut provided: Vec<Option<&Expr>> = vec![None; fields.len()];
        if args.len() == 2 && matches!(args[1].kind, ExprKind::NamedFields(_)) {
            let ExprKind::NamedFields(named) = &args[1].kind else {
                unreachable!();
            };
            for (field, value) in named {
                let index = fields
                    .iter()
                    .position(|(name, _)| name == field)
                    .ok_or_else(|| format!("type {ty} has no field `{field}`"))?;
                provided[index] = Some(value);
            }
        } else {
            let given = &args[1..];
            let mut mapped = Vec::new();
            let mut by_name = !given.is_empty();
            for arg in given {
                let ExprKind::Name(field_name) = &arg.kind else {
                    by_name = false;
                    break;
                };
                let Some(index) = fields
                    .iter()
                    .position(|(field, _)| field == field_name)
                else {
                    by_name = false;
                    break;
                };
                if mapped.contains(&index) {
                    by_name = false;
                    break;
                }
                mapped.push(index);
            }
            if by_name {
                for (arg, index) in given.iter().zip(mapped) {
                    provided[index] = Some(arg);
                }
            } else {
                if given.len() > fields.len() {
                    return Err("too many initializer values".into());
                }
                for (index, arg) in given.iter().enumerate() {
                    provided[index] = Some(arg);
                }
            }
        }
        let mut vals = Vec::with_capacity(fields.len());
        for ((_, field_ty), given) in fields.iter().zip(provided) {
            let val = match given {
                Some(arg) => {
                    let raw = self.eval(arg, env)?;
                    self.coerce(raw, &self.expr_ty(arg), field_ty)?
                }
                None => self.default_val(field_ty)?,
            };
            vals.push(val);
        }
        Ok(Val::Product {
            name: name.clone(),
            args: type_args.clone(),
            fields: Rc::new(RefCell::new(vals)),
        })
    }

    fn eval_format_call(
        &mut self,
        expr: &Expr,
        name: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let mut out = Vec::new();
        let template = match &args[0].kind {
            _ if name != "format" || matches!(args[0].kind, ExprKind::Str(_)) => {
                Some(&args[0])
            }
            _ => None,
        };
        if let Some(Expr {
            kind: ExprKind::Str(_),
            ..
        }) = template
        {
            let ExprKind::Str(text) = &args[0].kind else {
                unreachable!();
            };
            let parts = parse_template(text)?;
            let mut next = 0usize;
            for part in parts {
                match part {
                    TemplatePart::Literal(text) => out.extend_from_slice(text.as_bytes()),
                    TemplatePart::Placeholder => {
                        let arg = args
                            .get(next + 1)
                            .ok_or("format template has too few arguments")?;
                        let val = self.eval(arg, env)?;
                        let ty = self.expr_ty(arg);
                        out.extend(self.format_val(&val, &ty)?);
                        next += 1;
                    }
                }
            }
            if next + 1 != args.len() {
                return Err("format template has too many arguments".into());
            }
        } else {
            if args.len() != 1 && name == "format" {
                return Err("format template must be a string literal".into());
            }
            if args.len() == 1 || name == "format" {
                let val = self.eval(&args[0], env)?;
                let ty = self.expr_ty(&args[0]);
                out.extend(self.format_val(&val, &ty)?);
            } else {
                return Err(format!("`{name}` needs a template or one argument"));
            }
        }
        if name == "format" {
            let seq = out
                .into_iter()
                .map(|b| Val::Int(IntVal::from_ty(&Ty::Int(Int::U8), b as i128)))
                .collect();
            return Ok(Val::seq(seq));
        }
        if name == "println" {
            out.push(b'\n');
        }
        self.out.extend(out);
        let _ = expr;
        Ok(Val::Void)
    }

    fn format_val(&self, val: &Val, ty: &Ty) -> Result<Vec<u8>, String> {
        match ty {
            Ty::Bool => Ok(if val.as_bool() { b"true".to_vec() } else { b"false".to_vec() }),
            Ty::Int(_) | Ty::IntLit => {
                let iv = val.as_int();
                if iv.signed {
                    Ok(iv.v.to_string().into_bytes())
                } else {
                    Ok((iv.v as u128).to_string().into_bytes())
                }
            }
            Ty::Float(_) => match val {
                Val::Float(f) => Ok(format_float(f.v).into_bytes()),
                _ => Err("expected float value".into()),
            },
            Ty::Slice(inner) | Ty::Growable(inner) | Ty::Array(_, inner)
                if matches!(**inner, Ty::Int(Int::U8)) =>
            {
                let n = seq_len(val);
                let mut out = Vec::with_capacity(n);
                for i in 0..n {
                    out.push(seq_get(val, i).as_int().v as u8);
                }
                Ok(out)
            }
            other => Err(format!("cannot format value of type {other}")),
        }
    }

    fn eval_numeric_builtin(
        &mut self,
        expr: &Expr,
        name: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let result_ty = normalize_scalar(&self.expr_ty(expr));
        let mut vals = Vec::with_capacity(args.len());
        for arg in args {
            let raw = self.eval(arg, env)?;
            vals.push(self.coerce(raw, &self.expr_ty(arg), &result_ty)?);
        }
        match name {
            "abs" => match &vals[0] {
                Val::Float(f) => Ok(Val::Float(FloatVal::new(
                    f.v.abs(),
                    matches!(result_ty, Ty::Float(Float::F32)),
                ))),
                Val::Int(i) => {
                    if i.v < 0 {
                        Ok(Val::Int(IntVal::from_ty(&result_ty, -i.v)))
                    } else {
                        Ok(Val::Int(*i))
                    }
                }
                _ => Err("abs needs numeric".into()),
            },
            "min" | "max" => {
                let take_left = match (&vals[0], &vals[1]) {
                    (Val::Float(a), Val::Float(b)) => {
                        if name == "min" { a.v < b.v } else { a.v > b.v }
                    }
                    (Val::Int(a), Val::Int(b)) => {
                        if name == "min" { a.v < b.v } else { a.v > b.v }
                    }
                    _ => return Err("min/max needs matching numbers".into()),
                };
                Ok(if take_left { vals[0].clone() } else { vals[1].clone() })
            }
            "clamp" => {
                let inner = self.minmax(false, &vals[2], &vals[0])?;
                self.minmax(true, &vals[1], &inner)
            }
            "mod" => {
                let (Val::Int(left), Val::Int(right)) = (&vals[0], &vals[1]) else {
                    return Err("mod needs integers".into());
                };
                if right.v == 0 {
                    return Err("division by zero".into());
                }
                if !left.signed || matches!(result_ty, Ty::Int(Int::U8 | Int::U16 | Int::U32 | Int::U64)) {
                    return Ok(Val::Int(IntVal::from_ty(
                        &result_ty,
                        left.v % right.v,
                    )));
                }
                let mut rem = left.v % right.v;
                if rem != 0 && ((rem < 0) != (right.v < 0)) {
                    rem += right.v;
                }
                Ok(Val::Int(IntVal::from_ty(&result_ty, rem)))
            }
            _ => Err(format!("unknown numeric builtin {name}")),
        }
    }

    fn minmax(&self, is_max: bool, left: &Val, right: &Val) -> Result<Val, String> {
        let take_left = match (left, right) {
            (Val::Float(a), Val::Float(b)) => if is_max { a.v > b.v } else { a.v < b.v },
            (Val::Int(a), Val::Int(b)) => if is_max { a.v > b.v } else { a.v < b.v },
            _ => return Err("min/max needs matching numbers".into()),
        };
        Ok(if take_left { left.clone() } else { right.clone() })
    }

    fn eval_len(
        &mut self,
        _expr: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let arg_ty = self.expr_ty(&args[0]);
        let val = self.eval(&args[0], env)?;
        let len = if self.table_args(&arg_ty).is_some() {
            match val {
                Val::Table(entries) => entries.borrow().len(),
                _ => return Err("len table on non-table".into()),
            }
        } else {
            seq_len(&val)
        };
        Ok(Val::Int(IntVal::from_ty(&Ty::Int(Int::U64), len as i128)))
    }

    fn eval_table_entries(
        &mut self,
        _expr: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let table_ty = self.expr_ty(&args[0]);
        let (key_ty, val_ty) = self
            .table_args(&table_ty)
            .ok_or("table-entries needs a table")?;
        let val = self.eval(&args[0], env)?;
        let Val::Table(entries) = val else {
            return Err("table-entries on non-table".into());
        };
        let mut out = Vec::new();
        for (key, value) in entries.borrow().iter() {
            out.push(Val::Product {
                name: "table-entry".into(),
                args: vec![key_ty.clone(), val_ty.clone()],
                fields: Rc::new(RefCell::new(vec![key.clone(), value.clone()])),
            });
        }
        Ok(Val::seq(out))
    }

    fn eval_arith(
        &mut self,
        expr: &Expr,
        name: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let ty = normalize_scalar(&self.expr_ty(expr));
        let mut vals = Vec::with_capacity(args.len());
        for arg in args {
            let raw = self.eval(arg, env)?;
            vals.push(self.coerce(raw, &self.expr_ty(arg), &ty)?);
        }
        let mut acc = vals.remove(0);
        for rhs in vals {
            acc = arith_step(name, &acc, &rhs, &ty)?;
        }
        Ok(acc)
    }

    fn eval_compare_call(
        &mut self,
        _expr: &Expr,
        name: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let mut values = Vec::with_capacity(args.len());
        let mut types = Vec::with_capacity(args.len());
        for arg in args {
            values.push(self.eval(arg, env)?);
            types.push(normalize_scalar(&self.expr_ty(arg)));
        }
        let mut result = true;
        for i in 1..args.len() {
            let ct = compare_type(&types[i - 1], &types[i]);
            let left = self.coerce(values[i - 1].clone(), &types[i - 1], &ct)?;
            let right = self.coerce(values[i].clone(), &types[i], &ct)?;
            if !compare_pair(name, &left, &right, &ct)? {
                result = false;
            }
        }
        Ok(Val::Bool(result))
    }

    fn eval_equality_call(
        &mut self,
        _expr: &Expr,
        name: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let mut values = Vec::with_capacity(args.len());
        let mut types = Vec::with_capacity(args.len());
        for arg in args {
            values.push(self.eval(arg, env)?);
            types.push(normalize_scalar(&self.expr_ty(arg)));
        }
        let mut result = true;
        for i in 1..args.len() {
            let ct = compare_type(&types[i - 1], &types[i]);
            let left = self.coerce(values[i - 1].clone(), &types[i - 1], &ct)?;
            let right = self.coerce(values[i].clone(), &types[i], &ct)?;
            if !compare_pair(name, &left, &right, &ct)? {
                result = false;
            }
        }
        Ok(Val::Bool(result))
    }

    fn eval_bool_call(
        &mut self,
        _expr: &Expr,
        name: &str,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        for (index, arg) in args.iter().enumerate() {
            let val = self.eval(arg, env)?;
            let truth = val.as_bool();
            let last = index + 1 == args.len();
            if !last {
                if name == "and" && !truth {
                    return Ok(Val::Bool(false));
                }
                if name == "or" && truth {
                    return Ok(Val::Bool(true));
                }
            } else {
                return Ok(Val::Bool(truth));
            }
        }
        Ok(Val::Bool(name == "and"))
    }

    fn eval_not(
        &mut self,
        _expr: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let val = self.eval(&args[0], env)?;
        Ok(Val::Bool(!val.as_bool()))
    }

    fn eval_append(
        &mut self,
        _expr: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let target = &args[0];
        let target_ty = self.expr_ty(target);
        let Ty::Growable(item) = target_ty else {
            return Err("append needs a growable slice".into());
        };
        let raw = self.eval(&args[1], env)?;
        let value = self.coerce(raw, &self.expr_ty(&args[1]), &item)?;
        self.append_value(target, value, &item, env)?;
        Ok(Val::Void)
    }

    fn eval_map(
        &mut self,
        expr: &Expr,
        args: &[Expr],
        env: &mut Env,
    ) -> Result<Val, String> {
        let result_ty = self.expr_ty(expr);
        let out_elem = match &result_ty {
            Ty::Slice(item) | Ty::Growable(item) => (**item).clone(),
            _ => return Err("map must return a slice".into()),
        };
        let slice_ty = self.expr_ty(&args[1]);
        let elem_ty = match &slice_ty {
            Ty::Slice(item) | Ty::Growable(item) => (**item).clone(),
            _ => return Err("map needs a slice".into()),
        };
        let callee = self.eval(&args[0], env)?;
        let slice = self.eval(&args[1], env)?;
        let (params, ret) = self.callable_sig(&callee)?;
        let param_ty = params
            .first()
            .cloned()
            .ok_or("map function needs one parameter")?;
        let mut out = Vec::new();
        for index in 0..seq_len(&slice) {
            let elem = seq_get(&slice, index);
            let arg = self.coerce(elem, &elem_ty, &param_ty)?;
            let value = self.call_value(callee.clone(), vec![arg], Some(&params), Some(&ret))?;
            out.push(self.coerce(value, &ret, &out_elem)?);
        }
        Ok(Val::seq(out))
    }

    fn fn_sig_tys(&self, name: &str) -> Option<(Vec<Ty>, Ty)> {
        let sig = self.checked.values.get(name)?.sig.as_ref()?;
        let params = sig
            .params
            .iter()
            .filter_map(|p| match p {
                ParamTy::Value(ty) => Some(ty.clone()),
                ParamTy::Type(_) => None,
            })
            .collect();
        Some((params, sig.ret.clone()))
    }

    fn callable_sig(&self, callee: &Val) -> Result<(Vec<Ty>, Ty), String> {
        match callee {
            Val::FnRef(name) => self
                .fn_sig_tys(name)
                .ok_or_else(|| format!("unknown function `{name}`")),
            Val::Closure(c) => match &c.ty {
                Ty::Closure(params, ret) | Ty::Fn(params, ret) => {
                    Ok((params.clone(), (**ret).clone()))
                }
                other => Err(format!("closure has non-function type {other}")),
            },
            _ => Err("callee is not callable".into()),
        }
    }

    fn call_value(
        &mut self,
        callee: Val,
        args: Vec<Val>,
        params: Option<&[Ty]>,
        ret_ty: Option<&Ty>,
    ) -> Result<Val, String> {
        let (default_params, default_ret) = self.callable_sig(&callee)?;
        let params = match params {
            Some(p) if !p.is_empty() => p,
            _ => &default_params,
        };
        let ret_ty = ret_ty.unwrap_or(&default_ret);
        let mut coerced = Vec::with_capacity(args.len());
        for (index, val) in args.into_iter().enumerate() {
            let from = params.get(index).cloned().unwrap_or(Ty::Unknown);
            let val = if matches!(from, Ty::Unknown) {
                val
            } else {
                self.coerce(val, &from, &from)?
            };
            coerced.push(val);
        }
        match callee {
            Val::FnRef(name) => self.call_user(&name, coerced, ret_ty),
            Val::Closure(closure) => self.call_closure(closure, coerced, ret_ty),
            other => Err(format!("value is not callable: {}", val_kind(&other))),
        }
    }

    fn call_user(
        &mut self,
        name: &str,
        vals: Vec<Val>,
        ret_ty: &Ty,
    ) -> Result<Val, String> {
        let Some(&(params, body)) = self.fns.get(name) else {
            return Err(format!("unknown function `{name}`"));
        };
        let names = self.value_param_names(name, params);
        if names.len() != vals.len() {
            return Err(format!(
                "`{name}` expects {} argument(s), got {}",
                names.len(),
                vals.len()
            ));
        }
        let mut frame = HashMap::new();
        for (name, val) in names.into_iter().zip(vals) {
            frame.insert(name, val);
        }
        let mut env: Env = vec![frame];
        self.depth += 1;
        if self.depth > 128 {
            self.depth -= 1;
            return Err("recursion too deep".into());
        }
        let result = self.eval_block_typed(body, &mut env, ret_ty);
        self.depth -= 1;
        self.finish_function_result(result, ret_ty)
    }

    fn value_param_names(&self, name: &str, params: &[Param]) -> Vec<String> {
        let sig = self
            .checked
            .values
            .get(name)
            .and_then(|v| v.sig.as_ref());
        if let Some(sig) = sig {
            if sig.params.len() == params.len() {
                return params
                    .iter()
                    .zip(sig.params.iter())
                    .filter_map(|(param, ty)| {
                        matches!(ty, ParamTy::Value(_)).then(|| param.name.clone())
                    })
                    .collect();
            }
        }
        params.iter().map(|p| p.name.clone()).collect()
    }

    fn call_closure(
        &mut self,
        closure: Rc<ClosureVal>,
        vals: Vec<Val>,
        ret_ty: &Ty,
    ) -> Result<Val, String> {
        if closure.params.len() != vals.len() {
            return Err("closure argument count mismatch".into());
        }
        let mut captured = HashMap::new();
        for (name, val) in &closure.captured {
            captured.insert(name.clone(), val.clone());
        }
        let mut frame = HashMap::new();
        for (param, val) in closure.params.iter().zip(vals) {
            frame.insert(param.name.clone(), val);
        }
        let mut env: Env = vec![captured, frame];
        self.depth += 1;
        if self.depth > 128 {
            self.depth -= 1;
            return Err("recursion too deep".into());
        }
        let result = self.eval_block_typed(&closure.body, &mut env, ret_ty);
        self.depth -= 1;
        self.finish_function_result(result, ret_ty)
    }

    fn finish_function_result(
        &mut self,
        result: Result<Val, String>,
        ret_ty: &Ty,
    ) -> Result<Val, String> {
        match result {
            Err(err) if err == FAIL_SENTINEL => {
                let (payload, err_ty) = self
                    .pending_fail
                    .take()
                    .ok_or("missing failure payload")?;
                let wrapped = self.wrap_fail(payload, &err_ty, ret_ty)?;
                Ok(Val::Variant {
                    name: "err".into(),
                    payload: Some(Box::new(wrapped)),
                })
            }
            other => other,
        }
    }

    fn wrap_fail(&self, payload: Val, err_ty: &Ty, ret_ty: &Ty) -> Result<Val, String> {
        let Ty::Result(_, current_err) = ret_ty else {
            return Err("`or fail` outside a result-returning function".into());
        };
        if &**current_err == err_ty {
            return Ok(payload);
        }
        let variants = self
            .variants_of(current_err)
            .ok_or_else(|| format!("error type {current_err} is not a union"))?;
        let Some((name, _)) = variants
            .into_iter()
            .find(|(_, payload_ty)| payload_ty.as_ref() == Some(err_ty))
        else {
            return Err(format!(
                "error type {err_ty} does not fit error union {current_err}"
            ));
        };
        Ok(Val::Variant {
            name,
            payload: Some(Box::new(payload)),
        })
    }
}

fn subst_ty(ty: &Ty, map: &HashMap<String, Ty>) -> Ty {
    match ty {
        Ty::Param(name) => map.get(name).cloned().unwrap_or_else(|| ty.clone()),
        Ty::Slice(item) => Ty::Slice(Box::new(subst_ty(item, map))),
        Ty::Growable(item) => Ty::Growable(Box::new(subst_ty(item, map))),
        Ty::Array(len, item) => Ty::Array(*len, Box::new(subst_ty(item, map))),
        Ty::Option(item) => Ty::Option(Box::new(subst_ty(item, map))),
        Ty::Result(ok, err) => Ty::Result(
            Box::new(subst_ty(ok, map)),
            Box::new(subst_ty(err, map)),
        ),
        Ty::Named(name, args) => Ty::Named(
            name.clone(),
            args.iter().map(|a| subst_ty(a, map)).collect(),
        ),
        Ty::Fn(params, ret) => Ty::Fn(
            params.iter().map(|p| subst_ty(p, map)).collect(),
            Box::new(subst_ty(ret, map)),
        ),
        Ty::Closure(params, ret) => Ty::Closure(
            params.iter().map(|p| subst_ty(p, map)).collect(),
            Box::new(subst_ty(ret, map)),
        ),
        _ => ty.clone(),
    }
}

fn normalize_scalar(ty: &Ty) -> Ty {
    match ty {
        Ty::IntLit => Ty::Int(Int::I32),
        other => other.clone(),
    }
}

fn is_scalar(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Bool
            | Ty::Int(_)
            | Ty::IntLit
            | Ty::Float(_)
            | Ty::Ptr
    )
}

fn convert_scalar(val: Val, from: &Ty, to: &Ty) -> Val {
    let from = normalize_scalar(from);
    let to = normalize_scalar(to);
    if from == to {
        return val;
    }
    if matches!(to, Ty::Bool) {
        let truth = match &val {
            Val::Float(f) => f.v != 0.0,
            Val::Bool(b) => *b,
            Val::Int(i) => i.v != 0,
            _ => false,
        };
        return Val::Bool(truth);
    }
    if matches!(to, Ty::Float(_)) {
        let v = match &val {
            Val::Float(f) => f.v,
            Val::Bool(b) => *b as u8 as f64,
            Val::Int(i) => i.v as f64,
            _ => 0.0,
        };
        return Val::Float(FloatVal::from_ty(&to, v));
    }
    if let Ty::Int(_) = to {
        let v = match &val {
            Val::Float(f) => f.v.trunc() as i128,
            Val::Bool(b) => *b as i128,
            Val::Int(i) => i.v,
            _ => 0,
        };
        return Val::Int(IntVal::from_ty(&to, v));
    }
    val
}

fn arith_step(name: &str, left: &Val, right: &Val, ty: &Ty) -> Result<Val, String> {
    match (left, right) {
        (Val::Float(a), Val::Float(b)) => {
            let v = match name {
                "+" => a.v + b.v,
                "-" => a.v - b.v,
                "*" => a.v * b.v,
                "/" => {
                    if b.v == 0.0 {
                        return Err("float division by zero".into());
                    }
                    a.v / b.v
                }
                "%" => return Err("float remainder is not supported".into()),
                _ => return Err(format!("unknown arithmetic {name}")),
            };
            let is_f32 = matches!(ty, Ty::Float(Float::F32));
            Ok(Val::Float(FloatVal::new(v, is_f32)))
        }
        (Val::Int(a), Val::Int(b)) => {
            let unsigned = matches!(
                ty,
                Ty::Int(Int::U8 | Int::U16 | Int::U32 | Int::U64)
            );
            let v = match name {
                "+" => a.v.wrapping_add(b.v),
                "-" => a.v.wrapping_sub(b.v),
                "*" => a.v.wrapping_mul(b.v),
                "/" => {
                    if b.v == 0 {
                        return Err("division by zero".into());
                    }
                    if unsigned {
                        ((a.v as u128) / (b.v as u128)) as i128
                    } else {
                        a.v / b.v
                    }
                }
                "%" => {
                    if b.v == 0 {
                        return Err("division by zero".into());
                    }
                    if unsigned {
                        ((a.v as u128) % (b.v as u128)) as i128
                    } else {
                        a.v % b.v
                    }
                }
                _ => return Err(format!("unknown arithmetic {name}")),
            };
            Ok(Val::Int(IntVal::from_ty(ty, v)))
        }
        (Val::Bool(a), Val::Bool(b)) => {
            let a = IntVal::from_ty(&Ty::Int(Int::I32), *a as i128);
            let b = IntVal::from_ty(&Ty::Int(Int::I32), *b as i128);
            arith_step(name, &Val::Int(a), &Val::Int(b), &Ty::Int(Int::I32))
        }
        _ => Err("arithmetic needs matching numeric values".into()),
    }
}

fn compare_type(left: &Ty, right: &Ty) -> Ty {
    let left = normalize_scalar(left);
    let right = normalize_scalar(right);
    if matches!(left, Ty::Float(_)) {
        return left;
    }
    if matches!(right, Ty::Float(_)) {
        return right;
    }
    if let (Ty::Int(a), Ty::Int(b)) = (&left, &right) {
        let a_bits = int_bits(*a);
        let b_bits = int_bits(*b);
        if a_bits >= b_bits {
            return left;
        }
        return right;
    }
    left
}

fn int_bits(int: Int) -> u32 {
    match int {
        Int::I8 | Int::U8 => 8,
        Int::I16 | Int::U16 => 16,
        Int::I32 | Int::U32 => 32,
        Int::I64 | Int::U64 => 64,
    }
}

fn compare_pair(name: &str, left: &Val, right: &Val, ty: &Ty) -> Result<bool, String> {
    let (ord, eq) = match (left, right) {
        (Val::Float(a), Val::Float(b)) => (
            a.v.partial_cmp(&b.v),
            a.v == b.v,
        ),
        (Val::Int(a), Val::Int(b)) => (a.v.partial_cmp(&b.v), a.v == b.v),
        (Val::Bool(a), Val::Bool(b)) => {
            (a.cmp(b).into(), a == b)
        }
        (a, b) => (None, value_identity(a, b)),
    };
    let _ = ty;
    Ok(match name {
        "=" | "<" | "<=" | ">" | ">=" => match name {
            "=" => eq,
            "<" => ord == Some(std::cmp::Ordering::Less),
            "<=" => matches!(
                ord,
                Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
            ),
            ">" => ord == Some(std::cmp::Ordering::Greater),
            ">=" => matches!(
                ord,
                Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
            ),
            _ => false,
        },
        "not=" => !eq,
        _ => return Err(format!("unknown comparison {name}")),
    })
}

fn value_identity(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (
            Val::Product {
                fields: fa,
                name: na,
                ..
            },
            Val::Product {
                fields: fb,
                name: nb,
                ..
            },
        ) => na == nb && Rc::ptr_eq(fa, fb),
        (Val::Table(a), Val::Table(b)) => Rc::ptr_eq(a, b),
        (Val::Seq { items: a, .. }, Val::Seq { items: b, .. }) => Rc::ptr_eq(a, b),
        (Val::Grow(a), Val::Grow(b)) => Rc::ptr_eq(a, b),
        (Val::Closure(a), Val::Closure(b)) => Rc::ptr_eq(a, b),
        (Val::FnRef(a), Val::FnRef(b)) => a == b,
        _ => false,
    }
}

fn val_kind(val: &Val) -> &'static str {
    match val {
        Val::Void => "void",
        Val::Bool(_) => "bool",
        Val::Int(_) => "int",
        Val::Float(_) => "float",
        Val::Seq { .. } => "slice",
        Val::Grow(_) => "growable",
        Val::Product { .. } => "product",
        Val::Variant { .. } => "variant",
        Val::Table(_) => "table",
        Val::FnRef(_) => "fn",
        Val::Closure(_) => "closure",
    }
}

fn bytes_text(val: &Val) -> String {
    let mut out = Vec::new();
    for i in 0..seq_len(val) {
        out.push(seq_get(val, i).as_int().v as u8);
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn match_pattern(pattern: &Pattern, val: &Val, out: &mut Vec<(String, Val)>) -> bool {
    match &pattern.kind {
        PatternKind::Wildcard => true,
        PatternKind::Bind(name) => {
            out.push((name.clone(), val.clone()));
            true
        }
        PatternKind::Variant { name, fields } => {
            let Val::Variant {
                name: found,
                payload,
            } = val
            else {
                return false;
            };
            if found != name {
                return false;
            }
            if fields.is_empty() {
                return true;
            }
            let Some(payload) = payload else {
                return false;
            };
            if fields.len() == 1 {
                return match_pattern(&fields[0], payload, out);
            }
            false
        }
    }
}
