//! `VALUE={expr}` expression language for behavioral E/G sources (R3).
//!
//! The grammar, operator precedence, and function semantics follow the C
//! reference B-source/numparam dialect:
//!
//! - Precedence per `ngspice-ngspice/src/spicelib/parser/
//!   inpptree-parser.y:57-68`: ternary (right-assoc, loosest), `== !=`,
//!   comparisons `< > <= >=`, `+ -`, `* /`, unary `+ -`, `^` (tightest,
//!   left-assoc). `**` lexes as `^`.
//! - Function semantics per `ptfuncs.c` (PTdivide fudge, PTpower, PTpwr,
//!   PTlog, PTsqrt, PTexp clamps, PTsgn, PTatan, PTabs, PTlog10 = LN alias).
//! - Analytic derivatives per `inpptree.c:PTdifferentiate` (`:259-760`).
//! - The comparison operators desugar to the C `eq0/gt0/lt0/ge0/le0/ne0`
//!   idiom on `(a − b)` with derivative 0 (contract, `netlist-subset.md`).
//!
//! Node references are plain names (`V(n)`, `V(n1,n2)`); binding against
//! the global node set happens at evaluation through the caller. Parameter
//! names resolve through a supplied map. Deliberate divergences (PWRS on
//! negative input, `IF` native) are documented in the contract section.

use std::collections::HashMap;

/// PTfudge_factor (`ptfuncs.c:17`), used by PTdivide and PTpwr.
pub const PT_FUDGE: f64 = 1e-32;
/// PTlog(0) / PTlog10(0) return value (`ptfuncs.c:284-301`).
pub const NEG_INF: f64 = -1e99;
/// EXP clamp bound (`ptfuncs.c:269-278`).
const EXPARGMAX: f64 = 227.9559242;

/// An error in the expression: message text per the contract.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpressionError {
    pub msg: String,
}

impl std::fmt::Display for ExpressionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg)
    }
}

impl std::error::Error for ExpressionError {}

/// One token of the expression language.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    /// A number: the value, plus the raw source text (kept so numeric node
    /// names inside `V(...)` round-trip exactly, e.g. `V(7,0)`).
    Num(f64, String),
    /// A name: parameter or node reference (`V(...)`, `V(a,b)` are handled
    /// structurally; a bare name is a parameter reference). May contain
    /// `.` (chain-qualified subckt names, e.g. `x1.e`).
    Name(String),
    Plus,
    Minus,
    Times,
    Div,
    Pow,
    /// `==`, `!=`
    Eq,
    Ne,
    /// `<`, `>`, `<=`, `>=`
    Lt,
    Gt,
    Le,
    Ge,
    /// `?` `:`
    Quest,
    Colon,
    LParen,
    RParen,
    Comma,
}

fn tokenize(src: &str) -> Result<Vec<Token>, ExpressionError> {
    let b: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        let c = b[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || c == '.' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == '.') {
                i += 1;
            }
            // exponent: 1e3, 2E-4
            if i < b.len() && (b[i] == 'e' || b[i] == 'E') {
                let mut j = i + 1;
                if j < b.len() && (b[j] == '+' || b[j] == '-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                }
            }
            let text: String = b[start..i].iter().collect();
            match text.parse::<f64>() {
                Ok(v) => out.push(Token::Num(v, text)),
                Err(_) => {
                    return Err(ExpressionError {
                        msg: format!("malformed number '{}' in expression", text),
                    })
                }
            }
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            // `.` is part of a name: the chain-qualified names of subckt
            // expansion (`x1.e`) are a single token, as in C (the `V(...)`
            // capture `%*[^ \t,()]`, `inpptree.c:1544`/`:1561`, and the
            // bare-string scan stops only at `" \t()^+-*/,"`, `:1407`).
            let start = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_' || b[i] == '.') {
                i += 1;
            }
            out.push(Token::Name(b[start..i].iter().collect()));
            continue;
        }
        match c {
            '+' => {
                out.push(Token::Plus);
                i += 1;
            }
            '-' => {
                out.push(Token::Minus);
                i += 1;
            }
            '*' => {
                if i + 1 < b.len() && b[i + 1] == '*' {
                    // `**` lexes as `^` (contract)
                    out.push(Token::Pow);
                    i += 2;
                } else {
                    out.push(Token::Times);
                    i += 1;
                }
            }
            '/' => {
                out.push(Token::Div);
                i += 1;
            }
            '^' => {
                out.push(Token::Pow);
                i += 1;
            }
            '(' => {
                out.push(Token::LParen);
                i += 1;
            }
            ')' => {
                out.push(Token::RParen);
                i += 1;
            }
            ',' => {
                out.push(Token::Comma);
                i += 1;
            }
            '?' => {
                out.push(Token::Quest);
                i += 1;
            }
            ':' => {
                out.push(Token::Colon);
                i += 1;
            }
            '=' => {
                if i + 1 < b.len() && b[i + 1] == '=' {
                    out.push(Token::Eq);
                    i += 2;
                } else {
                    return Err(ExpressionError {
                        msg: "stray '=' in expression (use '==' for comparison)".into(),
                    });
                }
            }
            '!' => {
                if i + 1 < b.len() && b[i + 1] == '=' {
                    out.push(Token::Ne);
                    i += 2;
                } else {
                    return Err(ExpressionError {
                        msg: "stray '!' in expression (use '!=' for inequality)".into(),
                    });
                }
            }
            '<' => {
                if i + 1 < b.len() && b[i + 1] == '=' {
                    out.push(Token::Le);
                    i += 2;
                } else {
                    out.push(Token::Lt);
                    i += 1;
                }
            }
            '>' => {
                if i + 1 < b.len() && b[i + 1] == '=' {
                    out.push(Token::Ge);
                    i += 2;
                } else {
                    out.push(Token::Gt);
                    i += 1;
                }
            }
            // Braces are transparent inside `expr` (contract): `{name}`
            // resolves as the plain name `name`. The outer `VALUE={...}`
            // braces are stripped by the source parser before this.
            '{' | '}' => {
                i += 1;
            }
            other => {
                return Err(ExpressionError {
                    msg: format!("unexpected character '{}' in expression", other),
                })
            }
        }
    }
    Ok(out)
}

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

