//! Random-program fuzzer for Monk's lifetime checker.
//!
//! It generates small programs, keeps the ones the checker accepts, and runs
//! them on a simplified model of the region runtime. An accepted program that
//! touches a dead object or allocates into a checkpointed parent is a
//! counterexample, which is then shrunk.
//!
//!   cargo test --release --test fuzz -- --ignored --nocapture
//!
//! FUZZ_ITERS (default 200000), FUZZ_SEED (default 1).
//! FUZZ_RUN=1 also compiles and runs accepted programs with the real compiler
//! (needs `qbe` and `cc`) and reports where it disagrees with the model.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};

use monk::{check, parse};

// ---------------------------------------------------------------- program

type Var = usize;

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Next,
    Prev,
}

#[derive(Clone)]
enum Stmt {
    New(Var),
    NewList(Var),
    Set(Var, Field, Var),
    Clear(Var, Field),
    NewPoint(Var),
    SetPoint(Var, Var),
    FreshPoint(Var),
    Append(Var),
    Rename(Var),
    Load(Var, Field, Var, Vec<Stmt>),
    ListPush(Var, Var),
    ListLoad(Var, Var, Vec<Stmt>),
    Returned(Var, Var, Vec<Stmt>),
    Invalidate(Var),
    Clone(Var, Var),
    Block(bool, usize, Vec<Stmt>), // true = subregion
    Call(usize, Var, Var),
    Show(Var),
}

#[derive(Clone)]
struct Program {
    funcs: Vec<Vec<Stmt>>, // each takes two nodes, v0 and v1
    main: Vec<Stmt>,
}

// ---------------------------------------------------------------- generator

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

struct Gen<'a> {
    rng: &'a mut Rng,
    next_id: usize,
    budget: usize,
    callable: usize,
    in_main: bool,
    dead: HashSet<Var>,
}

impl Gen<'_> {
    fn id(&mut self) -> usize {
        self.next_id += 1;
        self.next_id
    }

    fn pick(&mut self, from: &[Var]) -> Option<Var> {
        let live: Vec<Var> = from
            .iter()
            .copied()
            .filter(|v| !self.dead.contains(v))
            .collect();
        (!live.is_empty()).then(|| live[self.rng.below(live.len())])
    }

    fn field(&mut self) -> Field {
        if self.rng.below(3) == 0 {
            Field::Prev
        } else {
            Field::Next
        }
    }

    fn body(
        &mut self,
        depth: usize,
        nodes: &mut Vec<Var>,
        lists: &mut Vec<Var>,
        points: &mut Vec<Var>,
    ) -> Vec<Stmt> {
        let mut out = Vec::new();
        let len = 1 + self.rng.below(if depth == 0 { 7 } else { 4 });
        for _ in 0..len {
            if self.budget == 0 {
                break;
            }
            self.budget -= 1;
            self.stmt(depth, nodes, lists, points, &mut out);
        }
        if out.is_empty() {
            let v = self.id();
            out.push(Stmt::New(v));
            nodes.push(v);
        }
        out
    }

    /// A nested body whose bindings go out of scope at its end.
    fn scoped(
        &mut self,
        depth: usize,
        nodes: &[Var],
        lists: &[Var],
        points: &[Var],
        extra: Option<Var>,
    ) -> Vec<Stmt> {
        let mut nodes = nodes.to_vec();
        nodes.extend(extra);
        self.body(
            depth + 1,
            &mut nodes,
            &mut lists.to_vec(),
            &mut points.to_vec(),
        )
    }

    fn stmt(
        &mut self,
        depth: usize,
        nodes: &mut Vec<Var>,
        lists: &mut Vec<Var>,
        points: &mut Vec<Var>,
        out: &mut Vec<Stmt>,
    ) {
        let choice = self.rng.below(24);
        let a = self.pick(nodes);
        let b = self.pick(nodes);
        let list = self.pick(lists);
        let point = self.pick(points);
        let (Some(a), Some(b)) = (a, b) else {
            let v = self.id();
            out.push(Stmt::New(v));
            nodes.push(v);
            return;
        };
        match choice {
            0..=2 => {
                let v = self.id();
                out.push(Stmt::New(v));
                nodes.push(v);
            }
            3..=5 => {
                let f = self.field();
                out.push(Stmt::Set(a, f, b));
            }
            6..=7 if point.is_some() => {
                let p = point.unwrap();
                out.push(Stmt::SetPoint(a, p));
            }
            8 => {
                let v = self.id();
                out.push(Stmt::NewPoint(v));
                points.push(v);
            }
            9 => {
                let f = self.field();
                out.push(if self.rng.below(2) == 0 {
                    Stmt::Clear(a, f)
                } else {
                    Stmt::Rename(a)
                });
            }
            10..=11 if depth < 3 => {
                let (f, m) = (self.field(), self.id());
                let body = self.scoped(depth, nodes, lists, points, Some(m));
                out.push(Stmt::Load(a, f, m, body));
            }
            12 if depth < 3 => {
                let m = self.id();
                let body = self.scoped(depth, nodes, lists, points, Some(m));
                out.push(Stmt::Returned(a, m, body));
            }
            13..=15 if depth < 3 => {
                let r = self.id();
                let body = self.scoped(depth, nodes, lists, points, None);
                out.push(Stmt::Block(self.rng.below(4) == 0, r, body));
                if self.in_main {
                    for v in nodes.iter().copied().filter(|v| !self.dead.contains(v)) {
                        out.push(Stmt::Show(v));
                    }
                }
            }
            16..=17 if self.callable > 0 => {
                out.push(Stmt::Call(self.rng.below(self.callable), a, b));
            }
            18 if self.in_main => match list {
                Some(l) => {
                    let v = self.id();
                    out.push(Stmt::ListPush(l, v));
                    nodes.push(v);
                }
                None => {
                    let l = self.id();
                    out.push(Stmt::NewList(l));
                    lists.push(l);
                }
            },
            19 if self.in_main && depth < 3 => {
                if let Some(l) = list {
                    let m = self.id();
                    let body = self.scoped(depth, nodes, lists, points, Some(m));
                    out.push(Stmt::ListLoad(l, m, body));
                }
            }
            20 if self.in_main => {
                let v = match list {
                    Some(l) if self.rng.below(2) == 0 => l,
                    _ => a,
                };
                out.push(Stmt::Invalidate(v));
                self.dead.insert(v);
            }
            21 if self.in_main => {
                let v = self.id();
                out.push(Stmt::Clone(v, a));
                nodes.push(v);
            }
            22 => out.push(Stmt::FreshPoint(a)),
            23 => out.push(Stmt::Append(a)),
            _ => out.push(Stmt::Show(a)),
        }
    }
}

