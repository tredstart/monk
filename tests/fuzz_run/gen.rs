use std::fmt::Write as _;

pub const SOURCES: &[&str] = &[
    "literal",
    "named local",
    "new",
    "call result",
    "field",
    "index",
    "match binding",
    "if/or result",
];

pub const DESTS: &[&str] = &[
    "binding",
    "outer binding",
    "field",
    "element",
    "append",
    "payload",
    "constructor argument",
    "parameter field",
    "return",
    "capture",
    "table",
];

pub const CONTEXTS: &[&str] = &[
    "block",
    "loop",
    "region",
    "subregion",
    "using",
    "callee",
    "recursion",
];

pub const MOVES: &[&str] = &[
    "plain",
    "copy",
    "clone",
    "transmute",
    "transmute/deep",
    "escape",
    "escape/deep",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TyKind {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Bool,
    Str,
    IntSlice,
    Point,
    PairI32,
    OwnBox,
    UnionU,
    Color,
    OptionI32,
    ResultI32,
    GrowI32,
    ArrayI32,
    TableI32,
    FnI32,
}

pub const TYPES: &[TyKind] = &[
    TyKind::I8,
    TyKind::I16,
    TyKind::I32,
    TyKind::I64,
    TyKind::U8,
    TyKind::U16,
    TyKind::U32,
    TyKind::U64,
    TyKind::F32,
    TyKind::F64,
    TyKind::Bool,
    TyKind::Str,
    TyKind::IntSlice,
    TyKind::Point,
    TyKind::PairI32,
    TyKind::OwnBox,
    TyKind::UnionU,
    TyKind::Color,
    TyKind::OptionI32,
    TyKind::ResultI32,
    TyKind::GrowI32,
    TyKind::ArrayI32,
    TyKind::TableI32,
    TyKind::FnI32,
];

impl TyKind {
    pub fn label(self) -> &'static str {
        match self {
            TyKind::I8 => "i8",
            TyKind::I16 => "i16",
            TyKind::I32 => "i32",
            TyKind::I64 => "i64",
            TyKind::U8 => "u8",
            TyKind::U16 => "u16",
            TyKind::U32 => "u32",
            TyKind::U64 => "u64",
            TyKind::F32 => "f32",
            TyKind::F64 => "f64",
            TyKind::Bool => "bool",
            TyKind::Str => "[]u8",
            TyKind::IntSlice => "[]i32",
            TyKind::Point => "point",
            TyKind::PairI32 => "(pair i32)",
            TyKind::OwnBox => "own-box",
            TyKind::UnionU => "u",
            TyKind::Color => "color",
            TyKind::OptionI32 => "(option i32)",
            TyKind::ResultI32 => "(result i32 err)",
            TyKind::GrowI32 => "[..]i32",
            TyKind::ArrayI32 => "[3]i32",
            TyKind::TableI32 => "(table i32 i32)",
            TyKind::FnI32 => "i32-fn",
        }
    }

    pub fn monk(self) -> &'static str {
        self.label()
    }

    fn cast_int(self) -> Option<&'static str> {
        match self {
            TyKind::I8 => Some("i8"),
            TyKind::I16 => Some("i16"),
            TyKind::I32 => None,
            TyKind::I64 => Some("i64"),
            TyKind::U8 => Some("u8"),
            TyKind::U16 => Some("u16"),
            TyKind::U32 => Some("u32"),
            TyKind::U64 => Some("u64"),
            _ => None,
        }
    }

    pub fn make_name(self) -> &'static str {
        match self {
            TyKind::I8 => "mk-i8",
            TyKind::I16 => "mk-i16",
            TyKind::I32 => "mk-i32",
            TyKind::I64 => "mk-i64",
            TyKind::U8 => "mk-u8",
            TyKind::U16 => "mk-u16",
            TyKind::U32 => "mk-u32",
            TyKind::U64 => "mk-u64",
            TyKind::F32 => "mk-f32",
            TyKind::F64 => "mk-f64",
            TyKind::Bool => "mk-bool",
            TyKind::Str => "mk-str",
            TyKind::IntSlice => "mk-slice",
            TyKind::Point => "mk-point",
            TyKind::PairI32 => "mk-pair",
            TyKind::OwnBox => "mk-own-box",
            TyKind::UnionU => "mk-union",
            TyKind::Color => "mk-color",
            TyKind::OptionI32 => "mk-opt",
            TyKind::ResultI32 => "mk-res",
            TyKind::GrowI32 => "mk-grow",
            TyKind::ArrayI32 => "mk-array",
            TyKind::TableI32 => "mk-table",
            TyKind::FnI32 => "mk-fn",
        }
    }

    pub fn make(self, seed: &str) -> String {
        format!("({} {})", self.make_name(), seed)
    }

    pub fn literal(self, seed: &str) -> String {
        match self {
            TyKind::I8 | TyKind::I16 | TyKind::I64 | TyKind::U8 | TyKind::U16
            | TyKind::U32 | TyKind::U64 => {
                format!("(as {} (+ {} 5))", self.cast_int().unwrap(), seed)
            }
            TyKind::I32 => format!("(+ {} 5)", seed),
            TyKind::F32 => format!("(as f32 (+ (as f64 {}) 3.5))", seed),
            TyKind::F64 => format!("(+ (as f64 {}) 4.5)", seed),
            TyKind::Bool => "true".to_string(),
            TyKind::Str => "\"xyz\"".to_string(),
            TyKind::IntSlice => {
                format!("[(+ {s} 2) (+ {s} 3) (+ {s} 4)]", s = seed)
            }
            TyKind::Point => format!("(point (+ {} 2) (+ {} 3))", seed, seed),
            TyKind::PairI32 => format!("(pair (+ {} 2) (+ {} 3))", seed, seed),
            TyKind::OwnBox => {
                format!(
                    "(new own-box (+ {s} 2) (point (+ {s} 2) (+ {s} 3)))",
                    s = seed
                )
            }
            TyKind::UnionU => format!("(.vi (+ {} 2))", seed),
            TyKind::Color => "(.blue)".to_string(),
            TyKind::OptionI32 => format!("(.some (+ {} 2))", seed),
            TyKind::ResultI32 => format!("(.ok (+ {} 3))", seed),
            TyKind::GrowI32 => {
                format!("(new [..]i32 [(+ {s} 2) (+ {s} 3)])", s = seed)
            }
            TyKind::ArrayI32 => {
                format!("[(+ {s} 2) (+ {s} 3) (+ {s} 4)]", s = seed)
            }
            TyKind::TableI32 => format!("(mk-table (+ {} 1))", seed),
            TyKind::FnI32 => "add1".to_string(),
        }
    }

    pub fn default(self) -> String {
        match self {
            TyKind::Bool => "false".to_string(),
            TyKind::Str => "\"\"".to_string(),
            TyKind::FnI32 => "zero-fn".to_string(),
            TyKind::TableI32 => "(new (table i32 i32))".to_string(),
            _ => self.make("0"),
        }
    }

    pub fn new_expr(self, seed: &str) -> Option<String> {
        match self {
            TyKind::Point => Some(format!("(new point {s} (+ {s} 1))", s = seed)),
            TyKind::PairI32 => Some(format!("(new (pair i32) {s} (+ {s} 1))", s = seed)),
            TyKind::OwnBox => Some(format!(
                "(new own-box {s} (point {s} (+ {s} 1)))",
                s = seed
            )),
            TyKind::Str => Some("\"abc\"".to_string()),
            TyKind::IntSlice => Some(format!("(new []i32 [{s} (+ {s} 1)])", s = seed)),
            TyKind::GrowI32 => Some(format!("(new [..]i32 [{s} (+ {s} 1)])", s = seed)),
            TyKind::TableI32 => Some(format!("(mk-table {})", seed)),
            _ => None,
        }
    }

    pub fn score(self, expr: &str) -> String {
        match self {
            TyKind::Bool => format!("(score-bool {expr})"),
            TyKind::I8 | TyKind::I16 | TyKind::I32 | TyKind::I64 | TyKind::U8
            | TyKind::U16 | TyKind::U32 | TyKind::U64 | TyKind::F32 | TyKind::F64 => {
                format!("(as i64 {expr})")
            }
            TyKind::Str => format!("(score-str {expr})"),
            TyKind::IntSlice => format!("(score-slice {expr})"),
            TyKind::Point => format!("(score-point {expr})"),
            TyKind::PairI32 => format!("(score-pair {expr})"),
            TyKind::OwnBox => format!("(score-own-box {expr})"),
            TyKind::UnionU => format!("(score-union {expr})"),
            TyKind::Color => format!("(score-color {expr})"),
            TyKind::OptionI32 => format!("(score-opt {expr})"),
            TyKind::ResultI32 => format!("(score-res {expr})"),
            TyKind::GrowI32 => format!("(score-grow {expr})"),
            TyKind::ArrayI32 => format!("(score-array {expr})"),
            TyKind::TableI32 => format!("(score-table {expr})"),
            TyKind::FnI32 => format!("(score-fn {expr})"),
        }
    }

    fn slice_ty(self) -> String {
        format!("[]{}", self.monk())
    }

    fn grow_ty(self) -> String {
        format!("[..]{}", self.monk())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Literal,
    NamedLocal,
    New,
    CallResult,
    Field,
    Index,
    MatchBinding,
    IfOr,
}

