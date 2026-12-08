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

fn is_juel_keyword(name: &str) -> bool {
    matches!(
        name,
        "and" | "or" | "not" | "empty" | "eq" | "ne" | "lt" | "le" | "gt" | "ge" | "mod" | "div"
    )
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
    reject_bean_invocations(&tokens)?;
    emit_feel_tokens(&tokens)
}

fn reject_bean_invocations(tokens: &[Token]) -> Result<(), JuelTranslationError> {
    for window in tokens.windows(2) {
        if let (Token::Ident(name), Token::LParen) = (&window[0], &window[1]) {
            if !is_juel_keyword(name) {
                return Err(JuelTranslationError {
                    code: "BPMP-C301",
                    detail: format!(
                        "JUEL bean/method invocation '{name}(...)' is not supported in canonical FEEL"
                    ),
                });
            }
        }
    }
    Ok(())
}

fn emit_feel_tokens(tokens: &[Token]) -> Result<String, JuelTranslationError> {
    let mut output = Vec::with_capacity(tokens.len());
    let mut idx = 0;
    while idx < tokens.len() {
        match &tokens[idx] {
            Token::Bang
                if matches!(tokens.get(idx + 1), Some(Token::Ident(kw)) if kw == "empty") =>
            {
                let target = expect_operand(tokens, idx + 2)?;
                output.push(format!("({target} != null and {target} != \"\")"));
                idx += 3;
            }
            Token::Ident(kw)
                if kw == "not"
                    && matches!(tokens.get(idx + 1), Some(Token::Ident(next)) if next == "empty") =>
            {
                let target = expect_operand(tokens, idx + 2)?;
                output.push(format!("({target} != null and {target} != \"\")"));
                idx += 3;
            }
            Token::Ident(kw) if kw == "empty" => {
                let target = expect_operand(tokens, idx + 1)?;
                output.push(format!("({target} = null or {target} = \"\")"));
                idx += 2;
            }
            Token::Bang => {
                let target = expect_operand(tokens, idx + 1)?;
                output.push(format!("not({target})"));
                idx += 2;
            }
            token => {
                output.push(format_simple_token(token));
                idx += 1;
            }
        }
    }
    Ok(output.join(" "))
}

fn format_simple_token(token: &Token) -> String {
    match token {
        Token::EqEq => "=".into(),
        Token::NotEq => "!=".into(),
        Token::AndAnd => "and".into(),
        Token::OrOr => "or".into(),
        Token::Ident(ident) => match ident.as_str() {
            "eq" => "=",
            "ne" => "!=",
            "lt" => "<",
            "le" => "<=",
            "gt" => ">",
            "ge" => ">=",
            other => other,
        }
        .to_owned(),
        Token::Str(s) => format!("\"{}\"", s.replace('"', "\\\"")),
        Token::Num(n) | Token::Op(n) => n.clone(),
        Token::LParen => "(".into(),
        Token::RParen => ")".into(),
        Token::Bang => "not".into(),
    }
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

fn scan_string(chars: &[char], start: usize) -> Result<(Token, usize), JuelTranslationError> {
    let quote = chars[start];
    let mut i = start + 1;
    let mut literal = String::new();
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            literal.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if chars[i] == quote {
            return Ok((Token::Str(literal), i + 1));
        }
        literal.push(chars[i]);
        i += 1;
    }
    Err(JuelTranslationError {
        code: "BPMP-C301",
        detail: "unterminated string literal in JUEL expression".into(),
    })
}

fn scan_operator(ch: char, next: Option<char>) -> Result<(Token, usize), JuelTranslationError> {
    let matched = match (ch, next) {
        ('=', Some('=')) => (Token::EqEq, 2),
        ('!', Some('=')) => (Token::NotEq, 2),
        ('&', Some('&')) => (Token::AndAnd, 2),
        ('|', Some('|')) => (Token::OrOr, 2),
        ('<', Some('=')) => (Token::Op("<=".into()), 2),
        ('>', Some('=')) => (Token::Op(">=".into()), 2),
        ('!', _) => (Token::Bang, 1),
        ('(', _) => (Token::LParen, 1),
        (')', _) => (Token::RParen, 1),
        ('<' | '>' | '+' | '-' | '*' | '/', _) => (Token::Op(ch.to_string()), 1),
        _ => {
            return Err(JuelTranslationError {
                code: "BPMP-C301",
                detail: format!("unsupported token '{ch}' in JUEL expression"),
            });
        }
    };
    Ok(matched)
}

fn tokenize(input: &str) -> Result<Vec<Token>, JuelTranslationError> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch == '\'' || ch == '"' {
            let (tok, next_i) = scan_string(&chars, i)?;
            tokens.push(tok);
            i = next_i;
        } else if ch.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            tokens.push(Token::Num(chars[start..i].iter().collect()));
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '.')
            {
                i += 1;
            }
            tokens.push(Token::Ident(chars[start..i].iter().collect()));
        } else {
            let (tok, step) = scan_operator(ch, chars.get(i + 1).copied())?;
            tokens.push(tok);
            i += step;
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
    fn translates_grouped_boolean_keywords_without_false_bean_rejection() {
        assert_eq!(
            translate_juel_to_feel("${a and (b or c)}").unwrap(),
            "a and ( b or c )"
        );
        assert_eq!(
            translate_juel_to_feel("${not (x == 1)}").unwrap(),
            "not ( x = 1 )"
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