fn error<T>(msg: String) -> Result<T, ExpressionError> {
    Err(ExpressionError { msg })
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.toks.get(self.pos)
    }
    fn next(&mut self) -> Option<Token> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }
    fn expect(&mut self, t: Token) -> Result<(), ExpressionError> {
        if self.peek() == Some(&t) {
            self.pos += 1;
            Ok(())
        } else {
            error(format!("expected {:?} in expression", t))
        }
    }

    /// exp: ternary (right-assoc, loosest) over equality.
    fn exp(&mut self) -> Result<Node, ExpressionError> {
        let c = self.equality()?;
        if self.peek() == Some(&Token::Quest) {
            self.pos += 1;
            let t = self.exp()?;
            self.expect(Token::Colon)?;
            let e = self.exp()?;
            return Ok(Node::Tern {
                c: Box::new(c),
                t: Box::new(t),
                e: Box::new(e),
            });
        }
        Ok(c)
    }

    /// equality: `== !=`
    fn equality(&mut self) -> Result<Node, ExpressionError> {
        let mut a = self.comparison()?;
        loop {
            let op = match self.peek() {
                Some(Token::Eq) => CmpOp::Eq,
                Some(Token::Ne) => CmpOp::Ne,
                _ => break,
            };
            self.pos += 1;
            let b = self.comparison()?;
            a = Node::Cmp {
                op,
                a: Box::new(a),
                b: Box::new(b),
            };
        }
        Ok(a)
    }

    /// comparison: `< > <= >=` (bind tighter than `== !=`, contract).
    fn comparison(&mut self) -> Result<Node, ExpressionError> {
        let mut a = self.additive()?;
        loop {
            let op = match self.peek() {
                Some(Token::Lt) => CmpOp::Lt,
                Some(Token::Gt) => CmpOp::Gt,
                Some(Token::Le) => CmpOp::Le,
                Some(Token::Ge) => CmpOp::Ge,
                _ => break,
            };
            self.pos += 1;
            let b = self.additive()?;
            a = Node::Cmp {
                op,
                a: Box::new(a),
                b: Box::new(b),
            };
        }
        Ok(a)
    }

    /// additive: `+ -`
    fn additive(&mut self) -> Result<Node, ExpressionError> {
        let mut a = self.multiplicative()?;
        loop {
            let is_plus = match self.peek() {
                Some(Token::Plus) => true,
                Some(Token::Minus) => false,
                _ => break,
            };
            self.pos += 1;
            let b = self.multiplicative()?;
            a = if is_plus {
                Node::Plus(Box::new(a), Box::new(b))
            } else {
                Node::Minus(Box::new(a), Box::new(b))
            };
        }
        Ok(a)
    }

    /// multiplicative: `* /`
    fn multiplicative(&mut self) -> Result<Node, ExpressionError> {
        let mut a = self.unary()?;
        loop {
            let is_times = match self.peek() {
                Some(Token::Times) => true,
                Some(Token::Div) => false,
                _ => break,
            };
            self.pos += 1;
            let b = self.unary()?;
            a = if is_times {
                Node::Times(Box::new(a), Box::new(b))
            } else {
                Node::Div(Box::new(a), Box::new(b))
            };
        }
        Ok(a)
    }

    /// unary: `+ -` (binds tighter than `* /`, per `.y:67` NEG). A run of
    /// signs folds; the operand is a power expression.
    fn unary(&mut self) -> Result<Node, ExpressionError> {
        let mut neg = false;
        loop {
            match self.peek() {
                Some(Token::Plus) => self.pos += 1,
                Some(Token::Minus) => {
                    self.pos += 1;
                    neg = !neg;
                }
                _ => break,
            }
        }
        let n = self.pow()?;
        Ok(if neg { Node::Neg(Box::new(n)) } else { n })
    }

    /// power: `^` left-assoc, tightest (`.y:68`, `%left '^'`). Right
    /// operand rule from the yacc precedence resolution (`'-' exp %prec
    /// NEG`, `.y:98`, with NEG `.y:67` binding looser than `^`):
    /// - a unary sign on the right makes the operand a full pow chain
    ///   (`2^-3^2` → `2^(−(3^2))`);
    /// - without a sign the operand is a bare atom and the chain continues
    ///   left-assoc at this level (`2^3^2` → `(2^3)^2`).
    fn pow(&mut self) -> Result<Node, ExpressionError> {
        let mut a = self.atom()?;
        while self.peek() == Some(&Token::Pow) {
            self.pos += 1;
            let mut neg = false;
            let mut signed = false;
            loop {
                match self.peek() {
                    Some(Token::Plus) => self.pos += 1,
                    Some(Token::Minus) => {
                        self.pos += 1;
                        neg = !neg;
                        signed = true;
                    }
                    _ => break,
                }
            }
            let b = if signed { self.pow()? } else { self.atom()? };
            let b = if neg { Node::Neg(Box::new(b)) } else { b };
            a = Node::Pow(Box::new(a), Box::new(b));
        }
        Ok(a)
    }

    /// A `V(...)` argument: a single name token. Numeric tokens are legal —
    /// a numeric token in a node position is a node name (contract), and
    /// the raw text is kept so `V(7,0)` binds the node `7`, not `7.0`.
    fn node_arg(&mut self) -> Result<String, ExpressionError> {
        match self.next() {
            Some(Token::Name(n)) => Ok(n),
            Some(Token::Num(_, text)) => Ok(text),
            _ => error("V() argument must be a node name".into()),
        }
    }

    fn atom(&mut self) -> Result<Node, ExpressionError> {
        match self.next() {
            Some(Token::Num(v, _)) => Ok(Node::Const(v)),
            Some(Token::LParen) => {
                let e = self.exp()?;
                self.expect(Token::RParen)?;
                Ok(e)
            }
            Some(Token::Name(name)) => {
                // function call or V(n)/V(n1,n2) reference
                if self.peek() == Some(&Token::LParen) {
                    self.pos += 1;
                    let upper = name.to_ascii_uppercase();
                    if upper == "V" {
                        // V(n) / V(n1,n2): node names only, no expressions
                        let n1 = self.node_arg()?;
                        if self.peek() == Some(&Token::Comma) {
                            self.pos += 1;
                            let n2 = self.node_arg()?;
                            self.expect(Token::RParen)?;
                            return Ok(Node::V2(n1, n2));
                        }
                        self.expect(Token::RParen)?;
                        return Ok(Node::V1(n1));
                    }
                    let mut args = Vec::new();
                    if self.peek() != Some(&Token::RParen) {
                        loop {
                            args.push(self.exp()?);
                            if self.peek() == Some(&Token::Comma) {
                                self.pos += 1;
                                continue;
                            }
                            break;
                        }
                    }
                    self.expect(Token::RParen)?;
                    match upper.as_str() {
                        "POW" => {
                            if args.len() != 2 {
                                return error("pow takes 2 arguments".into());
                            }
                            return Ok(Node::Func {
                                name: "POW".into(),
                                args,
                            });
                        }
                        "LOG" | "LN" => {
                            if args.len() != 1 {
                                return error(format!("{} takes 1 argument", upper));
                            }
                            // keep the spelling as written (upper-cased) so
                            // error messages name the function the user typed
                            return Ok(Node::Func { name: upper, args });
                        }
                        "IF" => {
                            if args.len() != 3 {
                                return error("IF takes 3 arguments".into());
                            }
                            let mut args = args;
                            let c = args.remove(0);
                            let t = args.remove(0);
                            let e = args.remove(0);
                            return Ok(Node::If {
                                c: Box::new(c),
                                t: Box::new(t),
                                e: Box::new(e),
                            });
                        }
                        _ => {
                            return Ok(Node::Func { name: upper, args });
                        }
                    }
                }
                // constants: case-insensitive, shadow parameter names
                // (C `PT_mksnode`, `inpptree.c:1385-1396`; contract)
                match name.to_ascii_lowercase().as_str() {
                    "pi" => Ok(Node::Const(std::f64::consts::PI)),
                    "e" => Ok(Node::Const(std::f64::consts::E)),
                    _ => Ok(Node::Param(name)),
                }
            }
            Some(t) => error(format!("unexpected token {:?} in expression", t)),
            None => error("unexpected end of expression".into()),
        }
    }
}

