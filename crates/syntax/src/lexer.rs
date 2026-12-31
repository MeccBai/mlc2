mod lines;
pub mod token;
pub use lines::{LineTable, SourcePosition};

use chumsky::span::SimpleSpan;
use std::{fmt, ops::Range};

use crate::lexer::token::Token;
pub use logos::Logos;

pub type Span = SimpleSpan<usize>;
pub type SpannedToken = (TokenPack, Span);

#[derive(Debug, Clone, PartialEq)]
pub struct Comment {
    pub text: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lexed {
    pub lines: LineTable,
    pub tokens: Vec<SpannedToken>,
    /// Outermost brace pairs, including both braces, indexed in `tokens`.
    pub blocks: Vec<Range<usize>>,
    pub comments: Vec<Comment>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenPack {
    KeyWord(Token),
    Operator(Token),
    Ident(String),
    Data { kind: Token, text: String },
}

impl fmt::Display for TokenPack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeyWord(token) | Self::Operator(token) => write!(f, "{token}"),
            Self::Ident(ident) => write!(f, "{ident}"),
            Self::Data { text, .. } => write!(f, "{text}"),
        }
    }
}

#[derive(Debug)]
pub struct TokenError {
    pub span: Range<usize>,
    pub context: String,
    reason: Option<&'static str>,
}

impl TokenError {
    pub fn message(&self) -> String {
        if let Some(reason) = self.reason {
            return reason.into();
        }
        format!("Unrecognized token `{}`", self.context.escape_debug())
    }
}

pub const UTF8_BOM: char = '﻿';

pub fn without_utf8_bom(source: &str) -> &str {
    source.strip_prefix(UTF8_BOM).unwrap_or(source)
}

// Integer consumers (including array lengths and const arguments) share the
// decimal spelling. The original spelling remains available through the span.
fn integer_text(raw: &str) -> Result<String, &'static str> {
    let radix = match raw.as_bytes() {
        [b'0', b'x' | b'X', ..] => 16,
        [b'0', b'b' | b'B', ..] => 2,
        [b'0', b'o' | b'O', ..] => 8,
        _ if !raw.contains('_') => return Ok(raw.to_owned()),
        _ => 10,
    };
    let digits = if radix == 10 { raw } else { &raw[2..] };
    if digits.is_empty() {
        return Err("Expected digits after integer base prefix");
    }
    if digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return Err("Use a single underscore between integer digits");
    }
    let digits = digits.replace('_', "");
    if radix == 10 {
        return Ok(digits);
    }
    i128::from_str_radix(&digits, radix)
        .map(|n| n.to_string())
        .map_err(|err| match err.kind() {
            std::num::IntErrorKind::PosOverflow => "Integer literal is too large",
            _ => match radix {
                2 => "Invalid binary digit (expected 0 or 1)",
                8 => "Invalid octal digit (expected 0 through 7)",
                _ => "Invalid hexadecimal digit (expected 0-9, a-f or A-F)",
            },
        })
}

pub fn tokenize(source: &str) -> Result<Lexed, TokenError> {
    tokenize_stream(source, |_| {})
}

