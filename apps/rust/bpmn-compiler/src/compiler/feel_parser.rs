//! Bounded ahead-of-time lexer and recursive-descent parser for the BPMP FEEL subset.
//!
//! Produces canonical `bpmp.wir.v1.FeelExpr` AST nodes with zero runtime parsing.

use bpmp_contracts::wir::v1::{
    FeelBinaryExpr, FeelBinaryOperator, FeelConditionalExpr, FeelExpr, FeelFunctionCall,
    FeelInRangeExpr, FeelListExpr, FeelLiteral, FeelMapEntry, FeelMapExpr, FeelPathRef,
    FeelUnaryExpr, FeelUnaryOperator, feel_expr, feel_literal,
};

const MAX_TOKENS: usize = 1_024;
const MAX_DEPTH: usize = 64;

const ALLOWED_FUNCTIONS: &[&str] = &[
    "abs",
    "all",
    "any",
    "append",
    "ceiling",
    "contains",
    "count",
    "ends_with",
    "floor",
    "is_null",
    "list_contains",
    "lower_case",
    "max",
    "mean",
    "min",
    "not",
    "reverse",
    "starts_with",
    "string",
    "string_length",
    "substring",
    "sum",
    "trim",
    "upper_case",
];

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    Integer(i64),
    Decimal(String),
    String(String),
    True,
    False,
    Null,
    And,
    Or,
    Not,
    In,
    Between,
    If,
    Then,
    Else,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Dot,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
}

/// Parses a FEEL subset expression into a canonical WIR [`FeelExpr`].
///
/// Under [`crate::CompilationProfile::Strict`], legacy JUEL expressions
/// (`${...}` / `#{...}`) are rejected rather than translated. Under
/// [`crate::CompilationProfile::Standard`], safe JUEL expressions are
/// translated into canonical FEEL before parsing.
///
/// # Errors
///
/// Returns a descriptive error string when the expression violates syntax,
/// uses JUEL under the Strict profile, references an unknown function, or
/// exceeds safety bounds.
pub(super) fn parse_feel_expression_for_profile(
    input: &str,
    profile: crate::CompilationProfile,
) -> Result<FeelExpr, String> {
    if profile == crate::CompilationProfile::Strict
        && crate::juel_to_feel::is_juel_expression(input)
    {
        return Err(
            "JUEL expressions (${...} / #{...}) are rejected under Strict compilation profile; use FEEL or Standard profile"
                .into(),
        );
    }
    let translated = if profile == crate::CompilationProfile::Standard {
        crate::juel_to_feel::translate_juel_to_feel(input).map_err(|error| error.to_string())?
    } else {
        input.to_owned()
    };
    let trimmed = translated.trim();
    if trimmed.is_empty() {
        return Err("FEEL expression must not be empty".into());
    }
    let tokens = tokenize(trimmed)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        depth: 0,
    };
    let expr = parser.parse_expr()?;
    if parser.pos != parser.tokens.len() {
        return Err(format!(
            "unexpected trailing token `{:?}` in FEEL expression",
            parser.tokens[parser.pos]
        ));
    }
    Ok(expr)
}

/// Parses a FEEL subset expression using the Standard profile (translating safe JUEL).
///
/// # Errors
///
/// Returns a descriptive error string when the expression violates syntax,
/// references an unknown function, or exceeds safety bounds.
pub(super) fn parse_feel_expression(input: &str) -> Result<FeelExpr, String> {
    parse_feel_expression_for_profile(input, crate::CompilationProfile::Standard)
}