fn generate(rng: &mut Rng) -> Program {
    let count = rng.below(3);
    let mut funcs = Vec::new();
    for index in 0..count {
        let mut g = Gen {
            rng: &mut *rng,
            next_id: 1, // v0 and v1 are the parameters
            budget: 5,
            callable: index,
            in_main: false,
            dead: HashSet::new(),
        };
        funcs.push(g.body(1, &mut vec![0, 1], &mut Vec::new(), &mut Vec::new()));
    }
    let mut g = Gen {
        rng,
        next_id: 1,
        budget: 16,
        callable: count,
        in_main: true,
        dead: HashSet::new(),
    };
    let main = g.body(0, &mut Vec::new(), &mut Vec::new(), &mut Vec::new());
    Program { funcs, main }
}

// ---------------------------------------------------------------- printer

const PRELUDE: &str = r#"type point =
  x i32
end

type node =
  name []u8
  pt point
  xs [..]i32
  next (option node)
  prev (option node)
end

type (owning list) =
  head (option node)
end

--@ node (option node)
next-of x =
  x.next
end

--@ node void
show x =
  (say x.name)
  (println "{}" x.pt.x)
  match x.next
  .some a
    (say a.name)
    match a.next
    .some b
      (say b.name)
    .none
      (say "-")
    end
  .none
    (say "-")
  end
  match x.prev
  .some c
    (say c.name)
    match c.prev
    .some d
      (say d.name)
    .none
      (say "-")
    end
  .none
    (say "-")
  end
end

--@ []u8 void
say x =
end
"#;

fn field_name(f: Field) -> &'static str {
    match f {
        Field::Next => "next",
        Field::Prev => "prev",
    }
}

fn line(out: &mut String, indent: usize, text: &str) {
    out.push_str(&"  ".repeat(indent));
    out.push_str(text);
    out.push('\n');
}