impl Source {
    pub fn label(self) -> &'static str {
        SOURCES[self as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dest {
    Binding,
    OuterBinding,
    Field,
    Element,
    Append,
    Payload,
    Constructor,
    ParamField,
    Return,
    Capture,
    Table,
}

impl Dest {
    pub fn label(self) -> &'static str {
        DESTS[self as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    Block,
    Loop,
    Region,
    Subregion,
    Using,
    Callee,
    Recursion,
}

impl Context {
    pub fn label(self) -> &'static str {
        CONTEXTS[self as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Plain,
    Copy,
    Clone,
    Transmute,
    TransmuteDeep,
    Escape,
    EscapeDeep,
}

impl Move {
    pub fn label(self) -> &'static str {
        MOVES[self as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalleeArg {
    Stack,
    Dynamic,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub source: Source,
    pub dest: Dest,
    pub context: Context,
    pub ty: TyKind,
    pub mov: Move,
    pub seed: u32,
    pub callee_arg: CalleeArg,
}

#[derive(Clone, Debug)]
pub struct Case {
    pub src: String,
    pub source: &'static str,
    pub dest: &'static str,
    pub context: &'static str,
    pub ty: &'static str,
    pub mov: &'static str,
    pub tag: Option<&'static str>,
}

pub const PRELUDE: &str = r#"
type point =
  x i32
  y i32
end

type (cell t) =
  value t
end

type (wrap t) =
  value t
end

type (pair t) =
  first t
  second t
end

type (owning own-box) =
  n i32
  p point
end

union u =
  vi i32
  vp point
end

enum color =
  red
  blue
end

union err =
  bad i32
end

type i32-fn = fn i32 i32 end

--@ i32 i32
add1 x = (+ x 1) end

--@ i32 i32
zero-fn x = 0 end

--@ i32 i32
mk-i32 i = (+ i 7) end

--@ i32 i8
mk-i8 i = (as i8 (+ i 7)) end

--@ i32 i16
mk-i16 i = (as i16 (+ i 7)) end

--@ i32 i64
mk-i64 i = (as i64 (+ i 7)) end

--@ i32 u8
mk-u8 i = (as u8 (+ i 7)) end

--@ i32 u16
mk-u16 i = (as u16 (+ i 7)) end

--@ i32 u32
mk-u32 i = (as u32 (+ i 7)) end

--@ i32 u64
mk-u64 i = (as u64 (+ i 7)) end

--@ i32 f32
mk-f32 i = (as f32 (+ (as f64 i) 1.5)) end

--@ i32 f64
mk-f64 i = (+ (as f64 i) 2.5) end

--@ i32 bool
mk-bool i = (> i 0) end

--@ i32 []u8
mk-str i = "abc" end

--@ i32 []i32
mk-slice i = [i (+ i 1) (+ i 2)] end

--@ i32 point
mk-point i = (point i (+ i 1)) end

--@ i32 (pair i32)
mk-pair i = (pair i (+ i 1)) end

--@ i32 own-box
mk-own-box i = (new own-box i (point i (+ i 1))) end

--@ i32 u
mk-union i = (.vi (+ i 1)) end

--@ i32 color
mk-color i =
  if (> i 0)
    (.red)
  else
    (.blue)
  end
end

--@ i32 (option i32)
mk-opt i = (.some (+ i 1)) end

--@ i32 (result i32 err)
mk-res i = (.ok (+ i 2)) end

--@ i32 [..]i32
mk-grow i = (new [..]i32 [i (+ i 1)]) end

--@ i32 [3]i32
mk-array i = [i (+ i 1) (+ i 2)] end

--@ i32 (table i32 i32)
mk-table i =
  mut t := (new (table i32 i32))
  t[1] = (+ i 3)
  t
end

--@ i32 i32-fn
mk-fn i = add1 end

--@ []u8 i64
score-str s =
  mut t := 0
  mut i := 0
  while (< i (len s))
    t = (+ t (as i64 s[i]))
    i = (+ i 1)
  end
  t
end

--@ []i32 i64
score-slice s =
  mut t := (as i64 (len s))
  mut i := 0
  while (< i (len s))
    t = (+ t (as i64 s[i]))
    i = (+ i 1)
  end
  t
end

--@ [..]i32 i64
score-grow s =
  mut t := (as i64 (len s))
  mut i := 0
  while (< i (len s))
    t = (+ t (as i64 s[i]))
    i = (+ i 1)
  end
  t
end

--@ [3]i32 i64
score-array s =
  (+ (as i64 s[0]) (+ (as i64 s[1]) (as i64 s[2])))
end

--@ point i64
score-point p = (as i64 (+ (* 10 p.x) p.y)) end

--@ (pair i32) i64
score-pair p = (as i64 (+ (* 10 p.first) p.second)) end

--@ bool i64
score-bool b =
  if b
    1
  else
    0
  end
end

--@ (option i32) i64
score-opt o =
  match o
  .some x
    (+ (as i64 x) 100)
  .none
    -1
  end
end

--@ (result i32 err) i64
score-res r =
  match r
  .ok x
    (+ (as i64 x) 200)
  .err e
    match e
    .bad y
      (- 0 (as i64 y))
    end
  end
end

--@ color i64
score-color c =
  match c
  .red 1
  .blue 2
  end
end

--@ u i64
score-union v =
  match v
  .vi x
    (as i64 x)
  .vp p
    (score-point p)
  end
end

--@ own-box i64
score-own-box b = (+ (* 10 (as i64 b.n)) (score-point b.p)) end

--@ (table i32 i32) i64
score-table t =
  v := t[1] or -9
  (as i64 v)
end

--@ i32-fn i64
score-fn f = (as i64 (f 3)) end
"#;

#[derive(Default)]
struct Needs {
    cell: bool,
    wrap: bool,
}

enum Sink {
    Assign(String),
    Append(String),
    Table(String),
    Some(String),
    Wrap(String),
}

impl Sink {
    fn stmt(&self, moved: &str) -> String {
        match self {
            Sink::Assign(l) => format!("{l} = {moved}\n"),
            Sink::Append(l) => format!("(append {l} {moved})\n"),
            Sink::Table(l) => format!("{l}[1] = {moved}\n"),
            Sink::Some(l) => format!("{l} = (.some {moved})\n"),
            Sink::Wrap(l) => format!("{l} = (wrap {moved})\n"),
        }
    }
}

fn indent(text: &str, spaces: usize) -> String {
    let pad = " ".repeat(spaces);
    let mut out = String::new();
    for line in text.lines() {
        if line.is_empty() {
            out.push('\n');
        } else {
            let _ = writeln!(out, "{pad}{line}");
        }
    }
    out
}

fn source_decl(plan: &Plan, seed: &str, needs: &mut Needs) -> String {
    let ty = plan.ty;
    let (pre, expr) = match plan.source {
        Source::Literal => (String::new(), ty.literal(seed)),
        Source::NamedLocal => (format!("named-src := {}\n", ty.literal(seed)), "named-src".to_string()),
        Source::New => (
            String::new(),
            ty.new_expr(seed).unwrap_or_else(|| ty.make(seed)),
        ),
        Source::CallResult => (String::new(), ty.make(seed)),
        Source::Field => {
            needs.cell = true;
            (
                format!(
                    "--@ (cell {})\nsrc-holder := (new (cell {}) {})\n",
                    ty.monk(),
                    ty.monk(),
                    ty.make(seed)
                ),
                "src-holder.value".to_string(),
            )
        }
        Source::Index => (
            format!(
                "src-holder := (new []{} [{}])\n",
                ty.monk(),
                ty.make(seed)
            ),
            "src-holder[0]".to_string(),
        ),
        Source::MatchBinding => (
            String::new(),
            format!(
                "match (.some {})\n.some bound\n  bound\n.none\n  {}\nend",
                ty.make(seed),
                ty.default()
            ),
        ),
        Source::IfOr => {
            if plan.seed % 2 == 0 {
                (
                    String::new(),
                    format!(
                        "if true\n  {}\nelse\n  {}\nend",
                        ty.make(seed),
                        ty.default()
                    ),
                )
            } else {
                (
                    format!("opt-src := (.some {})\n", ty.make(seed)),
                    format!("opt-src or {}", ty.default()),
                )
            }
        }
    };
    format!("{pre}--@ {}\nsrc := {expr}\n", ty.monk())
}

fn moved(plan: &Plan, var: &str) -> String {
    match plan.mov {
        Move::Plain => var.to_string(),
        Move::Copy => format!("(copy {var} main)"),
        Move::Clone => format!("(clone {var} main)"),
        Move::Transmute => format!("(transmute {var} main)"),
        Move::TransmuteDeep => format!("(transmute/deep {var} main)"),
        Move::Escape => format!("(escape {var})"),
        Move::EscapeDeep => format!("(escape/deep {var})"),
    }
}

struct SimpleDest {
    setup: String,
    sink: Sink,
    read_pre: String,
    read_expr: String,
}

fn simple_dest(plan: &Plan) -> Option<SimpleDest> {
    let ty = plan.ty;
    let t = ty.monk();
    let d = ty.default();
    match plan.dest {
        Dest::Binding => Some(SimpleDest {
            setup: format!("--@ {t}\nmut dst := {d}\n"),
            sink: Sink::Assign("dst".to_string()),
            read_pre: String::new(),
            read_expr: "dst".to_string(),
        }),
        Dest::OuterBinding => Some(SimpleDest {
            setup: format!("--@ {t}\nmut dst := {d}\n"),
            sink: Sink::Assign("dst".to_string()),
            read_pre: String::new(),
            read_expr: "dst".to_string(),
        }),
        Dest::Field => Some(SimpleDest {
            setup: format!("--@ (cell {t})\nmut dst-holder := (new (cell {t}) {d})\n"),
            sink: Sink::Assign("dst-holder.value".to_string()),
            read_pre: String::new(),
            read_expr: "dst-holder.value".to_string(),
        }),
        Dest::Element => Some(SimpleDest {
            setup: format!("--@ []{t}\nmut dst-arr := (new []{t} [{d}])\n"),
            sink: Sink::Assign("dst-arr[0]".to_string()),
            read_pre: String::new(),
            read_expr: "dst-arr[0]".to_string(),
        }),
        Dest::Append => Some(SimpleDest {
            setup: format!("--@ [..]{t}\nmut dst-xs := (new [..]{t} [{d}])\n"),
            sink: Sink::Append("dst-xs".to_string()),
            read_pre: String::new(),
            read_expr: "dst-xs[1]".to_string(),
        }),
        Dest::Payload => Some(SimpleDest {
            setup: format!(
                "--@ (cell (option {t}))\nmut dst-holder := (new (cell (option {t})) .none)\n"
            ),
            sink: Sink::Some("dst-holder.value".to_string()),
            read_pre: format!(
                "--@ {t}\ndst-val := match dst-holder.value\n  .some dst-payload\n    dst-payload\n  .none\n    {d}\nend\n"
            ),
            read_expr: "dst-val".to_string(),
        }),
        Dest::Constructor => Some(SimpleDest {
            setup: format!(
                "--@ (cell (wrap {t}))\nmut dst-holder := (new (cell (wrap {t})) (wrap {d}))\n"
            ),
            sink: Sink::Wrap("dst-holder.value".to_string()),
            read_pre: String::new(),
            read_expr: "dst-holder.value.value".to_string(),
        }),
        Dest::Table => Some(SimpleDest {
            setup: format!("mut dst-tab := (new (table i32 {t}))\n"),
            sink: Sink::Table("dst-tab".to_string()),
            read_pre: format!("--@ {t}\ndst-val := dst-tab[1] or {d}\n"),
            read_expr: "dst-val".to_string(),
        }),
        Dest::ParamField | Dest::Return | Dest::Capture => None,
    }
}

fn inline_context(plan: &Plan, body: &str) -> String {
    match plan.context {
        Context::Block => format!("if true\n{}end\n", indent(body, 2)),
        Context::Loop => format!(
            "mut loop-i := 0\nwhile (< loop-i 1)\n{}  loop-i = (+ loop-i 1)\nend\n",
            indent(body, 2)
        ),
        Context::Region => format!("region scratch\n{}end\n", indent(body, 2)),
        Context::Subregion => format!("subregion scratch\n{}end\n", indent(body, 2)),
        Context::Using => format!(
            "ctx-owner := (new own-box 1 (point 1 2))\nusing ctx-owner\n{}end\n",
            indent(body, 2)
        ),
        Context::Callee | Context::Recursion => body.to_string(),
    }
}

fn source_and_sink(plan: &Plan, seed: &str, sink: &Sink) -> String {
    let mut needs = Needs::default();
    let decl = source_decl(plan, seed, &mut needs);
    let mv = moved(plan, "src");
    format!("{decl}{}", sink.stmt(&mv))
}

fn seed_text(plan: &Plan) -> String {
    (plan.seed % 9 + 1).to_string()
}

fn call_arg_setup(plan: &Plan) -> String {
    let t = plan.ty.monk();
    let d = plan.ty.default();
    match plan.callee_arg {
        CalleeArg::Dynamic => format!(
            "--@ (cell {t})\nmut case-arg := (new (cell {t}) {d})\n"
        ),
        CalleeArg::Stack => format!("--@ (cell {t})\ncase-arg := (cell {d})\n"),
    }
}

fn produced_helper(plan: &Plan, seed: &str, helper_ty: &str) -> (String, String) {
    let mut needs = Needs::default();
    let decl = source_decl(plan, seed, &mut needs);
    let mv = moved(plan, "src");
    match plan.context {
        Context::Callee => {
            let helper = format!(
                "--@ (cell {helper_ty}) {helper_ty}\ncase-helper dummy-arg =\n{}  {mv}\nend\n",
                indent(&decl, 2)
            );
            (helper, "(case-helper case-arg)".to_string())
        }
        Context::Recursion => {
            let helper = format!(
                "--@ i32 {helper_ty}\ncase-helper n =\n  if (> n 0)\n    (case-helper (- n 1))\n  else\n{}    {mv}\n  end\nend\n",
                indent(&decl, 4)
            );
            (helper, "(case-helper 1)".to_string())
        }
        _ => unreachable!(),
    }
}

fn build_simple_inline(plan: &Plan, seed: &str) -> String {
    let dest = simple_dest(plan).expect("simple dest");
    let store = source_and_sink(plan, seed, &dest.sink);
    let ctx = inline_context(plan, &store);
    let read = format!(
        "{}(println \"{{}}\" {})\n",
        dest.read_pre,
        plan.ty.score(&dest.read_expr)
    );
    let body = format!("{}{}{}", dest.setup, ctx, read);
    if plan.dest == Dest::OuterBinding {
        format!("if true\n{}end\n", indent(&body, 2))
    } else {
        body
    }
}

fn build_produced(plan: &Plan, seed: &str) -> String {
    let dest = simple_dest(plan).expect("simple dest");
    let helper_ty = plan.ty.monk();
    let (helper, call) = produced_helper(plan, seed, helper_ty);
    let arg = if plan.context == Context::Callee {
        call_arg_setup(plan)
    } else {
        String::new()
    };
    let result = format!("--@ {helper_ty}\ncase-result := {call}\n");
    let store = dest.sink.stmt("case-result");
    let read = format!(
        "{}(println \"{{}}\" {})\n",
        dest.read_pre,
        plan.ty.score(&dest.read_expr)
    );
    let main_body = format!("{}{}{}{}{}", dest.setup, arg, result, store, read);
    let main_body = if plan.dest == Dest::OuterBinding {
        format!("if true\n{}end\n", indent(&main_body, 2))
    } else {
        main_body
    };
    let _ = helper;
    format!("{helper}main =\n{}end\n", indent(&main_body, 2))
}

fn build_param_field(plan: &Plan, seed: &str) -> String {
    let t = plan.ty.monk();
    let store = source_and_sink(plan, seed, &Sink::Assign("dst-param.value".to_string()));
    let (helper, call) = match plan.context {
        Context::Callee => (
            format!(
                "--@ (cell {t}) void\ncase-helper dst-param =\n{}end\n",
                indent(&store, 2)
            ),
            "(case-helper case-arg)".to_string(),
        ),
        Context::Recursion => (
            format!(
                "--@ (cell {t}) i32 void\ncase-helper dst-param n =\n  if (> n 0)\n    (case-helper dst-param (- n 1))\n  else\n{}  end\nend\n",
                indent(&store, 4)
            ),
            "(case-helper case-arg 1)".to_string(),
        ),
        _ => {
            let ctx = inline_context(plan, &store);
            (
                format!(
                    "--@ (cell {t}) void\ncase-helper dst-param =\n{}end\n",
                    indent(&ctx, 2)
                ),
                "(case-helper case-arg)".to_string(),
            )
        }
    };
    let arg = call_arg_setup(plan);
    let main_body = format!(
        "{arg}{call}\n(println \"{{}}\" {})\n",
        plan.ty.score("case-arg.value")
    );
    format!("{helper}main =\n{}end\n", indent(&main_body, 2))
}

fn build_return(plan: &Plan, seed: &str) -> String {
    let t = plan.ty.monk();
    let (helper, arg, call) = match plan.context {
        Context::Callee => {
            let mut needs = Needs::default();
            let decl = source_decl(plan, seed, &mut needs);
            let mv = moved(plan, "src");
            let h = format!(
                "--@ (cell {t}) {t}\ncase-helper dummy-arg =\n{}  {mv}\nend\n",
                indent(&decl, 2)
            );
            (h, call_arg_setup(plan), "(case-helper case-arg)".to_string())
        }
        Context::Recursion => {
            let mut needs = Needs::default();
            let decl = source_decl(plan, seed, &mut needs);
            let mv = moved(plan, "src");
            let h = format!(
                "--@ i32 {t}\ncase-helper n =\n  if (> n 0)\n    (case-helper (- n 1))\n  else\n{}    {mv}\n  end\nend\n",
                indent(&decl, 4)
            );
            (h, String::new(), "(case-helper 1)".to_string())
        }
        _ => {
            let store = source_and_sink(plan, seed, &Sink::Assign("out".to_string()));
            let ctx = inline_context(plan, &store);
            let h = format!(
                "--@ {t}\ncase-helper =\n  --@ {t}\n  mut out := {}\n{}  out\nend\n",
                plan.ty.default(),
                indent(&ctx, 2)
            );
            (h, String::new(), "(case-helper)".to_string())
        }
    };
    let main_body = format!(
        "{arg}--@ {t}\ncase-result := {call}\n(println \"{{}}\" {})\n",
        plan.ty.score("case-result")
    );
    format!("{helper}main =\n{}end\n", indent(&main_body, 2))
}

fn build_capture(plan: &Plan, seed: &str) -> String {
    let t = plan.ty.monk();
    let d = plan.ty.default();
    match plan.context {
        Context::Callee | Context::Recursion => {
            let (helper, call) = produced_helper(plan, seed, t);
            let arg = if plan.context == Context::Callee {
                call_arg_setup(plan)
            } else {
                String::new()
            };
            let main_body = format!(
                "{arg}--@ {t}\ncase-result := {call}\ncap-dummy := {d}\nmut cap := (fn = cap-dummy end)\ncap = (fn = case-result end)\n--@ {t}\ndst := (cap)\n(println \"{{}}\" {})\n",
                plan.ty.score("dst")
            );
            format!("{helper}main =\n{}end\n", indent(&main_body, 2))
        }
        _ => {
            let store = source_and_sink(plan, seed, &Sink::Assign("dst-holder.value".to_string()));
            let ctx = inline_context(plan, &store);
            let main_body = format!(
                "--@ (cell {t})\nmut dst-holder := (new (cell {t}) {d})\n{ctx}--@ {t}\ndst-val := dst-holder.value\ncap-dummy := dst-val\nmut cap := (fn = cap-dummy end)\ncap = (fn = dst-val end)\n--@ {t}\ndst := (cap)\n(println \"{{}}\" {})\n",
                plan.ty.score("dst")
            );
            format!("main =\n{}end\n", indent(&main_body, 2))
        }
    }
}

pub fn generate(plan: &Plan) -> String {
    let seed = seed_text(plan);
    let body = match plan.dest {
        Dest::ParamField => build_param_field(plan, &seed),
        Dest::Return => build_return(plan, &seed),
        Dest::Capture => build_capture(plan, &seed),
        _ => match plan.context {
            Context::Callee | Context::Recursion => build_produced(plan, &seed),
            _ => {
                let main_body = build_simple_inline(plan, &seed);
                format!("main =\n{}end\n", indent(&main_body, 2))
            }
        },
    };
    format!("{PRELUDE}\n{body}")
}

pub fn special_cases() -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let loop_append = r#"
type box2 =
  xs [..]point
end

--@ i32 point
bug-mk i =
  (point i i)
end

main =
  mut b := (new box2)
  mut i := 0
  while (< i 3)
    x := (bug-mk i)
    (append b.xs x)
    i = (+ i 1)
  end
  (println "{} {}" (len b.xs) (score-point b.xs[2]))
end
"#;
    out.push((
        "task2-fresh-call-loop-append",
        format!("{PRELUDE}\n{loop_append}"),
    ));

    let bound_param = r#"
type box =
  p point
end

--@ i32 point
bug-mk i =
  (point i i)
end

--@ box void
bug-stash b =
  x := (bug-mk 1)
  b.p = x
end

main =
  mut b := (new box (point 0 0))
  (bug-stash b)
  (println "{}" (score-point b.p))
end
"#;
    out.push((
        "task2-bound-call-result-param-field",
        format!("{PRELUDE}\n{bound_param}"),
    ));

    let stack_param = r#"
type box =
  p point
end

--@ i32 point
bug-mk i =
  (point i i)
end

--@ box void
bug-stash b =
  b.p = (bug-mk 1)
end

main =
  b := (box (point 0 0))
  (bug-stash b)
  (println "{}" (score-point b.p))
end
"#;
    out.push((
        "task2-direct-call-result-stack-param-field",
        format!("{PRELUDE}\n{stack_param}"),
    ));
    out
}

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

fn pick<T: Copy>(rng: &mut Rng, all: &[T]) -> T {
    all[rng.below(all.len())]
}

pub fn random_plan(rng: &mut Rng, seed: u64) -> Plan {
    let source = pick(
        rng,
        &[
            Source::Literal,
            Source::NamedLocal,
            Source::New,
            Source::CallResult,
            Source::Field,
            Source::Index,
            Source::MatchBinding,
            Source::IfOr,
        ],
    );
    let dest = pick(
        rng,
        &[
            Dest::Binding,
            Dest::OuterBinding,
            Dest::Field,
            Dest::Element,
            Dest::Append,
            Dest::Payload,
            Dest::Constructor,
            Dest::ParamField,
            Dest::Return,
            Dest::Capture,
            Dest::Table,
        ],
    );
    let context = pick(
        rng,
        &[
            Context::Block,
            Context::Loop,
            Context::Region,
            Context::Subregion,
            Context::Using,
            Context::Callee,
            Context::Recursion,
        ],
    );
    let ty = pick(rng, TYPES);
    let mov = pick(
        rng,
        &[
            Move::Plain,
            Move::Copy,
            Move::Clone,
            Move::Transmute,
            Move::TransmuteDeep,
            Move::Escape,
            Move::EscapeDeep,
        ],
    );
    let callee_arg = if rng.below(2) == 0 {
        CalleeArg::Stack
    } else {
        CalleeArg::Dynamic
    };
    Plan {
        source,
        dest,
        context,
        ty,
        mov,
        seed: seed as u32,
        callee_arg,
    }
}

pub fn curated_cases() -> Vec<Plan> {
    let mut out = Vec::new();
    let base = |source, dest, context, ty, mov, callee_arg| Plan {
        source,
        dest,
        context,
        ty,
        mov,
        seed: 3,
        callee_arg,
    };
    for source in [
        Source::Literal,
        Source::NamedLocal,
        Source::New,
        Source::CallResult,
        Source::Field,
        Source::Index,
        Source::MatchBinding,
        Source::IfOr,
    ] {
        out.push(base(
            source,
            Dest::Binding,
            Context::Block,
            TyKind::I32,
            Move::Plain,
            CalleeArg::Dynamic,
        ));
    }
    for dest in [
        Dest::Binding,
        Dest::OuterBinding,
        Dest::Field,
        Dest::Element,
        Dest::Append,
        Dest::Payload,
        Dest::Constructor,
        Dest::ParamField,
        Dest::Return,
        Dest::Capture,
        Dest::Table,
    ] {
        out.push(base(
            Source::Literal,
            dest,
            Context::Block,
            TyKind::I32,
            Move::Plain,
            CalleeArg::Dynamic,
        ));
    }
    for context in [
        Context::Block,
        Context::Loop,
        Context::Region,
        Context::Subregion,
        Context::Using,
        Context::Callee,
        Context::Recursion,
    ] {
        out.push(base(
            Source::Literal,
            Dest::Binding,
            context,
            TyKind::I32,
            Move::Plain,
            CalleeArg::Dynamic,
        ));
    }
    for ty in TYPES {
        for (source, dest, context, mov, arg) in [
            (Source::Literal, Dest::Field, Context::Block, Move::Clone, CalleeArg::Dynamic),
            (Source::CallResult, Dest::Field, Context::Block, Move::Copy, CalleeArg::Dynamic),
            (Source::Literal, Dest::Binding, Context::Callee, Move::Plain, CalleeArg::Dynamic),
            (Source::Literal, Dest::Element, Context::Block, Move::Clone, CalleeArg::Dynamic),
            (Source::Literal, Dest::Table, Context::Block, Move::Clone, CalleeArg::Dynamic),
            (Source::Literal, Dest::Return, Context::Callee, Move::Plain, CalleeArg::Dynamic),
            (Source::Literal, Dest::Capture, Context::Block, Move::Clone, CalleeArg::Dynamic),
            (Source::Literal, Dest::ParamField, Context::Callee, Move::Clone, CalleeArg::Dynamic),
        ] {
            out.push(base(source, dest, context, *ty, mov, arg));
        }
    }
    for mov in [
        Move::Plain,
        Move::Copy,
        Move::Clone,
        Move::Transmute,
        Move::TransmuteDeep,
        Move::Escape,
        Move::EscapeDeep,
    ] {
        let (source, context, ty) = match mov {
            Move::Plain => (Source::CallResult, Context::Block, TyKind::I32),
            Move::Escape | Move::EscapeDeep => (Source::New, Context::Subregion, TyKind::Point),
            Move::Transmute | Move::TransmuteDeep => {
                (Source::CallResult, Context::Block, TyKind::Point)
            }
            Move::Copy | Move::Clone => (Source::CallResult, Context::Block, TyKind::Point),
        };
        out.push(base(
            source,
            Dest::Field,
            context,
            ty,
            mov,
            CalleeArg::Dynamic,
        ));
    }
    out.push(base(
        Source::Literal,
        Dest::ParamField,
        Context::Callee,
        TyKind::I32,
        Move::Plain,
        CalleeArg::Dynamic,
    ));
    out.push(base(
        Source::Literal,
        Dest::ParamField,
        Context::Callee,
        TyKind::I32,
        Move::Plain,
        CalleeArg::Stack,
    ));
    out
}

pub fn plan_label(plan: &Plan) -> String {
    format!(
        "src={} dest={} ctx={} ty={} mov={} arg={}",
        plan.source.label(),
        plan.dest.label(),
        plan.context.label(),
        plan.ty.label(),
        plan.mov.label(),
        match plan.callee_arg {
            CalleeArg::Stack => "stack",
            CalleeArg::Dynamic => "dynamic",
        }
    )
}

pub fn random_plans(seed: u64, count: u64) -> Vec<Plan> {
    let mut rng = Rng::new(seed);
    (0..count)
        .map(|i| random_plan(&mut rng, seed.wrapping_add(i)))
        .collect()
}
