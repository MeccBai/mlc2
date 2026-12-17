//! Optional source index, collected before folding discards name references.
use super::{
    TypeIndex,
    config::{Config, FileId},
    symbols::Resolution,
    types::{CompileType, TypeLookup},
};
use crate::parser::out::Span;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence {
    pub symbol: Option<String>,
    pub span: Span,
    pub ty: String,
    pub kind: &'static str,
    pub definition: Option<(FileId, Span)>,
    pub parameters: Vec<(Span, String)>,
}
pub fn type_occurrence(config: &mut Config, span: Span, ty: TypeIndex, symbols: &dyn Resolution) {
    if config.semantic.is_none() || ty.is_empty() {
        return;
    }
    let declaration = ty.unqualified_index(symbols);
    let t = symbols.get_type(declaration);
    let (kind, name) = match t {
        CompileType::Unit(u) => (
            if u.variant.is_some() { "type" } else { "class" },
            Some(u.name.as_str()),
        ),
        CompileType::Enum(e) => ("enum", Some(e.name.as_str())),
        _ => ("type", None),
    };
    let definition = name
        .and_then(|name| {
            symbols
                .table(declaration.file_id())
                .declaration_span(name.split('<').next().unwrap_or(name))
        })
        .map(|s| (declaration.file_id(), s));
    config
        .semantic
        .as_ref()
        .unwrap()
        .borrow_mut()
        .push(Occurrence {
            symbol: None,
            span,
            ty: display_type(ty, symbols),
            kind,
            definition,
            parameters: vec![],
        });
}

pub(super) fn value(
    config: &mut Config,
    symbols: &dyn Resolution,
    span: crate::parser::out::Span,
    ty: TypeIndex,
    kind: &'static str,
    declaration: Option<crate::parser::out::Span>,
) {
    if let Some(semantic) = &config.semantic {
        semantic.borrow_mut().push(Occurrence {
            symbol: None,
            span,
            ty: display_type(ty, symbols),
            kind,
            definition: declaration.map(|span| (config.file_id(), span)),
            parameters: vec![],
        });
    }
}

pub(super) fn property(
    config: &mut Config,
    symbols: &dyn Resolution,
    span: Span,
    name: &str,
    projection: super::operand::Projection,
) {
    if let Some(semantic) = &config.semantic {
        let CompileType::Unit(unit) = symbols.get_type(projection.owner).unqualified(symbols)
        else {
            unreachable!("checked property belongs to a unit");
        };
        semantic.borrow_mut().push(Occurrence {
            symbol: Some(format!("{}::{name}", unit.name)),
            span,
            ty: display_type(projection.ty, symbols),
            kind: "property",
            definition: None,
            parameters: vec![],
        });
    }
}

/// Source-facing names omit module qualifiers; internal identity remains unchanged.
pub fn short_name(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\0' {
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let mut word = String::from(c);
            while chars
                .peek()
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
            {
                word.push(chars.next().unwrap());
            }
            loop {
                let mut look = chars.clone();
                if look.next() != Some(':')
                    || look.next() != Some(':')
                    || !look
                        .peek()
                        .is_some_and(|c| c.is_alphanumeric() || *c == '_')
                {
                    break;
                }
                chars = look;
                word.clear();
                while chars
                    .peek()
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_')
                {
                    word.push(chars.next().unwrap());
                }
            }
            out.push_str(&word);
        } else {
            out.push(c);
        }
    }
    out
}
pub fn display_type(ty: TypeIndex, symbols: &(impl TypeLookup + ?Sized)) -> String {
    if ty.is_empty() {
        return "void".into();
    }
    short_name(
        &symbols
            .get_type(ty)
            .without_immutability(symbols)
            .format(symbols),
    )
}
pub fn function_signature(
    name: &str,
    constant: bool,
    generics: &[String],
    params: &[(TypeIndex, String)],
    returns: Option<TypeIndex>,
    symbols: &(impl TypeLookup + ?Sized),
) -> String {
    let parameters = params
        .iter()
        .map(|(ty, name)| {
            if name == "..." {
                "...".into()
            } else {
                format!("{name}: {}", display_type(*ty, symbols))
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let generic = if generics.is_empty() {
        String::new()
    } else {
        format!("<{}>", generics.join(", "))
    };
    let returns = returns
        .map(|ty| format!(" -> {}", display_type(ty, symbols)))
        .unwrap_or_default();
    format!(
        "{}func {}{generic}({parameters}){returns}",
        if constant { "const " } else { "" },
        short_name(name)
    )
}