fn matched(out: &mut String, indent: usize, value: &str, bind: Var, body: &[Stmt]) {
    line(out, indent, &format!("match {value}"));
    line(out, indent, &format!(".some v{bind}"));
    print_body(out, indent + 1, body);
    line(out, indent, ".none");
    line(out, indent + 1, "(say \"-\")");
    line(out, indent, "end");
}

fn print_body(out: &mut String, n: usize, body: &[Stmt]) {
    if body.is_empty() {
        line(out, n, "(say \"-\")");
    }
    for stmt in body {
        match stmt {
            Stmt::New(v) => line(
                out,
                n,
                &format!("mut v{v} := (new node (.name \"v{v}\" .pt (new point 0)))"),
            ),
            Stmt::NewList(v) => line(out, n, &format!("mut v{v} := (list .none)")),
            Stmt::Set(a, f, b) => line(out, n, &format!("v{a}.{} = (.some v{b})", field_name(*f))),
            Stmt::Clear(a, f) => line(out, n, &format!("v{a}.{} = .none", field_name(*f))),
            Stmt::NewPoint(v) => line(out, n, &format!("mut v{v} := (new point {v})")),
            Stmt::SetPoint(a, b) => line(out, n, &format!("v{a}.pt = v{b}")),
            Stmt::FreshPoint(a) => line(out, n, &format!("v{a}.pt = (point 42)")),
            Stmt::Append(a) => line(out, n, &format!("(append v{a}.xs 1)")),
            Stmt::Rename(a) => line(out, n, &format!("v{a}.name = (new []u8 \"zz\")")),
            Stmt::Load(a, f, m, body) => {
                matched(out, n, &format!("v{a}.{}", field_name(*f)), *m, body)
            }
            Stmt::ListPush(l, v) => {
                line(out, n, &format!("using v{l}"));
                line(
                    out,
                    n + 1,
                    &format!("mut v{v} := (new node (.name \"v{v}\" .pt (new point 0)))"),
                );
                line(out, n + 1, &format!("v{l}.head = (.some v{v})"));
                line(out, n, "end");
            }
            Stmt::ListLoad(l, m, body) => matched(out, n, &format!("v{l}.head"), *m, body),
            Stmt::Returned(a, m, body) => matched(out, n, &format!("(next-of v{a})"), *m, body),
            Stmt::Invalidate(v) => line(out, n, &format!("(invalidate v{v})")),
            Stmt::Clone(v, src) => line(out, n, &format!("v{v} := (clone v{src} main)")),
            Stmt::Block(sub, r, body) => {
                let kind = if *sub { "subregion" } else { "region" };
                line(out, n, &format!("{kind} r{r}"));
                print_body(out, n + 1, body);
                line(out, n, "end");
            }
            Stmt::Call(f, a, b) => line(out, n, &format!("(f{f} v{a} v{b})")),
            Stmt::Show(v) => line(out, n, &format!("(show v{v})")),
        }
    }
}

fn calls(body: &[Stmt], out: &mut HashSet<usize>) {
    for stmt in body {
        if let Stmt::Call(f, ..) = stmt {
            out.insert(*f);
        }
        if let Some(inner) = inner(stmt) {
            calls(inner, out);
        }
    }
}

fn source(p: &Program) -> String {
    // Print only the functions that are reachable from main.
    let mut used = HashSet::new();
    calls(&p.main, &mut used);
    for index in (0..p.funcs.len()).rev() {
        if used.contains(&index) {
            calls(&p.funcs[index], &mut used);
        }
    }
    let mut out = PRELUDE.to_string();
    for (index, body) in p.funcs.iter().enumerate() {
        if used.contains(&index) {
            out.push_str(&format!("\n--@ node node void\nf{index} v0 v1 =\n"));
            print_body(&mut out, 1, body);
            out.push_str("end\n");
        }
    }
    out.push_str("\nmain =\n");
    print_body(&mut out, 1, &p.main);
    out.push_str("end\n");
    out
}

// ---------------------------------------------------------------- model

enum Data {
    Str,
    Point {
        x: i32,
    },
    Node {
        name: usize,
        pt: usize,
        next: Option<usize>,
        prev: Option<usize>,
    },
    List {
        head: Option<usize>,
        storage: usize,
    },
}

struct Obj {
    arena: usize,
    alive: bool,
    data: Data,
}