/// Parse an expression string into a [`Node`] tree.
pub fn parse(src: &str) -> Result<Node, ExpressionError> {
    let toks = tokenize(src)?;
    if toks.is_empty() {
        return error("empty expression".into());
    }
    let mut p = Parser { toks, pos: 0 };
    let n = p.exp()?;
    if p.pos != p.toks.len() {
        return error(format!(
            "trailing tokens after expression: {:?}",
            &p.toks[p.pos..]
        ));
    }
    Ok(n)
}

/// Resolution context for evaluating a parsed node.
pub struct Env<'a> {
    /// Parameter lookup: name (case-insensitive, matched here by the caller
    /// through the map it builds) → value.
    pub params: &'a HashMap<String, f64>,
    /// Node voltage lookup by node name.
    pub voltages: &'a dyn Fn(&str) -> Result<f64, ExpressionError>,
}

/// PTdivide (`ptfuncs.c:54-66`): fudge the denominator by sign; 0 denominator
/// → HUGE (the caller turns it into an error via the HUGE check).
fn pt_divide(a: f64, b: f64) -> f64 {
    let b = if b >= 0.0 { b + PT_FUDGE } else { b - PT_FUDGE };
    if b == 0.0 {
        return f64::INFINITY; // HUGE sentinel; caught by the caller
    }
    a / b
}

/// PTpower (`ptfuncs.c:68-88`): 0^x → 0; negative base with quasi-integer
/// exponent rounds the exponent; otherwise 0 (LTspice `**` spec).
fn pt_power(a: f64, b: f64) -> f64 {
    if a == 0.0 {
        return 0.0;
    }
    if a > 0.0 {
        return a.powf(b);
    }
    // negative base: quasi-integer exponent check (AlmostEqualUlps, 10 ulps)
    let rounded = b.round();
    if almost_equal_ulps(rounded, b, 10) {
        a.powf(rounded)
    } else {
        0.0
    }
}

/// PTpowerH (`ptfuncs.c:90-121`, non-compat branch): `a ≥ 0` → plain
/// `pow(a,b)` (so `0^0 = 1`, unlike PTpower); `a < 0` → quasi-integer
/// exponent rounds, else 0. The `.hs`/`.lt` compat branch is not
/// implemented (rgspice is non-compat, contract).
fn pt_power_h(a: f64, b: f64) -> f64 {
    if a >= 0.0 {
        return a.powf(b);
    }
    let rounded = b.round();
    if almost_equal_ulps(rounded, b, 10) {
        a.powf(rounded)
    } else {
        0.0
    }
}

/// PTpwr (`ptfuncs.c:124-135`): signed power `sgn(a)·|a|^b`. The C
/// `.ps`-compat fudge for `a == 0 && b < 0` is dropped (contract: no
/// compat mode); `pow(0, b<0)` = ∞ is caught as an out-of-range error.
fn pt_pwr(a: f64, b: f64) -> f64 {
    if a < 0.0 {
        -((-a).powf(b))
    } else {
        a.powf(b)
    }
}

/// AlmostEqualUlps (`ngspice-ngspice/src/maths/misc/equality.c:22`):
/// compare the two's-complement integer representations; `maxUlps` apart.
fn almost_equal_ulps(a: f64, b: f64, max_ulps: i64) -> bool {
    if a == b {
        return true;
    }
    // The C code flips negatives via INT64_MIN − bits so the ordering is
    // numeric; reproduce with the same trick.
    let ia = f64_to_ordered_int(a);
    let ib = f64_to_ordered_int(b);
    (ia - ib).abs() <= max_ulps
}

fn f64_to_ordered_int(x: f64) -> i64 {
    let bits = x.to_bits() as i64;
    if bits < 0 {
        i64::MIN - bits
    } else {
        bits
    }
}

/// PTlog (`ptfuncs.c:283-291`): x < 0 → HUGE; x == 0 → −1e99.
fn pt_log(x: f64) -> f64 {
    if x < 0.0 {
        return f64::INFINITY;
    }
    if x == 0.0 {
        return NEG_INF;
    }
    x.ln()
}

/// PTlog10 (`ptfuncs.c:293-301`): same guards, log10.
fn pt_log10(x: f64) -> f64 {
    if x < 0.0 {
        return f64::INFINITY;
    }
    if x == 0.0 {
        return NEG_INF;
    }
    x.log10()
}

/// PTsqrt (`ptfuncs.c:315-321`): x < 0 → HUGE.
fn pt_sqrt(x: f64) -> f64 {
    if x < 0.0 {
        return f64::INFINITY;
    }
    x.sqrt()
}

/// PTexp (`ptfuncs.c:269-278`): x > 227.9559242 → 1e99 clamp.
fn pt_exp(x: f64) -> f64 {
    if x > EXPARGMAX {
        return 1e99;
    }
    x.exp()
}

