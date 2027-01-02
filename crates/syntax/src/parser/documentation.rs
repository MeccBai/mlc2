use super::{
    ParseExtra, Span, Spanned, TempGlobalStmt,
    split::{ident, keyword, operator},
};
use crate::lexer::{TokenPack, token::Token};
use chumsky::{input::ValueInput, prelude::*};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocKey {
    Summary,
    Param,
    Generics,
    Returns,
    Variant,
    Member,
    Since,
    Deprecated,
    Replacement,
    Unstable,
    Safety,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DocEntry {
    pub key: DocKey,
    pub index: Option<usize>,
    pub text: Span,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DocBlock {
    pub span: Span,
    pub entries: Vec<DocEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DocId(usize);

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct DocPool {
    blocks: Vec<DocBlock>,
    bindings: std::collections::BTreeMap<usize, DocId>,
}

impl DocPool {
    pub fn id(&self, declaration: Span) -> Option<DocId> {
        self.bindings.get(&declaration.start).copied()
    }

    pub fn get(&self, id: DocId) -> &DocBlock {
        &self.blocks[id.0]
    }

    pub(super) fn insert(
        &mut self,
        (item, span): &Spanned<TempGlobalStmt>,
        block: DocBlock,
    ) -> Result<(), (Span, String)> {
        use TempGlobalStmt::*;
        let (params, receiver, generics, returns) = match item {
            Func(f) => (
                parameter_count(&f.symbol.params),
                false,
                f.symbol.generics.len(),
                f.symbol.return_type.is_some(),
            ),
            Interface(f) => signature(&f.symbol),
            MacroBinding(f) => signature(&f.symbol),
            MacroFunc(f) => (
                parameter_count(&f.params),
                f.receiver.is_some(),
                usize::from(f.receiver.is_some()) + f.generics.len(),
                f.return_type.is_some(),
            ),
            Unit(unit) => (0, false, unit.generics.len(), false),
            Generic(generic) => (0, false, generic.parameters.len(), false),
            Enum(_) => (0, false, 0, false),
            _ => {
                return Err((
                    block.span,
                    "Documentation requires a callable, type or generic constraint declaration"
                        .into(),
                ));
            }
        };

        let mut seen = HashSet::new();
        use DocKey::*;
        for entry in &block.entries {
            if !seen.insert((entry.key, entry.index)) {
                return Err((entry.text, "Duplicate documentation entry".into()));
            }
            let valid = match entry.key {
                Summary | Since | Deprecated | Replacement | Unstable | Safety => true,
                Param => (receiver && entry.index == Some(0)) || numbered(entry, params),
                Generics => numbered(entry, generics),
                Returns => returns,
                Variant => {
                    matches!(item, Unit(unit) if unit.is_union && numbered(entry, unit.members.len()))
                }
                Member => {
                    matches!(item, Unit(unit) if !unit.is_union && numbered(entry, unit.members.len()))
                }
            };
            if !valid {
                return Err((
                    entry.text,
                    "Documentation entry does not match this declaration".into(),
                ));
            }
        }
        self.bindings.insert(span.start, DocId(self.blocks.len()));
        self.blocks.push(block);
        Ok(())
    }
}

fn numbered(entry: &DocEntry, count: usize) -> bool {
    entry
        .index
        .is_some_and(|index| (1..=count).contains(&index))
}

fn parameter_count(params: &[super::Param]) -> usize {
    params.len() - usize::from(params.last().is_some_and(|param| param.name == "..."))
}

fn signature(symbol: &super::out::TempInterfaceSymbol) -> (usize, bool, usize, bool) {
    (
        parameter_count(&symbol.params),
        symbol.receiver.present(),
        symbol.generics.len(),
        symbol.return_type.is_some(),
    )
}

pub(super) fn parser<'tokens, I>() -> impl Parser<'tokens, I, DocBlock, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let index = operator(Token::AddressOf).ignore_then(
        select! { TokenPack::Data { kind: Token::IntLiteral, text } => text }.try_map(
            |text, span| {
                text.parse::<usize>()
                    .map_err(|_| Rich::custom(span, "Invalid documentation index"))
            },
        ),
    );
    let text = select! { TokenPack::Data { kind: Token::StringLiteral, text } => text }.try_map(
        |text, span| {
            crate::string_literal::decode(&text)
                .map(|_| span)
                .ok_or_else(|| Rich::custom(span, "Invalid documentation string escape"))
        },
    );
    let entry = ident()
        .then(index.or_not())
        .then_ignore(operator(Token::Colon))
        .then(text)
        .try_map(|((key, index), text), span| {
            let key = match (key.as_str(), index) {
                ("since", None) => DocKey::Since,
                ("deprecated", None) => DocKey::Deprecated,
                ("replacement", None) => DocKey::Replacement,
                ("unstable", None) => DocKey::Unstable,
                ("safety", None) => DocKey::Safety,
                ("summary", None) => DocKey::Summary,
                ("param", Some(_)) => DocKey::Param,
                ("generics", Some(_)) => DocKey::Generics,
                ("returns", None) => DocKey::Returns,
                ("variant", Some(_)) => DocKey::Variant,
                ("member", Some(_)) => DocKey::Member,
                _ => {
                    return Err(Rich::custom(
                        span,
                        "Unknown documentation key or invalid index",
                    ));
                }
            };
            Ok(DocEntry { key, index, text })
        });
    keyword(Token::Doc)
        .ignore_then(
            entry
                .separated_by(operator(Token::Comma))
                .allow_trailing()
                .collect::<Vec<_>>()
                .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace)),
        )
        .map_with(|entries, extra| DocBlock {
            span: extra.span(),
            entries,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer::tokenize, parser::parse_with_docs};

    #[test]
    fn pools_source_views_for_supported_declarations() {
        let source = r#"
doc { summary: "generic unit", generics @1: "type", member @1: "value" }
unit Box<T> { pub value:T; }
impl Box<i32> {
    doc { param @0: "self", param @1: "pick", returns: "result" }
    pub func get($self, pick:i32)->i32 { return pick; }
}
doc { variant @2: "box" }
union Either = i32 | Box<i32>;
"#;
        let lexed = tokenize(source).unwrap();
        let (module, docs, errors) = parse_with_docs(&lexed.tokens, source.len());
        assert!(errors.is_empty(), "{errors:?}");
        let module = module.unwrap();
        let box_doc = docs.get(docs.id(module[0].1).unwrap());
        assert_eq!(box_doc.entries.len(), 3);
        assert_eq!(
            &source[box_doc.entries[0].text.into_range()],
            "\"generic unit\""
        );
        let method_doc = docs.get(docs.id(module[1].1).unwrap());
        assert_eq!(method_doc.entries[0].index, Some(0));
        let union_doc = docs.get(docs.id(module[2].1).unwrap());
        assert_eq!(union_doc.entries[0].key, DocKey::Variant);
    }

    #[test]
    fn invalid_documentation_reports_syntax_errors() {
        for source in [
            r#"doc { param @0: "self" } func f() {}"#,
            r#"doc { param @2: "missing" } func f(x:i32) {}"#,
            r#"doc { returns: "unspecified" } func f() {}"#,
            r#"doc { summary: "first", summary: "second" } unit A {}"#,
            r#"doc { member @1: "wrong" } union A = i32 | bool;"#,
            r#"doc { summary: "unsupported" } import foo;"#,
            r#"doc { summary: "\q" } func f() {}"#,
            r#"doc { summary: "dangling" }"#,
        ] {
            let lexed = tokenize(source).unwrap();
            let (_, _, errors) = parse_with_docs(&lexed.tokens, source.len());
            assert!(!errors.is_empty(), "{source}");
        }
    }
}
