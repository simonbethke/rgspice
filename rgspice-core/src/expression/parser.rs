use super::ast::{CmpOp, Node};
use super::tokenize::{tokenize, Token};
use super::{error, ExpressionError};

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
