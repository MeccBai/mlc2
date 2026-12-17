//! Portable implementation payloads. Signatures and ownership live in .sym.
//! A declaration name offset is unique in the original source, including
//! overloaded methods. It is used for joining only, never for semantic hashing.
use super::{FORMAT_VERSION, Symbols};
use mlc_syntax::parser::out::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GenericBundle {
    pub format_version: u32,
    pub source_file: String,
    pub module_name: String,
    bodies: Vec<Body>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Body {
    offset: usize,
    scope: TempScope,
    pre: Option<(TempVar, Spanned<TempExpr>)>,
}

fn generic_interface(symbol: &TempInterfaceSymbol) -> bool {
    !symbol.generics.is_empty() || !symbol.owner_args.is_empty()
}

impl GenericBundle {
    pub(crate) fn collect(
        module: &TempModule,
        source_file: String,
        module_name: String,
    ) -> Option<Self> {
        let bodies: Vec<_> = module
            .iter()
            .filter_map(|(item, _)| {
                let (span, scope, pre) = match item {
                    TempGlobalStmt::Func(f) if !f.symbol.generics.is_empty() => {
                        (f.symbol.name_span, f.body.as_ref()?, None)
                    }
                    TempGlobalStmt::Interface(f) if generic_interface(&f.symbol) => {
                        (f.symbol.name_span, f.body.as_ref()?, None)
                    }
                    TempGlobalStmt::MacroFunc(f) => (f.name_span, &f.body, f.pre.clone()),
                    _ => return None,
                };
                Some(Body {
                    offset: span.start,
                    scope: scope.clone(),
                    pre,
                })
            })
            .collect();
        (!bodies.is_empty()).then_some(Self {
            format_version: FORMAT_VERSION,
            source_file,
            module_name,
            bodies,
        })
    }

    pub(crate) fn restore(&self, symbols: &Symbols) -> Result<TempModule, String> {
        let mut bodies: HashMap<_, _> =
            self.bodies.iter().map(|body| (body.offset, body)).collect();
        if bodies.len() != self.bodies.len() {
            return Err("Duplicate template body".into());
        }
        let mut module = symbols.declarations();
        for (item, _) in &mut module {
            match item {
                TempGlobalStmt::Func(f) if !f.symbol.generics.is_empty() => {
                    f.body = bodies
                        .remove(&f.symbol.name_span.start)
                        .map(|b| b.scope.clone());
                }
                TempGlobalStmt::Interface(f) if generic_interface(&f.symbol) => {
                    f.body = bodies
                        .remove(&f.symbol.name_span.start)
                        .map(|b| b.scope.clone());
                }
                TempGlobalStmt::MacroFunc(f) => {
                    let b = bodies
                        .remove(&f.name_span.start)
                        .ok_or("Missing macro body")?;
                    f.body = b.scope.clone();
                    f.pre = b.pre.clone();
                }
                _ => {}
            }
        }
        if !bodies.is_empty() {
            return Err("Unmatched template body".into());
        }
        Ok(module)
    }
}