struct Model<'a> {
    funcs: &'a [Vec<Stmt>],
    heap: Vec<Obj>,
    arenas: Vec<Vec<usize>>,
    current: usize,
    // A subregion has its own logical lifetime but suspends its parent's arena.
    suspended: HashSet<usize>,
}

type Env = HashMap<Var, usize>;
type Run<T> = Result<T, &'static str>;

impl Model<'_> {
    fn arena(&mut self) -> usize {
        self.arenas.push(Vec::new());
        self.arenas.len() - 1
    }

    fn alloc(&mut self, data: Data) -> usize {
        self.heap.push(Obj {
            arena: self.current,
            alive: true,
            data,
        });
        let id = self.heap.len() - 1;
        self.arenas[self.current].push(id);
        id
    }

    fn check_target(&self, arena: usize) -> Run<()> {
        if self.suspended.contains(&arena) {
            return Err("allocation into a checkpointed arena");
        }
        Ok(())
    }

    fn point(&mut self, x: i32) -> usize {
        self.alloc(Data::Point { x })
    }

    fn node(&mut self) -> usize {
        let name = self.alloc(Data::Str);
        let pt = self.point(0);
        self.alloc(Data::Node {
            name,
            pt,
            next: None,
            prev: None,
        })
    }

    fn live(&mut self, id: usize) -> Run<&mut Data> {
        let obj = &mut self.heap[id];
        if !obj.alive {
            return Err("use of a dead handle");
        }
        Ok(&mut obj.data)
    }

    fn kill(&mut self, id: usize) {
        if !std::mem::replace(&mut self.heap[id].alive, false) {
            return;
        }
        if let Data::List { storage, .. } = self.heap[id].data {
            self.close(storage);
        }
    }

    fn close(&mut self, arena: usize) {
        for id in std::mem::take(&mut self.arenas[arena]) {
            self.kill(id);
        }
    }

    fn read(&mut self, id: usize, f: Field) -> Run<Option<usize>> {
        match self.live(id)? {
            Data::Node { next, prev, .. } => Ok(if f == Field::Next { *next } else { *prev }),
            _ => Err("model: not a node"),
        }
    }

    fn write(&mut self, id: usize, f: Field, value: Option<usize>) -> Run<()> {
        match self.live(id)? {
            Data::Node { next, prev, .. } => {
                *(if f == Field::Next { next } else { prev }) = value;
                Ok(())
            }
            _ => Err("model: not a node"),
        }
    }

    fn head(&mut self, id: usize) -> Run<&mut Option<usize>> {
        match self.live(id)? {
            Data::List { head, .. } => Ok(head),
            _ => Err("model: not a list"),
        }
    }

    fn puts(&mut self, id: usize) -> Run<()> {
        let &mut Data::Node { name, .. } = self.live(id)? else {
            return Err("model: not a node");
        };
        self.live(name).map(|_| ())
    }

    fn show(&mut self, id: usize) -> Run<()> {
        self.puts(id)?;
        let pt = match self.live(id)? {
            Data::Node { pt, .. } => *pt,
            _ => return Err("model: not a node"),
        };
        self.live(pt)?;
        for f in [Field::Next, Field::Prev] {
            if let Some(a) = self.read(id, f)? {
                self.puts(a)?;
                if let Some(b) = self.read(a, f)? {
                    self.puts(b)?;
                }
            }
        }
        Ok(())
    }

    fn clone_node(&mut self, id: usize, map: &mut HashMap<usize, usize>) -> Run<usize> {
        if let Some(new) = map.get(&id) {
            return Ok(*new);
        }
        self.puts(id)?;
        let pt = match self.live(id)? {
            Data::Node { pt, .. } => *pt,
            _ => return Err("model: not a node"),
        };
        let x = match self.live(pt)? {
            Data::Point { x } => *x,
            _ => return Err("model: not a point"),
        };
        let next = self.read(id, Field::Next)?;
        let prev = self.read(id, Field::Prev)?;
        let new = self.node();
        let new_pt = self.point(x);
        match self.live(new)? {
            Data::Node { pt, .. } => *pt = new_pt,
            _ => return Err("model: not a node"),
        }
        map.insert(id, new);
        for (f, old) in [(Field::Next, next), (Field::Prev, prev)] {
            if let Some(old) = old {
                let copy = self.clone_node(old, map)?;
                self.write(new, f, Some(copy))?;
            }
        }
        Ok(new)
    }

    fn bound(&mut self, target: Option<usize>, m: Var, body: &[Stmt], env: &mut Env) -> Run<()> {
        if let Some(target) = target {
            env.insert(m, target);
            self.body(body, env)?;
        }
        Ok(())
    }

    fn body(&mut self, body: &[Stmt], env: &mut Env) -> Run<()> {
        for stmt in body {
            let get = |env: &Env, v: &Var| env.get(v).copied().ok_or("model: unbound");
            match stmt {
                Stmt::New(v) => {
                    let id = self.node();
                    env.insert(*v, id);
                }
                Stmt::NewList(v) => {
                    let storage = self.arena();
                    let id = self.alloc(Data::List {
                        head: None,
                        storage,
                    });
                    env.insert(*v, id);
                }
                Stmt::Set(a, f, b) => {
                    let value = get(env, b)?;
                    self.write(get(env, a)?, *f, Some(value))?;
                }
                Stmt::Clear(a, f) => self.write(get(env, a)?, *f, None)?,
                Stmt::NewPoint(v) => {
                    let id = self.point(*v as i32);
                    env.insert(*v, id);
                }
                Stmt::SetPoint(a, b) => {
                    let value = get(env, b)?;
                    let node = get(env, a)?;
                    match self.live(node)? {
                        Data::Node { pt, .. } => *pt = value,
                        _ => return Err("model: not a node"),
                    }
                }
                Stmt::FreshPoint(a) | Stmt::Append(a) => {
                    let node = get(env, a)?;
                    self.live(node)?;
                    let arena = self.heap[node].arena;
                    self.check_target(arena)?;
                    // xs is never replaced, so growth targets the node's arena.
                    if matches!(stmt, Stmt::FreshPoint(_)) {
                        let outer = std::mem::replace(&mut self.current, arena);
                        let value = self.point(42);
                        self.current = outer;
                        match self.live(node)? {
                            Data::Node { pt, .. } => *pt = value,
                            _ => return Err("model: not a node"),
                        }
                    }
                }
                Stmt::Rename(a) => {
                    let new = self.alloc(Data::Str);
                    match self.live(get(env, a)?)? {
                        Data::Node { name, .. } => *name = new,
                        _ => return Err("model: not a node"),
                    }
                }
                Stmt::Load(a, f, m, inner) => {
                    let target = self.read(get(env, a)?, *f)?;
                    self.bound(target, *m, inner, env)?;
                }
                Stmt::Returned(a, m, inner) => {
                    let target = self.read(get(env, a)?, Field::Next)?;
                    self.bound(target, *m, inner, env)?;
                }
                Stmt::ListLoad(l, m, inner) => {
                    let target = *self.head(get(env, l)?)?;
                    self.bound(target, *m, inner, env)?;
                }
                Stmt::ListPush(l, v) => {
                    let list = get(env, l)?;
                    let &mut Data::List { storage, .. } = self.live(list)? else {
                        return Err("model: not a list");
                    };
                    let outer = std::mem::replace(&mut self.current, storage);
                    let id = self.node();
                    self.current = outer;
                    env.insert(*v, id);
                    *self.head(list)? = Some(id);
                }
                Stmt::Invalidate(v) => {
                    let id = get(env, v)?;
                    self.live(id)?;
                    self.kill(id);
                }
                Stmt::Clone(v, src) => {
                    self.check_target(0)?;
                    let src = get(env, src)?;
                    let outer = std::mem::replace(&mut self.current, 0);
                    let copy = self.clone_node(src, &mut HashMap::new());
                    self.current = outer;
                    env.insert(*v, copy?);
                }
                Stmt::Block(sub, _, inner) => {
                    let arena = self.arena();
                    let outer = std::mem::replace(&mut self.current, arena);
                    if *sub {
                        self.suspended.insert(outer);
                    }
                    self.body(inner, env)?;
                    if *sub {
                        self.suspended.remove(&outer);
                    }
                    self.current = outer;
                    self.close(arena);
                }
                Stmt::Call(f, a, b) => {
                    // The callee allocates in the caller's current arena.
                    let mut callee = Env::from([(0, get(env, a)?), (1, get(env, b)?)]);
                    let funcs = self.funcs;
                    self.body(&funcs[*f], &mut callee)?;
                }
                Stmt::Show(v) => self.show(get(env, v)?)?,
            }
        }
        Ok(())
    }
}

