use crate::span::Span;

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub annotations: Vec<TypeExpr>,
    pub module: Option<String>,
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ItemKind {
    Import {
        path: String,
        alias: String,
    },
    Let {
        name: String,
        value: Expr,
    },
    Fn {
        name: String,
        params: Vec<Param>,
        body: Block,
    },
    Type {
        head: TypeHead,
        body: TypeBody,
    },
    Union {
        head: TypeHead,
        variants: Vec<Variant>,
    },
    Enum {
        head: TypeHead,
        variants: Vec<String>,
    },
    Extern {
        name: String,
        symbol: String,
        params: Vec<Param>,
    },
    Test {
        name: String,
        body: Block,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeHead {
    pub name: String,
    pub params: Vec<String>,
    pub owning: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeBody {
    Fields(Vec<Field>),
    Fn {
        params: Vec<TypeExpr>,
        ret: Box<TypeExpr>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub ty: TypeExpr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub name: String,
    pub payload: Option<TypeExpr>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub consume: bool,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeExpr {
    pub kind: TypeExprKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeExprKind {
    Name(String),
    Slice(Box<TypeExpr>),
    Growable(Box<TypeExpr>),
    Fixed { len: u64, elem: Box<TypeExpr> },
    Apply { name: String, args: Vec<TypeExpr> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    pub annotations: Vec<TypeExpr>,
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    Let {
        name: String,
        mutable: bool,
        value: Expr,
    },
    Assign {
        target: Expr,
        value: Expr,
    },
    Expr(Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Str(String),
    Char(char),
    Bool(bool),
    Null,
    Name(String),
    Field {
        target: Box<Expr>,
        name: String,
    },
    Variant {
        name: String,
        payload: Vec<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    ExternCall {
        name: String,
        args: Vec<Expr>,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    Slice {
        target: Box<Expr>,
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
    },
    Type(TypeExpr),
    NamedFields(Vec<(String, Expr)>),
    List(Vec<Expr>),
    Or {
        value: Box<Expr>,
        fallback: Box<Expr>,
    },
    Fail,
    If {
        branches: Vec<IfBranch>,
        otherwise: Option<Block>,
    },
    While {
        cond: Box<Expr>,
        body: Block,
    },
    Match {
        value: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Region {
        name: Option<String>,
        body: Block,
    },
    Subregion {
        name: Option<String>,
        body: Block,
    },
    Using {
        target: Box<Expr>,
        body: Block,
    },
    Fn {
        params: Vec<Param>,
        body: Block,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct IfBranch {
    pub cond: Expr,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PatternKind {
    Variant { name: String, fields: Vec<Pattern> },
    Bind(String),
    Wildcard,
}
