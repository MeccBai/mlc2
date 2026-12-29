//! The editor may contain incomplete tokens or invalid statements. Scan its
//! actual bytes and attach saved semantic kinds only to exact identifier spans.
use super::{Buffer, Snapshot, TokenPack, View};
use crate::lsp::LEGEND;
use mlc_syntax::lexer::{Logos, token::Token, without_utf8_bom};
use serde_json::{Value, json};

pub(super) fn primitive(name: &str) -> bool {
    matches!(
        name,
        "i8" | "i16"
            | "i32"
            | "i64"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "f32"
            | "f64"
            | "bool"
            | "str"
    )
}

impl Snapshot {
    pub(in crate::lsp) fn source(&self) -> &str {
        &self.files[&self.file].text
    }
}

fn identifier(name: &str, prev: Option<&Token>, next: Option<&Token>) -> &'static str {
    match (prev, next) {
        (_, Some(Token::LogicalNot)) => "macro",
        (Some(Token::Dot | Token::Arrow), Some(Token::LParen)) => "method",
        (Some(Token::Dot | Token::Arrow), _) => "property",
        (Some(Token::Unit), _) => "class",
        (Some(Token::Enum), _) => "enum",
        (Some(Token::Union | Token::Impl | Token::Generic), _) => "type",
        (Some(Token::Function), _) | (_, Some(Token::LParen)) => "function",
        _ if primitive(name) => "type",
        (_, Some(Token::ColonColon)) => "namespace",
        _ => "variable",
    }
}

pub(in crate::lsp) fn tokens(
    text: &str,
    snapshot: Option<&Snapshot>,
    buffer: Option<&Buffer>,
) -> Value {
    let view = snapshot.map(|s| View::new(s.source(), buffer));
    let mut saved = snapshot
        .into_iter()
        .flat_map(|s| {
            s.files[&s.file]
                .lexed
                .tokens
                .iter()
                .enumerate()
                .filter_map(|(i, (token, span))| {
                    if !matches!(token, TokenPack::Ident(_)) {
                        return None;
                    }
                    Some((view.as_ref()?.project(span.start..span.end)?, i))
                })
        })
        .peekable();
    let text = view.as_ref().map_or(text, |v| v.text);
    let bom = text.len() - without_utf8_bom(text).len();
    let mut lexer = Token::lexer(text);
    lexer.bump(bom);
    let mut live = lexer.spanned().peekable();
    let mut previous = None;
    let mut encoder = Encoder {
        data: Vec::new(),
        offset: bom,
    };
    while let Some((token, span)) = live.next() {
        let kind = match &token {
            Ok(Token::Ident) => {
                while saved.peek().is_some_and(|(r, _)| r.start < span.start) {
                    saved.next();
                }
                match (saved.peek(), snapshot) {
                    (Some((r, i)), Some(s)) if *r == span => s.identifier_kind(*i),
                    _ => identifier(
                        &text[span.clone()],
                        previous.as_ref(),
                        live.peek().and_then(|(t, _)| t.as_ref().ok()),
                    ),
                }
            }
            Ok(Token::IntLiteral | Token::FloatLiteral) => "number",
            Ok(Token::StringLiteral) => "string",
            Ok(t) if t.is_comment() => "comment",
            Ok(t) if t.is_operator() => "operator",
            Ok(_) => "keyword",
            Err(_) if text[span.clone()].starts_with('"') => "string",
            Err(_) => {
                previous = None;
                continue;
            }
        };
        encoder.push(text, span, kind);
        previous = token.ok();
    }
    json!({"data":encoder.data})
}

// LSP positions are delta-encoded UTF-16 units. Walk gaps once instead of
// rescanning the line prefix for every token.
struct Encoder {
    data: Vec<usize>,
    offset: usize,
}
impl Encoder {
    fn push(&mut self, source: &str, span: std::ops::Range<usize>, kind: &str) {
        let index = LEGEND
            .iter()
            .position(|k| *k == kind)
            .expect("registered highlight kind");
        let mut start = span.start;
        for line in source[span].split_inclusive('\n') {
            let value = line.trim_end_matches(['\r', '\n']);
            if !value.is_empty() {
                let gap = &source[self.offset..start];
                let lines = gap.bytes().filter(|&b| b == b'\n').count();
                let column = gap.rsplit('\n').next().unwrap().encode_utf16().count();
                self.data
                    .extend([lines, column, value.encode_utf16().count(), index, 0]);
                self.offset = start;
            }
            start += line.len();
        }
    }
}
