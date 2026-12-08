/// Parsed expression node.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Const(f64),
    /// Parameter reference.
    Param(String),
    /// `V(n)`
    V1(String),
    /// `V(n1, n2)`
    V2(String, String),
    Neg(Box<Node>),
    Plus(Box<Node>, Box<Node>),
    Minus(Box<Node>, Box<Node>),
    Times(Box<Node>, Box<Node>),
    Div(Box<Node>, Box<Node>),
    /// `^` / `**` (PTpower semantics).
    Pow(Box<Node>, Box<Node>),
    /// Comparison `a OP b`, desugared to `op0(a − b)` (contract).
    Cmp {
        op: CmpOp,
        a: Box<Node>,
        b: Box<Node>,
    },
    /// `a ? b : c` (right-assoc).
    Tern {
        c: Box<Node>,
        t: Box<Node>,
        e: Box<Node>,
    },
    /// `IF(c, t, e)` — only the taken branch is evaluated.
    If {
        c: Box<Node>,
        t: Box<Node>,
        e: Box<Node>,
    },
    /// Named function call.
    Func {
        name: String,
        args: Vec<Node>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
}