#[allow(clippy::too_many_lines)]
fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let bytes = input.as_bytes();
    let mut idx = 0_usize;
    let mut tokens = Vec::new();
    while idx < bytes.len() {
        if tokens.len() >= MAX_TOKENS {
            return Err("FEEL expression exceeds maximum token count".into());
        }
        let ch = bytes[idx];
        if ch.is_ascii_whitespace() {
            idx += 1;
            continue;
        }
        match ch {
            b'(' => {
                tokens.push(Token::LParen);
                idx += 1;
            }
            b')' => {
                tokens.push(Token::RParen);
                idx += 1;
            }
            b'[' => {
                tokens.push(Token::LBracket);
                idx += 1;
            }
            b']' => {
                tokens.push(Token::RBracket);
                idx += 1;
            }
            b'{' => {
                tokens.push(Token::LBrace);
                idx += 1;
            }
            b'}' => {
                tokens.push(Token::RBrace);
                idx += 1;
            }
            b',' => {
                tokens.push(Token::Comma);
                idx += 1;
            }
            b':' => {
                tokens.push(Token::Colon);
                idx += 1;
            }
            b'.' => {
                tokens.push(Token::Dot);
                idx += 1;
            }
            b'+' => {
                tokens.push(Token::Plus);
                idx += 1;
            }
            b'-' => {
                tokens.push(Token::Minus);
                idx += 1;
            }
            b'*' => {
                tokens.push(Token::Star);
                idx += 1;
            }
            b'/' => {
                tokens.push(Token::Slash);
                idx += 1;
            }
            b'%' => {
                tokens.push(Token::Percent);
                idx += 1;
            }
            b'=' => {
                if idx + 1 < bytes.len() && bytes[idx + 1] == b'=' {
                    idx += 2;
                } else {
                    idx += 1;
                }
                tokens.push(Token::Eq);
            }
            b'!' => {
                if idx + 1 < bytes.len() && bytes[idx + 1] == b'=' {
                    tokens.push(Token::Neq);
                    idx += 2;
                } else {
                    tokens.push(Token::Not);
                    idx += 1;
                }
            }
            b'<' => {
                if idx + 1 < bytes.len() && bytes[idx + 1] == b'=' {
                    tokens.push(Token::Lte);
                    idx += 2;
                } else {
                    tokens.push(Token::Lt);
                    idx += 1;
                }
            }
            b'>' => {
                if idx + 1 < bytes.len() && bytes[idx + 1] == b'=' {
                    tokens.push(Token::Gte);
                    idx += 2;
                } else {
                    tokens.push(Token::Gt);
                    idx += 1;
                }
            }
            b'&' if idx + 1 < bytes.len() && bytes[idx + 1] == b'&' => {
                tokens.push(Token::And);
                idx += 2;
            }
            b'|' if idx + 1 < bytes.len() && bytes[idx + 1] == b'|' => {
                tokens.push(Token::Or);
                idx += 2;
            }
            b'"' | b'\'' => {
                let quote = ch;
                idx += 1;
                let mut value = String::new();
                let mut closed = false;
                while idx < bytes.len() {
                    let b = bytes[idx];
                    if b == b'\\' && idx + 1 < bytes.len() {
                        let escaped = bytes[idx + 1];
                        match escaped {
                            b'n' => value.push('\n'),
                            b't' => value.push('\t'),
                            b'r' => value.push('\r'),
                            b'\\' => value.push('\\'),
                            b'"' => value.push('"'),
                            b'\'' => value.push('\''),
                            other => value.push(char::from(other)),
                        }
                        idx += 2;
                    } else if b == quote {
                        idx += 1;
                        closed = true;
                        break;
                    } else {
                        let rest = &input[idx..];
                        let Some(c) = rest.chars().next() else {
                            break;
                        };
                        value.push(c);
                        idx += c.len_utf8();
                    }
                }
                if !closed {
                    return Err("unterminated string literal in FEEL expression".into());
                }
                tokens.push(Token::String(value));
            }
            b'0'..=b'9' => {
                let start = idx;
                while idx < bytes.len() && bytes[idx].is_ascii_digit() {
                    idx += 1;
                }
                if idx + 1 < bytes.len()
                    && bytes[idx] == b'.'
                    && bytes[idx + 1].is_ascii_digit()
                {
                    idx += 1;
                    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
                        idx += 1;
                    }
                    tokens.push(Token::Decimal(input[start..idx].to_owned()));
                } else {
                    let parsed = input[start..idx]
                        .parse::<i64>()
                        .map_err(|_| format!("invalid integer `{}`", &input[start..idx]))?;
                    tokens.push(Token::Integer(parsed));
                }
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = idx;
                while idx < bytes.len()
                    && (bytes[idx].is_ascii_alphanumeric() || bytes[idx] == b'_')
                {
                    idx += 1;
                }
                let word = &input[start..idx];
                let token = match word {
                    "true" => Token::True,
                    "false" => Token::False,
                    "null" => Token::Null,
                    "and" => Token::And,
                    "or" => Token::Or,
                    "not" => Token::Not,
                    "in" => Token::In,
                    "between" => Token::Between,
                    "if" => Token::If,
                    "then" => Token::Then,
                    "else" => Token::Else,
                    other => Token::Ident(other.to_owned()),
                };
                tokens.push(token);
            }
            other => {
                return Err(format!(
                    "unexpected character `{}` in FEEL expression",
                    char::from(other)
                ));
            }
        }
    }
    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let tok = self.tokens.get(self.pos)?.clone();
        self.pos += 1;
        Some(tok)
    }

    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("FEEL expression exceeds maximum nesting depth".into());
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn expect(&mut self, expected: &Token) -> Result<(), String> {
        match self.next() {
            Some(ref tok) if tok == expected => Ok(()),
            other => Err(format!("expected `{expected:?}`, found `{other:?}`")),
        }
    }

    fn parse_expr(&mut self) -> Result<FeelExpr, String> {
        self.enter()?;
        let result = if matches!(self.peek(), Some(Token::If)) {
            self.next();
            let condition = self.parse_or()?;
            self.expect(&Token::Then)?;
            let then_branch = self.parse_expr()?;
            self.expect(&Token::Else)?;
            let else_branch = self.parse_expr()?;
            Ok(FeelExpr {
                expr: Some(feel_expr::Expr::Conditional(Box::new(FeelConditionalExpr {
                    condition: Some(Box::new(condition)),
                    then_branch: Some(Box::new(then_branch)),
                    else_branch: Some(Box::new(else_branch)),
                }))),
            })
        } else {
            self.parse_or()
        };
        self.leave();
        result
    }

    fn parse_or(&mut self) -> Result<FeelExpr, String> {
        let mut lhs = self.parse_and()?;
        while matches!(self.peek(), Some(Token::Or)) {
            self.next();
            let rhs = self.parse_and()?;
            lhs = binary(FeelBinaryOperator::Or, lhs, rhs);
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<FeelExpr, String> {
        let mut lhs = self.parse_comparison()?;
        while matches!(self.peek(), Some(Token::And)) {
            self.next();
            let rhs = self.parse_comparison()?;
            lhs = binary(FeelBinaryOperator::And, lhs, rhs);
        }
        Ok(lhs)
    }

    fn parse_comparison(&mut self) -> Result<FeelExpr, String> {
        let lhs = self.parse_additive()?;
        match self.peek() {
            Some(Token::Eq) => {
                self.next();
                Ok(binary(FeelBinaryOperator::Eq, lhs, self.parse_additive()?))
            }
            Some(Token::Neq) => {
                self.next();
                Ok(binary(FeelBinaryOperator::Neq, lhs, self.parse_additive()?))
            }
            Some(Token::Lt) => {
                self.next();
                Ok(binary(FeelBinaryOperator::Lt, lhs, self.parse_additive()?))
            }
            Some(Token::Lte) => {
                self.next();
                Ok(binary(FeelBinaryOperator::Lte, lhs, self.parse_additive()?))
            }
            Some(Token::Gt) => {
                self.next();
                Ok(binary(FeelBinaryOperator::Gt, lhs, self.parse_additive()?))
            }
            Some(Token::Gte) => {
                self.next();
                Ok(binary(FeelBinaryOperator::Gte, lhs, self.parse_additive()?))
            }
            Some(Token::In) => {
                self.next();
                Ok(binary(FeelBinaryOperator::In, lhs, self.parse_additive()?))
            }
            Some(Token::Between) => {
                self.next();
                let lower = self.parse_additive()?;
                self.expect(&Token::And)?;
                let upper = self.parse_additive()?;
                Ok(FeelExpr {
                    expr: Some(feel_expr::Expr::InRange(Box::new(FeelInRangeExpr {
                        target: Some(Box::new(lhs)),
                        lower: Some(Box::new(lower)),
                        upper: Some(Box::new(upper)),
                        lower_inclusive: true,
                        upper_inclusive: true,
                    }))),
                })
            }
            _ => Ok(lhs),
        }
    }

    fn parse_additive(&mut self) -> Result<FeelExpr, String> {
        let mut lhs = self.parse_multiplicative()?;
        loop {
            match self.peek() {
                Some(Token::Plus) => {
                    self.next();
                    let rhs = self.parse_multiplicative()?;
                    lhs = binary(FeelBinaryOperator::Add, lhs, rhs);
                }
                Some(Token::Minus) => {
                    self.next();
                    let rhs = self.parse_multiplicative()?;
                    lhs = binary(FeelBinaryOperator::Sub, lhs, rhs);
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_multiplicative(&mut self) -> Result<FeelExpr, String> {
        let mut lhs = self.parse_unary()?;
        loop {
            match self.peek() {
                Some(Token::Star) => {
                    self.next();
                    let rhs = self.parse_unary()?;
                    lhs = binary(FeelBinaryOperator::Mul, lhs, rhs);
                }
                Some(Token::Slash) => {
                    self.next();
                    let rhs = self.parse_unary()?;
                    lhs = binary(FeelBinaryOperator::Div, lhs, rhs);
                }
                Some(Token::Percent) => {
                    self.next();
                    let rhs = self.parse_unary()?;
                    lhs = binary(FeelBinaryOperator::Mod, lhs, rhs);
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<FeelExpr, String> {
        match self.peek() {
            Some(Token::Not) => {
                self.next();
                let operand = self.parse_unary()?;
                Ok(FeelExpr {
                    expr: Some(feel_expr::Expr::Unary(Box::new(FeelUnaryExpr {
                        operator: FeelUnaryOperator::Not.into(),
                        operand: Some(Box::new(operand)),
                    }))),
                })
            }
            Some(Token::Minus) => {
                self.next();
                let operand = self.parse_unary()?;
                Ok(FeelExpr {
                    expr: Some(feel_expr::Expr::Unary(Box::new(FeelUnaryExpr {
                        operator: FeelUnaryOperator::Negate.into(),
                        operand: Some(Box::new(operand)),
                    }))),
                })
            }
            _ => self.parse_primary(),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn parse_primary(&mut self) -> Result<FeelExpr, String> {
        let Some(token) = self.next() else {
            return Err("unexpected end of FEEL expression".into());
        };
        match token {
            Token::True => Ok(literal(feel_literal::Value::BooleanValue(true))),
            Token::False => Ok(literal(feel_literal::Value::BooleanValue(false))),
            Token::Null => Ok(literal(feel_literal::Value::NullValue(true))),
            Token::Integer(n) => Ok(literal(feel_literal::Value::IntegerValue(n))),
            Token::Decimal(raw) => Ok(literal(feel_literal::Value::DecimalValue(raw))),
            Token::String(text) => Ok(literal(feel_literal::Value::StringValue(text))),
            Token::LParen => {
                let inner = self.parse_expr()?;
                self.expect(&Token::RParen)?;
                Ok(inner)
            }
            Token::LBracket => {
                let mut items = Vec::new();
                if !matches!(self.peek(), Some(Token::RBracket)) {
                    loop {
                        items.push(self.parse_expr()?);
                        if matches!(self.peek(), Some(Token::Comma)) {
                            self.next();
                        } else {
                            break;
                        }
                    }
                }
                self.expect(&Token::RBracket)?;
                Ok(FeelExpr {
                    expr: Some(feel_expr::Expr::List(FeelListExpr { items })),
                })
            }
            Token::LBrace => {
                let mut entries = Vec::new();
                if !matches!(self.peek(), Some(Token::RBrace)) {
                    loop {
                        let key = match self.next() {
                            Some(Token::Ident(k) | Token::String(k)) => k,
                            other => {
                                return Err(format!(
                                    "expected map key identifier or string, found `{other:?}`"
                                ));
                            }
                        };
                        self.expect(&Token::Colon)?;
                        let value = self.parse_expr()?;
                        entries.push(FeelMapEntry {
                            key,
                            value: Some(value),
                        });
                        if matches!(self.peek(), Some(Token::Comma)) {
                            self.next();
                        } else {
                            break;
                        }
                    }
                }
                self.expect(&Token::RBrace)?;
                entries.sort_unstable_by(|a, b| a.key.cmp(&b.key));
                Ok(FeelExpr {
                    expr: Some(feel_expr::Expr::Map(FeelMapExpr { entries })),
                })
            }
            Token::Ident(name) => {
                if matches!(self.peek(), Some(Token::LParen)) {
                    if !ALLOWED_FUNCTIONS.contains(&name.as_str()) {
                        return Err(format!("unsupported FEEL function `{name}`"));
                    }
                    self.next();
                    let mut arguments = Vec::new();
                    if !matches!(self.peek(), Some(Token::RParen)) {
                        loop {
                            arguments.push(self.parse_expr()?);
                            if matches!(self.peek(), Some(Token::Comma)) {
                                self.next();
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(&Token::RParen)?;
                    Ok(FeelExpr {
                        expr: Some(feel_expr::Expr::FunctionCall(FeelFunctionCall {
                            name,
                            arguments,
                        })),
                    })
                } else {
                    let mut segments = vec![name];
                    while matches!(self.peek(), Some(Token::Dot)) {
                        self.next();
                        match self.next() {
                            Some(Token::Ident(seg)) => segments.push(seg),
                            Some(Token::Integer(idx)) if idx >= 0 => segments.push(idx.to_string()),
                            other => {
                                return Err(format!(
                                    "expected property or index after `.`, found `{other:?}`"
                                ));
                            }
                        }
                    }
                    Ok(FeelExpr {
                        expr: Some(feel_expr::Expr::PathRef(FeelPathRef { segments })),
                    })
                }
            }
            other => Err(format!("unexpected token `{other:?}` in FEEL expression")),
        }
    }
}

const fn literal(value: feel_literal::Value) -> FeelExpr {
    FeelExpr {
        expr: Some(feel_expr::Expr::Literal(FeelLiteral { value: Some(value) })),
    }
}

fn binary(operator: FeelBinaryOperator, left: FeelExpr, right: FeelExpr) -> FeelExpr {
    FeelExpr {
        expr: Some(feel_expr::Expr::Binary(Box::new(FeelBinaryExpr {
            operator: operator.into(),
            left: Some(Box::new(left)),
            right: Some(Box::new(right)),
        }))),
    }
}
