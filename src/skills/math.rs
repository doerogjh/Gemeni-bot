use crate::skills::{Skill, SkillOutput};
use async_trait::async_trait;
use serde_json::{json, Value};

pub struct CalculatorSkill;

#[async_trait]
impl Skill for CalculatorSkill {
    fn name(&self) -> &'static str {
        "calculate"
    }

    fn label(&self) -> &'static str {
        "Калькулятор"
    }

    fn description(&self) -> &'static str {
        "Точно обчислює математичні вирази: +, -, *, /, %, ^ (степінь), дужки, функції sqrt, abs, sin, cos, tan, ln, log10, exp, floor, ceil, round, константи pi та e."
    }

    fn category(&self) -> &'static str {
        "Утиліти"
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "OBJECT",
            "properties": {
                "expression": {
                    "type": "STRING",
                    "description": "Математичний вираз, наприклад: (1250 * 1.2) / 3 + sqrt(144)"
                }
            },
            "required": ["expression"]
        })
    }

    async fn execute(&self, args: Value, _http: &reqwest::Client) -> SkillOutput {
        let expr = args
            .get("expression")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();

        if expr.is_empty() {
            return SkillOutput {
                payload: json!({ "error": "Порожній математичний вираз" }),
                summary: "Помилка: порожній вираз".to_string(),
                ok: false,
            };
        }

        match eval_expression(expr) {
            Ok(val) => {
                let display = format_number(val);
                SkillOutput {
                    payload: json!({
                        "expression": expr,
                        "result": val,
                        "formatted": display
                    }),
                    summary: format!("{} = {}", expr, display),
                    ok: true,
                }
            }
            Err(e) => SkillOutput {
                payload: json!({ "expression": expr, "error": e }),
                summary: format!("Помилка обчислення: {}", e),
                ok: false,
            },
        }
    }
}

fn format_number(v: f64) -> String {
    if (v.fract()).abs() < 1e-12 && v.abs() < 1e15 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{:.10}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[derive(Debug, Clone)]
enum Token {
    Number(f64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || c == '.' {
            let start = i;
            let mut has_dot = c == '.';
            i += 1;
            while i < chars.len() {
                let ch = chars[i];
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !has_dot {
                    has_dot = true;
                    i += 1;
                } else if ch == 'e' || ch == 'E' {
                    i += 1;
                    if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            let num_str: String = chars[start..i].iter().collect();
            let num = num_str
                .parse::<f64>()
                .map_err(|_| format!("Невірне число: {}", num_str))?;
            tokens.push(Token::Number(num));
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect::<String>().to_lowercase();
            tokens.push(Token::Ident(ident));
            continue;
        }
        match c {
            '+' => tokens.push(Token::Plus),
            '-' => tokens.push(Token::Minus),
            '*' => tokens.push(Token::Star),
            '/' => tokens.push(Token::Slash),
            '%' => tokens.push(Token::Percent),
            '^' => tokens.push(Token::Caret),
            '(' => tokens.push(Token::LParen),
            ')' => tokens.push(Token::RParen),
            _ => return Err(format!("Недопустимий символ '{}'", c)),
        }
        i += 1;
    }

    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn parse_expr(&mut self) -> Result<f64, String> {
        let mut left = self.parse_term()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Plus => {
                    self.next();
                    left += self.parse_term()?;
                }
                Token::Minus => {
                    self.next();
                    left -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_term(&mut self) -> Result<f64, String> {
        let mut left = self.parse_power()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Star => {
                    self.next();
                    left *= self.parse_power()?;
                }
                Token::Slash => {
                    self.next();
                    let right = self.parse_power()?;
                    if right == 0.0 {
                        return Err("Ділення на нуль".to_string());
                    }
                    left /= right;
                }
                Token::Percent => {
                    self.next();
                    let right = self.parse_power()?;
                    if right == 0.0 {
                        return Err("Ділення на нуль".to_string());
                    }
                    left %= right;
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_power(&mut self) -> Result<f64, String> {
        let base = self.parse_unary()?;
        if matches!(self.peek(), Some(Token::Caret)) {
            self.next();
            let exp = self.parse_power()?;
            return Ok(base.powf(exp));
        }
        Ok(base)
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(Token::Plus) => {
                self.next();
                self.parse_unary()
            }
            Some(Token::Minus) => {
                self.next();
                Ok(-self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<f64, String> {
        match self.next() {
            Some(Token::Number(n)) => Ok(n),
            Some(Token::LParen) => {
                let val = self.parse_expr()?;
                match self.next() {
                    Some(Token::RParen) => Ok(val),
                    _ => Err("Очікувалась закриваюча дужка ')'".to_string()),
                }
            }
            Some(Token::Ident(name)) => {
                if matches!(self.peek(), Some(Token::LParen)) {
                    self.next();
                    let arg = self.parse_expr()?;
                    match self.next() {
                        Some(Token::RParen) => apply_fn(&name, arg),
                        _ => Err(format!("Очікувалась ')' після функції {}", name)),
                    }
                } else {
                    match name.as_str() {
                        "pi" => Ok(std::f64::consts::PI),
                        "e" => Ok(std::f64::consts::E),
                        _ => Err(format!("Невідома константа '{}'", name)),
                    }
                }
            }
            _ => Err("Неочікуваний кінець виразу".to_string()),
        }
    }
}

fn apply_fn(name: &str, x: f64) -> Result<f64, String> {
    let res = match name {
        "sqrt" => x.sqrt(),
        "abs" => x.abs(),
        "sin" => x.sin(),
        "cos" => x.cos(),
        "tan" => x.tan(),
        "ln" => x.ln(),
        "log10" | "log" => x.log10(),
        "exp" => x.exp(),
        "floor" => x.floor(),
        "ceil" => x.ceil(),
        "round" => x.round(),
        _ => return Err(format!("Невідома функція '{}'", name)),
    };
    if res.is_nan() || res.is_infinite() {
        return Err(format!("Результат функції {}({}) не є скінченним числом", name, x));
    }
    Ok(res)
}

pub fn eval_expression(input: &str) -> Result<f64, String> {
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return Err("Порожній вираз".to_string());
    }
    let mut parser = Parser { tokens, pos: 0 };
    let val = parser.parse_expr()?;
    if parser.pos < parser.tokens.len() {
        return Err("Зайві символи в кінці виразу".to_string());
    }
    if val.is_nan() || val.is_infinite() {
        return Err("Результат не є скінченним числом".to_string());
    }
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::eval_expression;

    #[test]
    fn basic_math_works() {
        assert!((eval_expression("2 + 2 * 2").unwrap() - 6.0).abs() < 1e-9);
        assert!((eval_expression("(10 + 5) / 3 + sqrt(144)").unwrap() - 17.0).abs() < 1e-9);
        assert!((eval_expression("2^10").unwrap() - 1024.0).abs() < 1e-9);
        assert!(eval_expression("1 / 0").is_err());
    }
}
