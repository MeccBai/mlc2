//! Optional source index, collected before folding discards name references.
use super::{
    TypeIndex,
    config::{FileId, SemanticRecorder},
    types::CompileType,
};
use crate::ast::ops::*;
use crate::ast::symbols::SymbolLookup;
use crate::parser::out::Span;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Default)]
pub struct SemanticIndex(Arc<Mutex<IndexData>>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receiver {
    pub span: Span,
    pub owner: String,
    pub on_self: bool,
    pub writable: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct IndexData {
    occurrences: Vec<Occurrence>,
    receivers: Vec<Receiver>,
}

impl PartialEq for SemanticIndex {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        let data = self.0.lock().unwrap().clone();
        data == *other.0.lock().unwrap()
    }
}
impl Eq for SemanticIndex {}

impl SemanticIndex {
    pub fn snapshot(&self) -> Vec<Occurrence> {
        self.0.lock().unwrap().occurrences.clone()
    }
    pub fn receivers(&self) -> Vec<Receiver> {
        self.0.lock().unwrap().receivers.clone()
    }
    pub fn receiver(
        &self,
        owner: TypeIndex,
        symbols: &dyn SymbolLookup,
        span: Span,
        on_self: bool,
        writable: bool,
    ) {
        if owner.is_empty() {
            return;
        }
        let ty = symbols.get_type(owner).unqualified(symbols);
        let owner = ty.format(symbols);
        self.0.lock().unwrap().receivers.push(Receiver {
            span,
            owner,
            on_self,
            writable,
        });
    }
    pub fn push(&self, occurrence: Occurrence) {
        self.0.lock().unwrap().occurrences.push(occurrence);
    }
    pub fn append(&self, body: Self) {
        let mut entries = std::mem::take(&mut *body.0.lock().unwrap());
        let mut data = self.0.lock().unwrap();
        data.occurrences.append(&mut entries.occurrences);
        data.receivers.append(&mut entries.receivers);
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence {
    pub symbol: Option<String>,
    pub span: Span,
    pub ty: String,
    pub kind: &'static str,
    pub definition: Option<(FileId, Span)>,
    pub parameters: Vec<(Span, String)>,
}
pub fn type_occurrence(
    config: &dyn SemanticRecorder,
    span: Span,
    ty: TypeIndex,
    symbols: &dyn SymbolLookup,
) {
    let Some(index) = config.semantic_index() else {
        return;
    };
    if ty.is_empty() {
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
                .symbols_in(declaration.file_id())
                .declaration_span(name.split('<').next().unwrap_or(name))
        })
        .map(|s| (declaration.file_id(), s));
    index.push(Occurrence {
        symbol: None,
        span,
        ty: display_type(ty, symbols),
        kind,
        definition,
        parameters: vec![],
    });
}

pub fn value(
    config: &dyn SemanticRecorder,
    symbols: &dyn SymbolLookup,
    span: crate::parser::out::Span,
    ty: TypeIndex,
    kind: &'static str,
    declaration: Option<crate::parser::out::Span>,
) {
    if let Some(semantic) = config.semantic_index() {
        semantic.push(Occurrence {
            symbol: None,
            span,
            ty: display_type(ty, symbols),
            kind,
            definition: declaration.map(|span| (config.file_id(), span)),
            parameters: vec![],
        });
    }
}

pub fn property(
    config: &dyn SemanticRecorder,
    symbols: &dyn SymbolLookup,
    span: Span,
    name: &str,
    projection: super::operand::Projection,
) {
    if let Some(semantic) = config.semantic_index() {
        let CompileType::Unit(unit) = symbols.get_type(projection.owner).unqualified(symbols)
        else {
            unreachable!("checked property belongs to a unit");
        };
        semantic.push(Occurrence {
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
pub fn display_type(ty: TypeIndex, symbols: &dyn SymbolLookup) -> String {
    if ty.is_empty() {
        return "void".into();
    }
    let ty = symbols.get_type(ty).without_immutability(symbols);
    if let CompileType::Generic(index) = ty {
        let name = &symbols.get_generic(*index).name;
        return name.rsplit("::").next().unwrap().to_owned();
    }
    short_name(&ty.format(symbols))
}
pub fn interface_signature(
    symbol: &mlc_core::signature::InterfaceSymbol,
    symbols: &dyn SymbolLookup,
) -> String {
    function_signature(
        &symbol.name,
        false,
        &symbol.generics,
        &symbol.params,
        symbol.ret_type,
        &symbol.contract,
        symbols,
    )
}

pub fn function_signature(
    name: &str,
    constant: bool,
    generics: &[String],
    params: &[(TypeIndex, String)],
    returns: Option<TypeIndex>,
    contract: &mlc_core::SourceSummary,
    symbols: &dyn SymbolLookup,
) -> String {
    let mut inferred;
    let summary = if contract.implicit() && returns.is_some_and(|ty| mlc_core::carries(ty, symbols))
    {
        inferred = mlc_core::SourceSummary::new(
            params.iter().map(|(ty, _)| {
                if mlc_core::carries(*ty, symbols) {
                    vec![(0, 0)]
                } else {
                    vec![]
                }
            }),
            vec![(0, 0)],
        );
        inferred.writes.clone_from(&contract.writes);
        &inferred
    } else {
        contract
    };
    let parameters = params
        .iter()
        .enumerate()
        .map(|(i, (ty, name))| {
            if name == "..." {
                "...".into()
            } else {
                format!(
                    "{name}: {}",
                    summary.numbered(Some(i), display_type(*ty, symbols))
                )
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
        .map(|ty| format!(" -> {}", summary.numbered(None, display_type(ty, symbols))))
        .unwrap_or_default();
    format!(
        "{}func {}{generic}({parameters}){returns}",
        if constant { "const " } else { "" },
        short_name(name)
    )
}
