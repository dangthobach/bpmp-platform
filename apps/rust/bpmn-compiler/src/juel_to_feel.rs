//! JUEL (Camunda 7 / Flowable / Activiti) to canonical FEEL expression translator.
//!
//! Translates the safe expression subset (literals, comparisons, boolean logic,
//! property access, `empty`) into FEEL and fails closed with `BPMP-C301` on
//! unsupported Java bean/method invocations.

use std::fmt::{self, Display};

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct JuelTranslationError {
    pub code: &'static str,
    pub detail: String,
}

impl Display for JuelTranslationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for JuelTranslationError {}

/// Returns true when the raw expression is wrapped in JUEL delimiters (`${...}` or `#{...}`).
pub fn is_juel_expression(input: &str) -> bool {
    let trimmed = input.trim();
    (trimmed.starts_with("${") || trimmed.starts_with("#{")) && trimmed.ends_with('}')
}

/// Translates a JUEL expression (`${...}` or `#{...}`) into canonical FEEL.
///
/// Non-JUEL expressions are returned trimmed without modification.
///
/// # Errors
///
/// Returns `BPMP-C301` when the expression invokes a Java bean method or uses
/// unsupported JUEL syntax.
pub fn translate_juel_to_feel(input: &str) -> Result<String, JuelTranslationError> {
    let trimmed = input.trim();
    if !is_juel_expression(trimmed) {
        return Ok(trimmed.strip_prefix('=').unwrap_or(trimmed).trim().to_owned());
    }
    let body = trimmed[2..trimmed.len() - 1].trim();
    if body.is_empty() {
        return Err(JuelTranslationError {
            code: "BPMP-C301",
            detail: "empty JUEL expression".into(),
        });
    }

    let tokens = tokenize(body)?;
    for window in tokens.windows(2) {
        if let (Token::Ident(name), Token::LParen) = (&window[0], &window[1]) {
            return Err(JuelTranslationError {
                code: "BPMP-C301",
                detail: format!(
                    "JUEL bean/method invocation '{name}(...)' is not supported in canonical FEEL"
                ),
            });
        }
    }

    let mut output = Vec::with_capacity(tokens.len());
    let mut idx = 0;
    while idx < tokens.len() {
        match &tokens[idx] {
            Token::Bang if matches!(tokens.get(idx + 1), Some(Token::Ident(kw)) if kw == "empty") =>
            {
                let target = expect_operand(&tokens, idx + 2)?;
                output.push(format!("({target} != null and {target} != \"\")"));
                idx += 3;
            }
            Token::Ident(kw)
                if kw == "not"
                    && matches!(tokens.get(idx + 1), Some(Token::Ident(next)) if next == "empty") =>
            {
                let target = expect_operand(&tokens, idx + 2)?;
                output.push(format!("({target} != null and {target} != \"\")"));
                idx += 3;
            }
            Token::Ident(kw) if kw == "empty" => {
                let target = expect_operand(&tokens, idx + 1)?;
                output.push(format!("({target} = null or {target} = \"\")"));
                idx += 2;
            }
            Token::Bang => {
                let target = expect_operand(&tokens, idx + 1)?;
                output.push(format!("not({target})"));
                idx += 2;
            }
            Token::EqEq => {
                output.push("=".into());
                idx += 1;
            }
            Token::NotEq => {
                output.push("!=".into());
                idx += 1;
            }
            Token::AndAnd => {
                output.push("and".into());
                idx += 1;
            }
            Token::OrOr => {
                output.push("or".into());
                idx += 1;
            }
            Token::Ident(ident) => {
                let mapped = match ident.as_str() {
                    "eq" => "=",
                    "ne" => "!=",
                    "lt" => "<",
                    "le" => "<=",
                    "gt" => ">",
                    "ge" => ">=",
                    "and" => "and",
                    "or" => "or",
                    "not" => "not",
                    other => other,
                };
                output.push(mapped.to_owned());
                idx += 1;
            }
            Token::Str(s) => {
                output.push(format!("\"{}\"", s.replace('"', "\\\"")));
                idx += 1;
            }
            Token::Num(n) | Token::Op(n) => {
                output.push(n.clone());
                idx += 1;
            }
            Token::LParen => {
                output.push("(".into());
                idx += 1;
            }
            Token::RParen => {
                output.push(")".into());
                idx += 1;
            }
        }
    }

    Ok(output.join(" "))
}