/// PTsgn (`ptfuncs.c:360-368`).
fn pt_sgn(x: f64) -> f64 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// PTatan (`ptfuncs.c:381-387`).
fn pt_atan(x: f64) -> f64 {
    x.atan()
}

/// PTabs (`ptfuncs.c:371-377`).
fn pt_abs(x: f64) -> f64 {
    x.abs()
}

/// PTtanh (`ptfuncs.c:336-342`).
fn pt_tanh(x: f64) -> f64 {
    x.tanh()
}

/// PTuramp (`ptfuncs.c:437-443`): ramp = x ≥ 0 ? x : 0.
fn pt_uramp(x: f64) -> f64 {
    if x < 0.0 {
        0.0
    } else {
        x
    }
}

/// USTEP: step 0 → 0.5 (`ptfuncs.c:446-452`, contract).
fn ustep(x: f64) -> f64 {
    if x < 0.0 {
        0.0
    } else if x == 0.0 {
        0.5
    } else {
        1.0
    }
}

/// Compare against zero per the C `eq0/gt0/lt0/ge0/le0/ne0` idiom
/// (`ptfuncs.c:209-252`): exact 0 for eq/ne, strict for the rest.
fn cmp0(op: CmpOp, d: f64) -> f64 {
    let r = match op {
        CmpOp::Eq => d == 0.0,
        CmpOp::Ne => d != 0.0,
        CmpOp::Lt => d < 0.0,
        CmpOp::Gt => d > 0.0,
        CmpOp::Le => d <= 0.0,
        CmpOp::Ge => d >= 0.0,
    };
    if r {
        1.0
    } else {
        0.0
    }
}

/// Out-of-range check at a function/operator call site (contract,
/// `ifeval.c:96-175`): a HUGE (∞) or NaN result is an error. `<value>` is
/// the Rust display of the offending result (docs are normative; C reports
/// the operands, rgspice the result).
fn check_range(v: f64, func: &str) -> Result<f64, ExpressionError> {
    if v == f64::INFINITY || v.is_nan() {
        return Err(ExpressionError {
            msg: format!("{} out of range for '{}'", v, func),
        });
    }
    Ok(v)
}

/// Built-in expression parameters (docs `netlist-subset.md` "R6 — built-in
/// expression parameters"): LTspice-compat defaults that resolve on a scope
/// miss, case-insensitively. A user `.param`, instance value, or formal
/// default of the same name wins — callers check the scope map first. Not
/// applied at plain value positions (stage-1 `value_with_params`).
pub(crate) fn builtin_param(name: &str) -> Option<f64> {
    match name.to_ascii_lowercase().as_str() {
        "gmin" => Some(1e-12),
        "temp" => Some(27.0),
        "time" => Some(0.0),
        "tnom" => Some(27.0),
        _ => None,
    }
}

/// Evaluate a parsed node. Node voltages and parameters come from `env`.
/// Function and binary-operator results are checked for HUGE/NaN at the
/// call site (contract); ternary/`IF` evaluates only the taken branch and
/// has no result check of its own.
pub fn eval(n: &Node, env: &Env<'_>) -> Result<f64, ExpressionError> {
    eval_inner(n, env)
}

fn eval_inner(n: &Node, env: &Env<'_>) -> Result<f64, ExpressionError> {
    Ok(match n {
        Node::Const(c) => *c,
        Node::Param(name) => match env.params.get(name) {
            Some(v) => *v,
            None => builtin_param(name).ok_or_else(|| ExpressionError {
                msg: format!("unknown parameter '{}' in expression", name),
            })?,
        },
        Node::V1(node) => (env.voltages)(node)?,
        Node::V2(a, b) => (env.voltages)(a)? - (env.voltages)(b)?,
        Node::Neg(a) => -eval_inner(a, env)?,
        Node::Plus(a, b) => check_range(eval_inner(a, env)? + eval_inner(b, env)?, "+")?,
        Node::Minus(a, b) => check_range(eval_inner(a, env)? - eval_inner(b, env)?, "-")?,
        Node::Times(a, b) => check_range(eval_inner(a, env)? * eval_inner(b, env)?, "*")?,
        Node::Div(a, b) => check_range(pt_divide(eval_inner(a, env)?, eval_inner(b, env)?), "/")?,
        // `^`/`**`: PTpowerH (non-compat), not PTpower
        Node::Pow(a, b) => check_range(pt_power_h(eval_inner(a, env)?, eval_inner(b, env)?), "^")?,
        Node::Cmp { op, a, b } => cmp0(*op, eval_inner(a, env)? - eval_inner(b, env)?),
        Node::Tern { c, t, e } => {
            if eval_inner(c, env)? != 0.0 {
                eval_inner(t, env)?
            } else {
                eval_inner(e, env)?
            }
        }
        Node::If { c, t, e } => {
            if eval_inner(c, env)? != 0.0 {
                eval_inner(t, env)?
            } else {
                eval_inner(e, env)?
            }
        }
        Node::Func { name, args } => {
            let arg = |i: usize| -> Result<f64, ExpressionError> { eval_inner(&args[i], env) };
            let v = match name.as_str() {
                "EXP" => {
                    if args.len() != 1 {
                        return error("EXP takes 1 argument".into());
                    }
                    pt_exp(arg(0)?)
                }
                "LOG" => {
                    if args.len() != 1 {
                        return error("LOG takes 1 argument".into());
                    }
                    pt_log(arg(0)?)
                }
                "LN" => {
                    if args.len() != 1 {
                        return error("LN takes 1 argument".into());
                    }
                    pt_log(arg(0)?)
                }
                "LOG10" => {
                    if args.len() != 1 {
                        return error("LOG10 takes 1 argument".into());
                    }
                    pt_log10(arg(0)?)
                }
                "SQRT" => {
                    if args.len() != 1 {
                        return error("SQRT takes 1 argument".into());
                    }
                    pt_sqrt(arg(0)?)
                }
                "PWR" => {
                    if args.len() != 2 {
                        return error("PWR takes 2 arguments".into());
                    }
                    pt_pwr(arg(0)?, arg(1)?)
                }
                "PWRS" => {
                    if args.len() != 2 {
                        return error("PWRS takes 2 arguments".into());
                    }
                    // Contract divergence: signed power without the C
                    // compat-mode NaN/HUGE path for negative bases.
                    pt_pwr(arg(0)?, arg(1)?)
                }
                "POW" => {
                    if args.len() != 2 {
                        return error("pow takes 2 arguments".into());
                    }
                    // PTpower: 0^x → 0, negative base needs quasi-integer
                    // exponent (ptfuncs.c:68-88)
                    pt_power(arg(0)?, arg(1)?)
                }
                "SGN" => {
                    if args.len() != 1 {
                        return error("SGN takes 1 argument".into());
                    }
                    pt_sgn(arg(0)?)
                }
                "ATAN" => {
                    if args.len() != 1 {
                        return error("ATAN takes 1 argument".into());
                    }
                    pt_atan(arg(0)?)
                }
                "ABS" => {
                    if args.len() != 1 {
                        return error("ABS takes 1 argument".into());
                    }
                    pt_abs(arg(0)?)
                }
                "TANH" => {
                    if args.len() != 1 {
                        return error("TANH takes 1 argument".into());
                    }
                    pt_tanh(arg(0)?)
                }
                "URAMP" => {
                    if args.len() != 1 {
                        return error("URAMP takes 1 argument".into());
                    }
                    pt_uramp(arg(0)?)
                }
                "USTEP" => {
                    if args.len() != 1 {
                        return error("USTEP takes 1 argument".into());
                    }
                    ustep(arg(0)?)
                }
                other => {
                    return Err(ExpressionError {
                        msg: format!("unknown function '{}' in expression", other),
                    })
                }
            };
            check_range(v, name)?
        }
    })
}