/// Notify discovery at a top-level terminator, before lexing the next token.
pub(crate) fn tokenize_stream(
    source: &str,
    mut statement: impl FnMut(&[SpannedToken]),
) -> Result<Lexed, TokenError> {
    let mut start = 0;
    let mut tokens = Vec::new();
    let mut comments = Vec::new();
    let mut blocks = Vec::new();
    let mut depth = 0usize;
    let mut block_start = 0;

    let mut in_attributes = false;
    let mut payload: Option<(usize, usize)> = None;
    let mut lexer = Token::lexer(source);
    // Skip the signature without shifting any token, comment or error spans.
    lexer.bump(source.len() - without_utf8_bom(source).len());
    for (token, range) in lexer.spanned() {
        let token = token.map_err(|_| TokenError {
            span: range.clone(),
            context: source[range.clone()].to_owned(),
            reason: match &source[range.clone()] {
                "&" | "^" | "~" => Some(
                    "Bitwise operator syntax is not supported. Use std::bit functions for bit operations and separate match arms for alternatives",
                ),
                _ => None,
            },
        })?;

        // Preserve the source slice exactly. Logos already splits strings as
        // single tokens, so parentheses inside quoted arguments do not nest.
        if let Some((start, depth)) = &mut payload {
            match token {
                Token::LParen => *depth += 1,
                Token::RParen => *depth -= 1,
                _ => {}
            }
            if *depth != 0 {
                continue;
            }
            let span = *start..range.start;
            tokens.push((
                TokenPack::Data {
                    kind: Token::AttributeArgs,
                    text: source[span.clone()].to_owned(),
                },
                span.into(),
            ));
            payload = None;
        } else if token == Token::AttributeStart {
            in_attributes = true;
        } else if token == Token::AttributeEnd {
            in_attributes = false;
        } else if in_attributes
            && token == Token::LParen
            && matches!(
                tokens.as_slice(),
                [
                    ..,
                    (TokenPack::Ident(_), _),
                    (TokenPack::Operator(Token::ColonColon), _),
                    (TokenPack::Ident(_), _)
                ]
            )
        {
            payload = Some((range.end, 1usize));
        }
        if token.is_comment() {
            let start = source[..range.start]
                .rfind(['\r', '\n'])
                .map_or(0, |i| i + 1);
            if token == Token::MultiLineComment
                || !without_utf8_bom(&source[start..range.start])
                    .trim()
                    .is_empty()
            {
                return Err(comment_error(
                    source,
                    range,
                    "Comments must be standalone // lines",
                ));
            }
            comments.push(Comment {
                text: source[range.clone()].to_owned(),
                span: range.into(),
            });
            continue;
        }

        let packed = match token {
            Token::LBrace => {
                if depth == 0 {
                    block_start = tokens.len();
                }
                depth += 1;
                TokenPack::KeyWord(token)
            }
            // Leave unmatched braces in the token stream for parser diagnostics.
            Token::RBrace if depth != 0 => {
                depth -= 1;
                if depth == 0 {
                    blocks.push(block_start..tokens.len() + 1);
                }
                TokenPack::KeyWord(token)
            }
            Token::IntLiteral => {
                let raw = &source[range.clone()];
                // A signature slot is a decimal label. Preserve the spelling
                // for its parser instead of converting a radix-prefixed value.
                let text = if matches!(
                    tokens.last(),
                    Some((TokenPack::Operator(Token::Association), _))
                ) {
                    raw.to_owned()
                } else {
                    integer_text(raw).map_err(|reason| TokenError {
                        span: range.clone(),
                        context: raw.to_owned(),
                        reason: Some(reason),
                    })?
                };
                TokenPack::Data { kind: token, text }
            }
            Token::Environment
                if matches!(
                    tokens.last(),
                    Some((TokenPack::Operator(Token::ColonColon), _))
                ) =>
            {
                TokenPack::Ident("env".into())
            }
            Token::Ident => TokenPack::Ident(source[range.clone()].to_owned()),
            token if token.is_operator() => TokenPack::Operator(token),
            token if token.is_data() => TokenPack::Data {
                kind: token,
                text: source[range.clone()].to_owned(),
            },
            token => TokenPack::KeyWord(token),
        };

        tokens.push((packed, range.into()));
        if depth == 0 && !in_attributes {
            match tokens.last().unwrap().0 {
                TokenPack::KeyWord(Token::Semicolon) => {
                    statement(&tokens[start..]);
                    start = tokens.len();
                }
                TokenPack::KeyWord(Token::RBrace) => start = tokens.len(),
                _ => {}
            }
        }
    }

    for comment in &comments {
        let gap = tokens.partition_point(|(_, span): &SpannedToken| span.end <= comment.span.start);
        let before = gap.checked_sub(1).map(|index| &tokens[index].0);
        let after = tokens.get(gap).map(|(token, _)| token);
        if !comment_boundary(before, after) {
            return Err(comment_error(
                source,
                comment.span.into_range(),
                "Comment must be at a declaration, statement or list boundary",
            ));
        }
    }

    Ok(Lexed {
        tokens,
        blocks,
        comments,
        lines: LineTable::new(source),
    })
}

fn comment_error(source: &str, span: Range<usize>, reason: &'static str) -> TokenError {
    TokenError {
        context: source[span.clone()].into(),
        span,
        reason: Some(reason),
    }
}

