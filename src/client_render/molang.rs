//! Minimal Molang expression evaluator for gunpack particle definitions
//! (`assets/<ns>/particle_definitions/*.particle.json`).
//!
//! Supports numbers, `v.*`/`variable.*` lookups, `math.*` functions (angles in degrees, as Molang
//! defines them), `+ - * /`, comparisons, `&& ||`, `!`, unary minus and the ternary operator.

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Num(f64),
    Var(String),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Bin(Box<Expr>, Op, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Sym(&'static str),
}

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            out.push(Tok::Num(text.parse().map_err(|_| format!("bad number '{text}'"))?));
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.') {
                i += 1;
            }
            out.push(Tok::Ident(chars[start..i].iter().collect::<String>().to_lowercase()));
        } else {
            let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
            let sym = match two.as_str() {
                "<=" => Some("<="),
                ">=" => Some(">="),
                "==" => Some("=="),
                "!=" => Some("!="),
                "&&" => Some("&&"),
                "||" => Some("||"),
                _ => None,
            };
            if let Some(s) = sym {
                out.push(Tok::Sym(s));
                i += 2;
                continue;
            }
            let s = match c {
                '+' => "+",
                '-' => "-",
                '*' => "*",
                '/' => "/",
                '<' => "<",
                '>' => ">",
                '!' => "!",
                '?' => "?",
                ':' => ":",
                '(' => "(",
                ')' => ")",
                ',' => ",",
                ';' => ";",
                _ => return Err(format!("unexpected '{c}'")),
            };
            out.push(Tok::Sym(s));
            i += 1;
        }
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn eat(&mut self, s: &str) -> bool {
        if matches!(self.peek(), Some(Tok::Sym(x)) if *x == s) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn ternary(&mut self) -> Result<Expr, String> {
        let cond = self.binary(0)?;
        if self.eat("?") {
            let a = self.ternary()?;
            if !self.eat(":") {
                return Err("expected ':'".into());
            }
            let b = self.ternary()?;
            return Ok(Expr::Ternary(Box::new(cond), Box::new(a), Box::new(b)));
        }
        Ok(cond)
    }
    fn level(op: &str) -> Option<(u8, Op)> {
        Some(match op {
            "||" => (0, Op::Or),
            "&&" => (1, Op::And),
            "==" => (2, Op::Eq),
            "!=" => (2, Op::Ne),
            "<" => (3, Op::Lt),
            "<=" => (3, Op::Le),
            ">" => (3, Op::Gt),
            ">=" => (3, Op::Ge),
            "+" => (4, Op::Add),
            "-" => (4, Op::Sub),
            "*" => (5, Op::Mul),
            "/" => (5, Op::Div),
            _ => return None,
        })
    }
    fn binary(&mut self, min: u8) -> Result<Expr, String> {
        let mut lhs = self.unary()?;
        loop {
            let Some(Tok::Sym(s)) = self.peek().cloned() else { break };
            let Some((lvl, op)) = Self::level(s) else { break };
            if lvl < min {
                break;
            }
            self.pos += 1;
            let rhs = self.binary(lvl + 1)?;
            lhs = Expr::Bin(Box::new(lhs), op, Box::new(rhs));
        }
        Ok(lhs)
    }
    fn unary(&mut self) -> Result<Expr, String> {
        if self.eat("-") {
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        if self.eat("!") {
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        self.primary()
    }
    fn primary(&mut self) -> Result<Expr, String> {
        match self.peek().cloned() {
            Some(Tok::Num(n)) => {
                self.pos += 1;
                Ok(Expr::Num(n))
            }
            Some(Tok::Ident(name)) => {
                self.pos += 1;
                if self.eat("(") {
                    let mut args = Vec::new();
                    if !self.eat(")") {
                        loop {
                            args.push(self.ternary()?);
                            if self.eat(")") {
                                break;
                            }
                            if !self.eat(",") {
                                return Err("expected ',' or ')'".into());
                            }
                        }
                    }
                    Ok(Expr::Call(name, args))
                } else {
                    Ok(Expr::Var(name))
                }
            }
            Some(Tok::Sym("(")) => {
                self.pos += 1;
                let e = self.ternary()?;
                if !self.eat(")") {
                    return Err("expected ')'".into());
                }
                Ok(e)
            }
            other => Err(format!("unexpected token {other:?}")),
        }
    }
}

impl Expr {
    /// Parses an expression (a trailing `;` is ignored).
    pub fn parse(src: &str) -> Result<Expr, String> {
        let toks = lex(src)?;
        let mut p = Parser { toks, pos: 0 };
        let e = p.ternary()?;
        p.eat(";");
        if p.pos != p.toks.len() {
            return Err(format!("trailing input in '{src}'"));
        }
        Ok(e)
    }

    /// Evaluates with `vars` (keys lower-case, `v.` and `variable.` are the same namespace) and a
    /// random source returning values in `[0, 1)`.
    pub fn eval(&self, vars: &HashMap<String, f64>, rand: &mut dyn FnMut() -> f64) -> f64 {
        match self {
            Expr::Num(n) => *n,
            Expr::Var(name) => {
                let key = name
                    .strip_prefix("variable.")
                    .or_else(|| name.strip_prefix("v."))
                    .unwrap_or(name);
                vars.get(key).copied().unwrap_or(0.0)
            }
            Expr::Neg(e) => -e.eval(vars, rand),
            Expr::Not(e) => f64::from(e.eval(vars, rand) == 0.0),
            Expr::Bin(a, op, b) => {
                let x = a.eval(vars, rand);
                match op {
                    Op::And => return f64::from(x != 0.0 && b.eval(vars, rand) != 0.0),
                    Op::Or => return f64::from(x != 0.0 || b.eval(vars, rand) != 0.0),
                    _ => {}
                }
                let y = b.eval(vars, rand);
                match op {
                    Op::Add => x + y,
                    Op::Sub => x - y,
                    Op::Mul => x * y,
                    Op::Div => {
                        if y == 0.0 {
                            0.0
                        } else {
                            x / y
                        }
                    }
                    Op::Lt => f64::from(x < y),
                    Op::Le => f64::from(x <= y),
                    Op::Gt => f64::from(x > y),
                    Op::Ge => f64::from(x >= y),
                    Op::Eq => f64::from((x - y).abs() < 1e-9),
                    Op::Ne => f64::from((x - y).abs() >= 1e-9),
                    Op::And | Op::Or => unreachable!(),
                }
            }
            Expr::Ternary(c, a, b) => {
                if c.eval(vars, rand) != 0.0 {
                    a.eval(vars, rand)
                } else {
                    b.eval(vars, rand)
                }
            }
            Expr::Call(name, args) => {
                let v = |i: usize, rand: &mut dyn FnMut() -> f64| {
                    args.get(i).map(|e| e.eval(vars, rand)).unwrap_or(0.0)
                };
                match name.as_str() {
                    "math.random" => {
                        let a = v(0, rand);
                        let b = v(1, rand);
                        a + (b - a) * rand()
                    }
                    "math.floor" => v(0, rand).floor(),
                    "math.ceil" => v(0, rand).ceil(),
                    "math.round" => v(0, rand).round(),
                    "math.abs" => v(0, rand).abs(),
                    "math.sqrt" => v(0, rand).max(0.0).sqrt(),
                    "math.sin" => v(0, rand).to_radians().sin(),
                    "math.cos" => v(0, rand).to_radians().cos(),
                    "math.acos" => v(0, rand).clamp(-1.0, 1.0).acos().to_degrees(),
                    "math.asin" => v(0, rand).clamp(-1.0, 1.0).asin().to_degrees(),
                    "math.min" => v(0, rand).min(v(1, rand)),
                    "math.max" => v(0, rand).max(v(1, rand)),
                    "math.clamp" => v(0, rand).clamp(v(1, rand), v(2, rand)),
                    "math.lerp" => {
                        let a = v(0, rand);
                        let b = v(1, rand);
                        let t = v(2, rand);
                        a + (b - a) * t
                    }
                    "math.pow" => v(0, rand).powf(v(1, rand)),
                    _ => 0.0,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(src: &str, vars: &[(&str, f64)]) -> f64 {
        let map: HashMap<String, f64> = vars.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        let mut r = || 0.5;
        Expr::parse(src).unwrap().eval(&map, &mut r)
    }

    #[test]
    fn arithmetic_ternary_and_math() {
        assert_eq!(eval("(v.muzzle_scale == 0 ? 0.5 : v.muzzle_scale) * 0.45", &[("muzzle_scale", 0.0)]), 0.225);
        assert!((eval("(v.muzzle_scale == 0 ? 0.5 : v.muzzle_scale) * 0.45", &[("muzzle_scale", 0.75)]) - 0.3375).abs() < 1e-9);
        assert_eq!(eval("math.floor(v.particle_random_1 * 14) * 64 + 256", &[("particle_random_1", 0.5)]), 7.0 * 64.0 + 256.0);
        assert!((eval("math.lerp(0.1, 0.32, v.t)", &[("t", 0.5)]) - 0.21).abs() < 1e-9);
        assert!((eval("math.cos(360 * v.a)", &[("a", 0.25)]) - 0.0).abs() < 1e-9);
        assert_eq!(eval("math.random(-1, 1)", &[]), 0.0);
        assert_eq!(eval("1 + 2 * 3 - 4 / 2", &[]), 5.0);
    }
}