/// Derivative of a two-argument power node, C-exact
/// (`inpptree.c:PTdifferentiate`, see the `differentiate` doc for the
/// per-node variants):
///
/// - constant exponent `e` → `e · <const_exp_fn>(a, e−1) · D(a)`;
/// - constant base (only when `const_base`, i.e. not for PTF_PWR) →
///   `<general_fn>(a, b) · D(b) · LOG(ABS(a))`;
/// - else general → `<general_fn>(a, b) · (b·D(a)/a + D(b)·LOG(ABS(a)))`.
fn differentiate_pow(
    a: &Node,
    b: &Node,
    var: &DiffVar,
    const_exp_fn: &str,
    general_fn: &str,
    const_base: bool,
) -> Node {
    use Node::*;
    let da = differentiate(a, var);
    let db = differentiate(b, var);
    let logabs = || Func {
        name: "LOG".into(),
        args: vec![Func {
            name: "ABS".into(),
            args: vec![a.clone()],
        }],
    };
    if let Const(e) = b {
        return Times(
            Box::new(Times(
                Box::new(Const(*e)),
                Box::new(Func {
                    name: const_exp_fn.into(),
                    args: vec![a.clone(), Const(e - 1.0)],
                }),
            )),
            Box::new(da),
        );
    }
    if const_base && matches!(a, Const(_)) {
        return Times(
            Box::new(Func {
                name: general_fn.into(),
                args: vec![a.clone(), b.clone()],
            }),
            Box::new(Times(Box::new(db), Box::new(logabs()))),
        );
    }
    Times(
        Box::new(Func {
            name: general_fn.into(),
            args: vec![a.clone(), b.clone()],
        }),
        Box::new(Plus(
            Box::new(Times(
                Box::new(b.clone()),
                Box::new(Div(Box::new(da), Box::new(a.clone()))),
            )),
            Box::new(Times(Box::new(db), Box::new(logabs()))),
        )),
    )
}

