use super::ExpressionError;

/// One token of the expression language.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Token {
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

pub(crate) fn tokenize(src: &str) -> Result<Vec<Token>, ExpressionError> {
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
