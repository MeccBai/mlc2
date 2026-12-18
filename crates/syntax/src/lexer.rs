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

pub fn tokenize(source: &str) -> Result<Lexed, TokenError> {
    let mut tokens = Vec::new();
    let mut comments = Vec::new();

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
                "&" | "|" | "^" | "~" => Some(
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
            Token::Ident => TokenPack::Ident(source[range.clone()].to_owned()),
            token if token.is_operator() => TokenPack::Operator(token),
            token if token.is_data() => TokenPack::Data {
                kind: token,
                text: source[range.clone()].to_owned(),
            },
            token => TokenPack::KeyWord(token),
        };

        tokens.push((packed, range.into()));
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