/// Analytic derivative of `n` with respect to a distinguished variable,
/// following `inpptree.c:PTdifferentiate` (`:259-760`):
///
/// - constants → 0; `V(n)` of the distinguished node → 1, else 0;
/// - product/quotient rules (`:286-305`);
/// - power nodes (`differentiate_pow`, C-exact):
///   - `^` (PT_POWER, `:335-368`): const exp → `b·PWR(a,b−1)·D(a)`;
///     const base → `POW(a,b)·D(b)·LOG(ABS(a))`; general
///     `POW(a,b)·(b·D(a)/a + D(b)·LOG(ABS(a)))`;
///   - `pow` (PTF_POW, `:647-672`): same three cases, const exp uses
///     PWR;
///   - `PWR`/`PWRS` (PTF_PWR, `:714-732`): const exp → `b·POW(a,b−1)·D(a)`
///     (**no const-base case**); general uses PWR;
/// - SQRT → `D(u)/(2·sqrt(u))` (`:489`); TANH → `1 − tanh²` (`:508`);
/// - comparisons → 0 (`:528-548`); ternary/IF keep the condition and
///   differentiate both branches (`:374-393`, `:1623` contract).
pub fn differentiate(n: &Node, var: &DiffVar) -> Node {
    use Node::*;
    match n {
        Const(_) => Const(0.0),
        Param(_) => Const(0.0),
        V1(name) => {
            if matches!(var, DiffVar::Node(n) if n == name) {
                Const(1.0)
            } else {
                Const(0.0)
            }
        }
        V2(a, b) => {
            let d = |x: &String| -> Node {
                if matches!(var, DiffVar::Node(v) if v == x) {
                    Const(1.0)
                } else {
                    Const(0.0)
                }
            };
            Plus(Box::new(d(a)), Box::new(Neg(Box::new(d(b)))))
        }
        Neg(a) => Neg(Box::new(differentiate(a, var))),
        Plus(a, b) => Plus(
            Box::new(differentiate(a, var)),
            Box::new(differentiate(b, var)),
        ),
        Minus(a, b) => Minus(
            Box::new(differentiate(a, var)),
            Box::new(differentiate(b, var)),
        ),
        Times(a, b) => {
            // d(a·b) = D(a)·b + D(b)·a
            Plus(
                Box::new(Times(Box::new(differentiate(a, var)), b.clone())),
                Box::new(Times(a.clone(), Box::new(differentiate(b, var)))),
            )
        }
        Div(a, b) => {
            // (D(a)·b − D(b)·a) / b²
            let da = differentiate(a, var);
            let db = differentiate(b, var);
            Div(
                Box::new(Minus(
                    Box::new(Times(Box::new(da), b.clone())),
                    Box::new(Times(a.clone(), Box::new(db))),
                )),
                Box::new(Times(b.clone(), b.clone())),
            )
        }
        // `^`: PT_POWER rules, const exp via PWR (inpptree.c:335-368)
        Pow(a, b) => differentiate_pow(a, b, var, "PWR", "POW", true),
        Cmp { .. } => Const(0.0),
        // ternary/IF: keep the condition, differentiate both branches
        // (inpptree.c:374-393)
        Tern { c, t, e } => Tern {
            c: c.clone(),
            t: Box::new(differentiate(t, var)),
            e: Box::new(differentiate(e, var)),
        },
        If { c, t, e } => If {
            c: c.clone(),
            t: Box::new(differentiate(t, var)),
            e: Box::new(differentiate(e, var)),
        },
        Func { name, args } => {
            // two-argument power functions: C-exact power rules
            if args.len() == 2 {
                return match name.as_str() {
                    // `pow`: const exp via PWR, const base case exists
                    "POW" => differentiate_pow(&args[0], &args[1], var, "PWR", "POW", true),
                    // `pwr`/`pwrs`: const exp via POW, no const-base case
                    "PWR" | "PWRS" => {
                        differentiate_pow(&args[0], &args[1], var, "POW", "PWR", false)
                    }
                    _ => Const(0.0),
                };
            }
            // single-argument functions: chain rule D(f(u)) = f'(u)·D(u)
            let dargs: Vec<Node> = args.iter().map(|a| differentiate(a, var)).collect();
            let du = if args.len() == 1 {
                dargs[0].clone()
            } else {
                Const(0.0)
            };
            let fprime: Option<Node> = match name.as_str() {
                "EXP" => Some(Func {
                    name: "EXP".into(),
                    args: vec![args[0].clone()],
                }),
                "LOG" | "LN" => Some(Div(Box::new(Const(1.0)), Box::new(args[0].clone()))),
                "LOG10" => Some(Div(
                    Box::new(Const(1.0)),
                    Box::new(Times(
                        Box::new(args[0].clone()),
                        Box::new(Func {
                            name: "LOG".into(),
                            args: vec![Const(10.0)],
                        }),
                    )),
                )),
                "SQRT" => Some(Div(
                    Box::new(Const(0.5)),
                    Box::new(Func {
                        name: "SQRT".into(),
                        args: vec![args[0].clone()],
                    }),
                )),
                "TANH" => Some(Minus(
                    Box::new(Const(1.0)),
                    Box::new(Times(
                        Box::new(Func {
                            name: "TANH".into(),
                            args: vec![args[0].clone()],
                        }),
                        Box::new(Func {
                            name: "TANH".into(),
                            args: vec![args[0].clone()],
                        }),
                    )),
                )),
                "SGN" => Some(Const(0.0)),
                "ABS" => Some(Func {
                    name: "SGN".into(),
                    args: vec![args[0].clone()],
                }),
                "ATAN" => Some(Div(
                    Box::new(Const(1.0)),
                    Box::new(Plus(
                        Box::new(Const(1.0)),
                        Box::new(Times(Box::new(args[0].clone()), Box::new(args[0].clone()))),
                    )),
                )),
                "URAMP" => Some(Func {
                    name: "USTEP".into(),
                    args: vec![args[0].clone()],
                }),
                _ => None,
            };
            match fprime {
                Some(fp) => Times(Box::new(fp), Box::new(du)),
                None => Const(0.0),
            }
        }
    }
}

/// The variable a derivative is taken with respect to.
#[derive(Debug, Clone, PartialEq)]
pub enum DiffVar {
    /// Node voltage `v(n)`.
    Node(String),
}