fn expect_operand(tokens: &[Token], index: usize) -> Result<String, JuelTranslationError> {
    match tokens.get(index) {
        Some(Token::Ident(id)) => Ok(id.clone()),
        Some(Token::Str(s)) => Ok(format!("\"{}\"", s.replace('"', "\\\""))),
        Some(Token::Num(n)) => Ok(n.clone()),
        _ => Err(JuelTranslationError {
            code: "BPMP-C301",
            detail: "expected identifier or literal operand in JUEL unary expression".into(),
        }),
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
enum Token {
    Ident(String),
    Str(String),
    Num(String),
    Op(String),
    EqEq,
    NotEq,
    AndAnd,
    OrOr,
    Bang,
    LParen,
    RParen,
}

fn tokenize(input: &str) -> Result<Vec<Token>, JuelTranslationError> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '\'' || ch == '"' {
            let quote = ch;
            i += 1;
            let mut literal = String::new();
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    literal.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                if chars[i] == quote {
                    closed = true;
                    i += 1;
                    break;
                }
                literal.push(chars[i]);
                i += 1;
            }
            if !closed {
                return Err(JuelTranslationError {
                    code: "BPMP-C301",
                    detail: "unterminated string literal in JUEL expression".into(),
                });
            }
            tokens.push(Token::Str(literal));
            continue;
        }
        if ch.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            tokens.push(Token::Num(chars[start..i].iter().collect()));
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '.')
            {
                i += 1;
            }
            tokens.push(Token::Ident(chars[start..i].iter().collect()));
            continue;
        }
        let next = chars.get(i + 1).copied();
        match (ch, next) {
            ('=', Some('=')) => {
                tokens.push(Token::EqEq);
                i += 2;
            }
            ('!', Some('=')) => {
                tokens.push(Token::NotEq);
                i += 2;
            }
            ('&', Some('&')) => {
                tokens.push(Token::AndAnd);
                i += 2;
            }
            ('|', Some('|')) => {
                tokens.push(Token::OrOr);
                i += 2;
            }
            ('<', Some('=')) => {
                tokens.push(Token::Op("<=".into()));
                i += 2;
            }
            ('>', Some('=')) => {
                tokens.push(Token::Op(">=".into()));
                i += 2;
            }
            ('!', _) => {
                tokens.push(Token::Bang);
                i += 1;
            }
            ('(', _) => {
                tokens.push(Token::LParen);
                i += 1;
            }
            (')', _) => {
                tokens.push(Token::RParen);
                i += 1;
            }
            ('<' | '>' | '+' | '-' | '*' | '/', _) => {
                tokens.push(Token::Op(ch.to_string()));
                i += 1;
            }
            _ => {
                return Err(JuelTranslationError {
                    code: "BPMP-C301",
                    detail: format!("unsupported token '{ch}' in JUEL expression"),
                });
            }
        }
    }

    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_comparisons_and_boolean_operators() {
        assert_eq!(
            translate_juel_to_feel("${status == 'APPROVED' && amount >= 1000}").unwrap(),
            "status = \"APPROVED\" and amount >= 1000"
        );
        assert_eq!(
            translate_juel_to_feel("#{tier eq 'GOLD' || !isBlocked}").unwrap(),
            "tier = \"GOLD\" or not(isBlocked)"
        );
    }

    #[test]
    fn translates_empty_and_not_empty() {
        assert_eq!(
            translate_juel_to_feel("${empty comment}").unwrap(),
            "(comment = null or comment = \"\")"
        );
        assert_eq!(
            translate_juel_to_feel("${!empty customer.id}").unwrap(),
            "(customer.id != null and customer.id != \"\")"
        );
    }

    #[test]
    fn rejects_java_bean_method_invocations_with_bpmp_c301() {
        let err = translate_juel_to_feel("${execution.getVariable('x') == 'ok'}").unwrap_err();
        assert_eq!(err.code, "BPMP-C301");
        assert!(err.detail.contains("not supported"));
    }
}