fn simulate(p: &Program) -> Run<()> {
    let mut model = Model {
        funcs: &p.funcs,
        heap: Vec::new(),
        arenas: vec![Vec::new()],
        current: 0,
        suspended: HashSet::new(),
    };
    model.body(&p.main, &mut Env::new())
}

// ---------------------------------------------------------------- oracle

#[derive(PartialEq)]
enum Verdict {
    Rejected,
    Sound,
    Unsound(&'static str),
}

fn judge(p: &Program) -> Verdict {
    let src = source(p);
    let parsed = match parse(&src) {
        Ok(parsed) => parsed,
        Err(errors) => panic!("generator bug, parse error {errors:?}\n{src}"),
    };
    match catch_unwind(AssertUnwindSafe(|| check(&parsed))) {
        Err(_) => Verdict::Unsound("checker panicked"),
        Ok(errors) if !errors.is_empty() => Verdict::Rejected,
        Ok(_) => match simulate(p) {
            Ok(()) => Verdict::Sound,
            Err(why) => Verdict::Unsound(why),
        },
    }
}

#[test]
fn model_and_checker_agree_on_checkpointed_destinations() {
    for stmt in [
        Stmt::Clone(3, 2),
        Stmt::FreshPoint(2),
        Stmt::Append(2),
        Stmt::Call(0, 2, 2),
    ] {
        for sub in [true, false] {
            let program = Program {
                funcs: vec![vec![Stmt::Append(0)]],
                main: vec![Stmt::New(2), Stmt::Block(sub, 1, vec![stmt.clone()])],
            };
            assert_eq!(simulate(&program).is_err(), sub);
            let expected = if sub {
                Verdict::Rejected
            } else {
                Verdict::Sound
            };
            assert!(judge(&program) == expected, "{}", source(&program));
        }
    }
}

// ---------------------------------------------------------------- shrinking

fn inner(stmt: &Stmt) -> Option<&Vec<Stmt>> {
    match stmt {
        Stmt::Load(.., b) | Stmt::ListLoad(.., b) | Stmt::Returned(.., b) | Stmt::Block(.., b) => {
            Some(b)
        }
        _ => None,
    }
}

fn inner_mut(stmt: &mut Stmt) -> Option<&mut Vec<Stmt>> {
    match stmt {
        Stmt::Load(.., b) | Stmt::ListLoad(.., b) | Stmt::Returned(.., b) | Stmt::Block(.., b) => {
            Some(b)
        }
        _ => None,
    }
}

/// Every way to delete one statement, or to replace a block with its contents.
fn edits(body: &[Stmt]) -> Vec<Vec<Stmt>> {
    let mut out = Vec::new();
    for (i, stmt) in body.iter().enumerate() {
        let mut removed = body.to_vec();
        removed.remove(i);
        out.push(removed);
        if let Some(children) = inner(stmt) {
            let mut hoisted = body.to_vec();
            hoisted.splice(i..=i, children.clone());
            out.push(hoisted);
            for smaller in edits(children) {
                let mut copy = body.to_vec();
                *inner_mut(&mut copy[i]).unwrap() = smaller;
                out.push(copy);
            }
        }
    }
    out
}

fn shrink(mut p: Program, why: &'static str) -> Program {
    loop {
        let mut candidates: Vec<Program> = edits(&p.main)
            .into_iter()
            .map(|main| Program {
                main,
                funcs: p.funcs.clone(),
            })
            .collect();
        for index in 0..p.funcs.len() {
            for body in edits(&p.funcs[index]) {
                let mut copy = p.clone();
                copy.funcs[index] = body;
                candidates.push(copy);
            }
        }
        match candidates
            .into_iter()
            .find(|c| judge(c) == Verdict::Unsound(why))
        {
            Some(smaller) => p = smaller,
            None => return p,
        }
    }
}

/// Which kinds of statement a counterexample needs. Used to group duplicates.
fn shape(p: &Program) -> String {
    fn walk(body: &[Stmt], in_fn: bool, out: &mut Vec<&'static str>) {
        for stmt in body {
            let kind = match stmt {
                Stmt::New(_) if in_fn => "alloc-in-callee",
                Stmt::NewPoint(_) if in_fn => "alloc-in-callee",
                Stmt::NewPoint(_) => "point",
                Stmt::SetPoint(..) => "point-store",
                Stmt::FreshPoint(..) => "fresh-store",
                Stmt::Append(..) => "append",
                Stmt::Rename(_) if in_fn => "alloc-in-callee",
                Stmt::Rename(_) => "rename",
                Stmt::Load(..) => "load",
                Stmt::ListPush(..) | Stmt::ListLoad(..) => "owned-storage",
                Stmt::Returned(..) => "returned",
                Stmt::Invalidate(_) => "invalidate",
                Stmt::Clone(..) => "clone",
                Stmt::Block(true, ..) => "subregion",
                Stmt::Block(..) => "region",
                Stmt::Call(..) => "call",
                _ => "",
            };
            if !kind.is_empty() && !out.contains(&kind) {
                out.push(kind);
            }
            if let Some(children) = inner(stmt) {
                walk(children, in_fn, out);
            }
        }
    }
    let mut kinds = Vec::new();
    walk(&p.main, false, &mut kinds);
    let mut used = HashSet::new();
    calls(&p.main, &mut used);
    for index in (0..p.funcs.len()).rev() {
        if used.contains(&index) {
            calls(&p.funcs[index], &mut used);
            walk(&p.funcs[index], true, &mut kinds);
        }
    }
    kinds.sort();
    kinds.join(" + ")
}

// ---------------------------------------------------------------- real runtime

/// Compiles and runs one program. `Ok(false)` means the binary crashed.
fn run_real(src: &str) -> Result<bool, String> {
    use std::process::Command;
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("fuzz-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("case.mk"), src).map_err(|e| e.to_string())?;
    let built = Command::new(env!("CARGO_BIN_EXE_monk"))
        .arg("case.mk")
        .current_dir(&dir)
        .env("MONK_HOME", env!("CARGO_MANIFEST_DIR"))
        .output()
        .map_err(|e| e.to_string())?;
    if !built.status.success() {
        return Err(String::from_utf8_lossy(&built.stderr).into_owned());
    }
    let ran = Command::new(dir.join("build/case"))
        .output()
        .map_err(|e| e.to_string())?;
    Ok(ran.status.success())
}

// ---------------------------------------------------------------- driver

fn env_number(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[test]
#[ignore = "fuzzer; run explicitly"]
fn fuzz() {
    let iters = env_number("FUZZ_ITERS", 200_000);
    let seed = env_number("FUZZ_SEED", 1);
    let real = env_number("FUZZ_RUN", 0) == 1;
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (mut accepted, mut unsound) = (0u64, 0u64);
    let mut found: BTreeMap<String, (u64, &str, String)> = BTreeMap::new();

    let shard = env_number("FUZZ_SHARD", 0);
    let shards = env_number("FUZZ_SHARDS", 1);

    for i in 0..iters {
        let program = generate(&mut rng);
        if i % shards != shard {
            continue;
        }
        let verdict = judge(&program);
        if verdict == Verdict::Rejected {
            continue;
        }
        accepted += 1;
        if real {
            let src = source(&program);
            match run_real(&src) {
                Err(error) => panic!("accepted but did not build:\n{error}\n{src}"),
                Ok(ran_ok) => assert_eq!(
                    ran_ok,
                    verdict == Verdict::Sound,
                    "model and real runtime disagree:\n{src}"
                ),
            }
        }
        if let Verdict::Unsound(why) = verdict {
            unsound += 1;
            // Shrinking is the slow part, so only shrink the first few hundred.
            if unsound <= 400 {
                let small = shrink(program, why);
                let text = source(&small).replace(PRELUDE, "");
                let entry = found.entry(shape(&small)).or_insert((0, why, text.clone()));
                entry.0 += 1;
                if text.len() < entry.2.len() {
                    entry.2 = text;
                }
            }
        }
    }

    println!("seed {seed}: {iters} programs, {accepted} accepted, {unsound} unsound");
    let mut groups: Vec<_> = found.iter().collect();
    groups.sort_by_key(|(_, (_, _, text))| text.len());
    for (kinds, (count, why, text)) in groups.iter().take(12) {
        println!("\n=== {why} [{kinds}] x{count}{text}");
    }
    println!("{} distinct shapes", groups.len());
    assert_eq!(unsound, 0, "checker accepted unsound programs");
}