/// Collect every node name referenced by `V(n)` / `V(n1,n2)` leaves in
/// `n`, in first-appearance order, without duplicates (R18: the Newton
/// Jacobian cache precomputes derivatives only for these nodes).
pub fn collect_node_refs(n: &Node, out: &mut Vec<String>) {
    let push = |name: &str, out: &mut Vec<String>| {
        if !out.iter().any(|s| s == name) {
            out.push(name.to_string());
        }
    };
    match n {
        Node::Const(_) | Node::Param(_) => {}
        Node::V1(a) => push(a, out),
        Node::V2(a, b) => {
            push(a, out);
            push(b, out);
        }
        Node::Neg(a) => collect_node_refs(a, out),
        Node::Plus(a, b) | Node::Minus(a, b) | Node::Times(a, b) | Node::Div(a, b) => {
            collect_node_refs(a, out);
            collect_node_refs(b, out);
        }
        Node::Pow(a, b) => {
            collect_node_refs(a, out);
            collect_node_refs(b, out);
        }
        Node::Cmp { a, b, .. } => {
            collect_node_refs(a, out);
            collect_node_refs(b, out);
        }
        Node::Tern { c, t, e } | Node::If { c, t, e } => {
            collect_node_refs(c, out);
            collect_node_refs(t, out);
            collect_node_refs(e, out);
        }
        Node::Func { args, .. } => {
            for a in args {
                collect_node_refs(a, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(src: &str) -> Node {
        parse(src).unwrap_or_else(|e| panic!("parse {:?}: {}", src, e))
    }

    #[test]
    fn collect_node_refs_first_appearance_dedup() {
        let n = p("V(a,b) + PWR(V(b,0), 2) * V(c,b) - V(a,0)");
        let mut out = Vec::new();
        collect_node_refs(&n, &mut out);
        // `0` is collected as a leaf name; the caller filters it out
        // (no external index).
        assert_eq!(out, vec!["a", "b", "0", "c"]);

        let mut none = Vec::new();
        collect_node_refs(&p("2 + 3 * MU"), &mut none);
        assert!(none.is_empty());
    }

    #[test]
    fn collect_node_refs_traverses_cond_and_branches() {
        let n = p("V(x,0) > V(y,0) ? V(z,0) : V(w,0)");
        let mut out = Vec::new();
        collect_node_refs(&n, &mut out);
        assert_eq!(out, vec!["x", "0", "y", "z", "w"]);
    }

    fn eval_src(src: &str, params: &[(&str, f64)]) -> f64 {
        let n = parse(src).expect("parse");
        let map: HashMap<String, f64> = params.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        let env = Env {
            params: &map,
            voltages: &|_: &str| Ok(0.0),
        };
        eval(&n, &env).expect("eval")
    }

    #[test]
    fn precedence_matches_c_grammar() {
        // ternary loosest: 1 + 1 ? 2 : 3 → (1+1) != 0 → 2
        assert_eq!(eval_src("1 + 1 ? 2 : 3", &[]), 2.0);
        // comparison binds tighter than ==: 2 > 1 == 1 → (2>1)==1 → 1
        assert_eq!(eval_src("2 > 1 == 1", &[]), 1.0);
        // unary binds tighter than *: -2 * 3 → (-2)*3 = -6
        assert_eq!(eval_src("-2 * 3", &[]), -6.0);
        // ^ binds tighter than unary: -2 ** 2 → -(2**2) = -4
        assert_eq!(eval_src("-2 ** 2", &[]), -4.0);
        // ** lexes as ^
        assert_eq!(eval_src("2 ** 3", &[]), 8.0);
        // ^ left-assoc: 2^3^2 → (2^3)^2 = 64
        assert_eq!(eval_src("2 ^ 3 ^ 2", &[]), 64.0);
    }

    #[test]
    fn pt_functions() {
        assert_eq!(eval_src("LOG(1)", &[]), 0.0);
        assert_eq!(eval_src("LN(1)", &[]), 0.0);
        // LOG(0) → −1e99, LOG(-1) → HUGE → error
        assert_eq!(eval_src("LOG(0)", &[]), NEG_INF);
        let e = parse("LOG(-1)").unwrap();
        let map: HashMap<String, f64> = HashMap::new();
        let env = Env {
            params: &map,
            voltages: &|_: &str| Ok(0.0),
        };
        assert!(eval(&e, &env).is_err());
        // SQRT(-1) → error
        let e = parse("SQRT(-1)").unwrap();
        assert!(eval(&e, &env).is_err());
        // EXP clamp
        assert_eq!(eval_src("EXP(300)", &[]), 1e99);
        // USTEP(0) = 0.5
        assert_eq!(eval_src("USTEP(0)", &[]), 0.5);
        assert_eq!(eval_src("URAMP(-3)", &[]), 0.0);
        assert_eq!(eval_src("URAMP(3)", &[]), 3.0);
        // PWR signed: PTpwr(a<0) = −pow(−a, b) (ptfuncs.c:131-132)
        assert_eq!(eval_src("PWR(-2, 2)", &[]), -4.0);
        assert_eq!(eval_src("PWR(-2, 3)", &[]), -8.0);
        // PWRS (contract divergence: no compat NaN path)
        assert_eq!(eval_src("PWRS(-2, 2)", &[]), -4.0);
        assert_eq!(eval_src("PWRS(-2, 3)", &[]), -8.0);
    }

    #[test]
    fn power_semantics() {
        // `^`/`**` are PTpowerH (non-compat): a ≥ 0 → plain pow
        assert_eq!(eval_src("0 ** 0", &[]), 1.0);
        // 0^(-1) = ∞ → out-of-range error at the call site
        let n = p("0 ** -1");
        let map: HashMap<String, f64> = HashMap::new();
        let env = Env {
            params: &map,
            voltages: &|_: &str| Ok(0.0),
        };
        let e = eval(&n, &env).unwrap_err();
        assert_eq!(e.msg, "inf out of range for '^'");
        // negative base, quasi-integer exponent → rounds
        assert_eq!(eval_src("(-2) ** 3", &[]), -8.0);
        // negative base, non-integer exponent → 0
        assert_eq!(eval_src("(-2) ** 2.5", &[]), 0.0);
        // `pow` is PTpower: 0^x → 0 even for x<0
        assert_eq!(eval_src("pow(0, -1)", &[]), 0.0);
        assert_eq!(eval_src("pow(2, 3)", &[]), 8.0);
        // PWR/PWRS: signed power (PTpwr)
        assert_eq!(eval_src("PWR(-2, 3)", &[]), -8.0);
    }

    #[test]
    fn constants_and_numeric_nodes() {
        // constants are case-insensitive and shadow parameters
        let n = p("pi + e");
        let mut map = HashMap::new();
        map.insert("pi".to_string(), 99.0);
        let env = Env {
            params: &map,
            voltages: &|_: &str| Ok(0.0),
        };
        assert_eq!(
            eval(&n, &env).unwrap(),
            std::f64::consts::PI + std::f64::consts::E
        );
        assert_eq!(eval_src("PI", &[]), std::f64::consts::PI);
        // numeric node names inside V(...) round-trip exactly
        let n = p("V(7, 0)");
        let map: HashMap<String, f64> = HashMap::new();
        let env = Env {
            params: &map,
            voltages: &|name: &str| match name {
                "7" => Ok(5.0),
                "0" => Ok(1.0),
                other => Err(ExpressionError {
                    msg: format!("unknown node '{}' in expression", other),
                }),
            },
        };
        assert_eq!(eval(&n, &env).unwrap(), 4.0);
        // dotted (chain-qualified) node names are a single token
        // (`x1.e`, C `inpptree.c:1544`/`:1561` capture)
        let n = p("1 + V(x1.e, x1.k)");
        let env = Env {
            params: &map,
            voltages: &|name: &str| match name {
                "x1.e" => Ok(20.0),
                "x1.k" => Ok(2.0),
                other => Err(ExpressionError {
                    msg: format!("unknown node '{}' in expression", other),
                }),
            },
        };
        assert_eq!(eval(&n, &env).unwrap(), 19.0);
        // braces inside expr are transparent
        assert_eq!(eval_src("{KG1} * 2", &[("KG1", 3.0)]), 6.0);
    }

    #[test]
    fn ternary_and_if() {
        assert_eq!(eval_src("0 ? 1 : 2", &[]), 2.0);
        assert_eq!(eval_src("1 ? 1 : 2", &[]), 1.0);
        // IF only evaluates the taken branch (untaken branch may be HUGE)
        assert_eq!(eval_src("IF(1, 5, LOG(-1))", &[]), 5.0);
        assert_eq!(eval_src("IF(0, LOG(-1), 5)", &[]), 5.0);
        // ternary too
        assert_eq!(eval_src("1 ? 5 : LOG(-1)", &[]), 5.0);
    }

    #[test]
    fn comparisons() {
        assert_eq!(eval_src("2 > 1", &[]), 1.0);
        assert_eq!(eval_src("1 > 2", &[]), 0.0);
        assert_eq!(eval_src("2 <= 2", &[]), 1.0);
        assert_eq!(eval_src("2 == 2", &[]), 1.0);
        assert_eq!(eval_src("2 != 2", &[]), 0.0);
    }

    #[test]
    fn params_and_voltages() {
        let n = p("10 * KG1 + V(a, b)");
        let mut map = HashMap::new();
        map.insert("KG1".to_string(), 2.5);
        let env = Env {
            params: &map,
            voltages: &|name: &str| match name {
                "a" => Ok(3.0),
                "b" => Ok(1.0),
                other => Err(ExpressionError {
                    msg: format!("unknown node '{}' in expression", other),
                }),
            },
        };
        // 10·2.5 + (3 − 1) = 27
        assert_eq!(eval(&n, &env).unwrap(), 27.0);
        // unknown parameter
        let n = parse("X1").unwrap();
        let env2 = Env {
            params: &map,
            voltages: &|_: &str| Ok(0.0),
        };
        let e = eval(&n, &env2).unwrap_err();
        assert_eq!(e.msg, "unknown parameter 'X1' in expression");
        // unknown node
        let n = parse("V(no)").unwrap();
        let env3 = Env {
            params: &map,
            voltages: &|name: &str| {
                Err(ExpressionError {
                    msg: format!("unknown node '{}' in expression", name),
                })
            },
        };
        let e = eval(&n, &env3).unwrap_err();
        assert_eq!(e.msg, "unknown node 'no' in expression");
    }

    #[test]
    fn builtin_expression_params() {
        // R6 built-ins (docs "R6 — built-in expression parameters"): the
        // LTspice defaults resolve on a scope miss, case-insensitively.
        assert_eq!(eval_src("gmin", &[]), 1e-12);
        assert_eq!(eval_src("GMIN", &[]), 1e-12);
        assert_eq!(eval_src("temp", &[]), 27.0);
        assert_eq!(eval_src("TIME", &[]), 0.0);
        assert_eq!(eval_src("tnom", &[]), 27.0);
        // The pot body shape mixes a scope parameter with the built-in.
        assert_eq!(
            eval_src("(Val+gmin)/100", &[("Val", 50.0)]),
            (50.0 + 1e-12) / 100.0
        );
        // A scope-map entry wins over the built-in ...
        let mut map = HashMap::new();
        map.insert("gmin".to_string(), 5.0);
        let env = Env {
            params: &map,
            voltages: &|_: &str| Ok(0.0),
        };
        let n = parse("gmin * 2").unwrap();
        assert_eq!(eval(&n, &env).unwrap(), 10.0);
        // ... and unknown names keep the unknown-parameter wording.
        let e = eval(&parse("zz").unwrap(), &env).unwrap_err();
        assert_eq!(e.msg, "unknown parameter 'zz' in expression");
    }

    #[test]
    fn errors() {
        assert!(parse("").is_err());
        assert!(parse("1 +").is_err());
        assert!(parse("(1 + 2").is_err());
        assert!(parse("1 + 2)").is_err());
        let e = parse("FOO(1)").unwrap();
        let map: HashMap<String, f64> = HashMap::new();
        let env = Env {
            params: &map,
            voltages: &|_: &str| Ok(0.0),
        };
        let e = eval(&e, &env).unwrap_err();
        assert_eq!(e.msg, "unknown function 'FOO' in expression");
    }

    #[test]
    fn derivatives() {
        // d/dv(a) of 10*v(a) → 10
        let n = p("10 * V(a)");
        let d = differentiate(&n, &DiffVar::Node("a".into()));
        // evaluate the derivative at v(a)=2, v(b)=0
        let map: HashMap<String, f64> = HashMap::new();
        let env = Env {
            params: &map,
            voltages: &|name: &str| match name {
                "a" => Ok(2.0),
                _ => Ok(0.0),
            },
        };
        assert_eq!(eval(&d, &env).unwrap(), 10.0);
        // d/dv(a) of V(a)/V(b) → 1/v(b)
        let n = p("V(a) / V(b)");
        let d = differentiate(&n, &DiffVar::Node("a".into()));
        let env = Env {
            params: &map,
            voltages: &|name: &str| match name {
                "b" => Ok(4.0),
                _ => Ok(0.0),
            },
        };
        assert_eq!(eval(&d, &env).unwrap(), 0.25);
        // d/dv(a) of v(a)^2 → 2·v(a)
        let n = p("V(a) ^ 2");
        let d = differentiate(&n, &DiffVar::Node("a".into()));
        let env = Env {
            params: &map,
            voltages: &|_: &str| Ok(3.0),
        };
        assert_eq!(eval(&d, &env).unwrap(), 6.0);
        // d/dv(a) of LOG(V(a)) → 1/v(a)
        let n = p("LOG(V(a))");
        let d = differentiate(&n, &DiffVar::Node("a".into()));
        let env = Env {
            params: &map,
            voltages: &|_: &str| Ok(2.0),
        };
        assert_eq!(eval(&d, &env).unwrap(), 0.5);
        // comparison derivative → 0
        let n = p("V(a) > 1 ? 2 : 3");
        let d = differentiate(&n, &DiffVar::Node("a".into()));
        let env = Env {
            params: &map,
            voltages: &|_: &str| Ok(5.0),
        };
        assert_eq!(eval(&d, &env).unwrap(), 0.0);
        // general `^` rule: d/da of V(a)^V(b) = POW(a,b)·(b·D(a)/a + …)
        // at a=2, b=3 → 8·(3·1/2) = 12
        let n = p("V(a) ^ V(b)");
        let d = differentiate(&n, &DiffVar::Node("a".into()));
        let env = Env {
            params: &map,
            voltages: &|name: &str| match name {
                "a" => Ok(2.0),
                "b" => Ok(3.0),
                _ => Ok(0.0),
            },
        };
        assert_eq!(eval(&d, &env).unwrap(), 12.0);
        // `PWR` const-exp rule uses POW: d/da of PWR(V(a),2) at a=3
        // → 2·POW(3,1)·1 = 6
        let n = p("PWR(V(a), 2)");
        let d = differentiate(&n, &DiffVar::Node("a".into()));
        let env = Env {
            params: &map,
            voltages: &|_: &str| Ok(3.0),
        };
        assert_eq!(eval(&d, &env).unwrap(), 6.0);
        // ternary keeps the condition and differentiates both branches
        // (inpptree.c:374-393): d/da of (V(a)>1 ? V(a) : 3) at a=5 → 1
        let n = p("V(a) > 1 ? V(a) : 3");
        let d = differentiate(&n, &DiffVar::Node("a".into()));
        let env = Env {
            params: &map,
            voltages: &|_: &str| Ok(5.0),
        };
        assert_eq!(eval(&d, &env).unwrap(), 1.0);
    }
}