fn comment_boundary(before: Option<&TokenPack>, after: Option<&TokenPack>) -> bool {
    use Token::*;
    use TokenPack::{KeyWord, Operator};
    match (before, after) {
        (None, _) | (_, None) => true,
        (
            Some(
                KeyWord(Semicolon | LBrace | RBrace | AttributeEnd | LParen | LeftBracket)
                | Operator(Comma),
            ),
            _,
        ) => true,
        (_, Some(KeyWord(RParen | RightBracket | RBrace))) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_use_final_token_indices_and_ignore_opaque_contents() {
        let source = r#"// {
#[driver::attr({{{)]#
func f(){ if(true){ print("}"); } }
unit U { pub n:i32; }"#;
        let lexed = tokenize(source).unwrap();
        let bodies: Vec<_> = lexed
            .blocks
            .iter()
            .map(|block| {
                let tokens = &lexed.tokens[block.clone()];
                &source[tokens[0].1.start..tokens.last().unwrap().1.end]
            })
            .collect();
        assert_eq!(bodies, [r#"{ if(true){ print("}"); } }"#, "{ pub n:i32; }"]);
    }

    #[test]
    fn integer_bases_preserve_spans_and_share_decimal_values() {
        for (raw, expected) in [
            ("0xFf_00", "65280"),
            ("0X2A", "42"),
            ("0b10_10", "10"),
            ("0B11", "3"),
            ("0o7_55", "493"),
            ("0O12", "10"),
            ("012", "012"),
            ("1_000", "1000"),
            ("0xFFFF_FFFF_FFFF_FFFF", "18446744073709551615"),
        ] {
            let source = format!("-{raw};");
            let lexed = tokenize(&source).unwrap();
            let (token, span) = &lexed.tokens[1];
            assert_eq!(&source[span.into_range()], raw);
            assert!(
                matches!(token, TokenPack::Data {kind: Token::IntLiteral,text} if text == expected),
                "{raw}"
            );
        }
        for raw in ["1e3", "1.5", ".5", "1.e-2"] {
            assert!(matches!(
                tokenize(raw).unwrap().tokens.as_slice(),
                [(
                    TokenPack::Data {
                        kind: Token::FloatLiteral,
                        ..
                    },
                    _
                )]
            ));
        }
    }

    #[test]
    fn malformed_integer_is_one_diagnostic() {
        for raw in [
            "0x",
            "0B",
            "0o",
            "0b102",
            "0O89",
            "0xFFg",
            "0x_FF",
            "0b1_",
            "0o1__0",
            "12_",
            "1__2",
            "0x80000000000000000000000000000000",
        ] {
            let err = tokenize(&format!("n = {raw};")).unwrap_err();
            assert_eq!(err.span, 4..4 + raw.len(), "{raw}");
            assert_eq!(err.context, raw);
        }
    }

    #[test]
    fn rejects_inline_block_and_expression_comments() {
        for source in [
            "func main() {} // trailing",
            "/* block */\nfunc main() {}",
            "func main(){var x = 1 +\n// operand\n2;}",
        ] {
            assert!(
                tokenize(source).unwrap_err().message().contains("Comment"),
                "{source}"
            );
        }
    }

    #[test]
    fn windows_line_endings_preserve_original_offsets() {
        let source = "func main() {\r\n    // comment\r\n    var text = \"hello\";\r\n}\r\n";
        let lexed = tokenize(source).unwrap();
        let variable = lexed
            .tokens
            .iter()
            .find(|(token, _)| matches!(token, TokenPack::KeyWord(Token::Variable)))
            .unwrap();
        assert_eq!(variable.1.start, source.find("var").unwrap());
        assert_eq!(
            lexed.lines.span_start(variable.1),
            Some(SourcePosition { line: 3, column: 5 })
        );
        assert_eq!(&source[variable.1.into_range()], "var");
        let (module, errors) = crate::parser::parse(&lexed.tokens, source.len());
        assert!(errors.is_empty(), "{errors:?}");
        assert!(module.is_some());
        assert_eq!(lexed.comments.len(), 1);
        assert_eq!(lexed.comments[0].text, "// comment");
    }

    #[test]
    fn leading_utf8_bom_preserves_token_comment_and_error_offsets() {
        let source = "\u{feff}func main() {}\r\n// keep";
        let lexed = tokenize(source).unwrap();
        let span = lexed.tokens[0].1;
        assert_eq!(span.start, UTF8_BOM.len_utf8());
        assert_eq!(&source[span.into_range()], "func");
        assert_eq!(
            lexed.lines.span_start(span),
            Some(SourcePosition { line: 1, column: 1 })
        );
        let comment = &lexed.comments[0];
        assert_eq!(&source[comment.span.into_range()], "// keep");
        assert!(tokenize("\u{feff}").unwrap().tokens.is_empty());
        let invalid = "\u{feff}func\u{feff}";
        let error = tokenize(invalid).unwrap_err();
        assert_eq!(error.span, 7..10);
        assert_eq!(&invalid[error.span], "\u{feff}");
    }

    #[test]
    fn retains_comment_text_and_source_span_outside_the_parser_stream() {
        let source = "var a = 1;\n// keep me\n// and me\nvar b = 2;";
        let lexed = tokenize(source).unwrap();

        assert_eq!(lexed.comments.len(), 2);
        assert_eq!(lexed.comments[0].text, "// keep me");
        assert_eq!(lexed.comments[1].text, "// and me");
        for comment in &lexed.comments {
            assert_eq!(&source[comment.span.into_range()], comment.text);
        }
        assert!(lexed.tokens.iter().all(|(token, _)| !matches!(
            token,
            TokenPack::KeyWord(Token::SingleLineComment | Token::MultiLineComment)
        )));
    }
}
