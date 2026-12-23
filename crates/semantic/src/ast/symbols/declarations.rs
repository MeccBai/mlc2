use mlc_syntax::parser::out;

use super::SymbolTable;
use crate::ast;
use crate::ast::{Config, symbol_name::SymbolName};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Spanned, TempGlobalStmt, TempType};

impl SymbolTable {
    /// Preflight source declarations before any arena can overwrite a symbol.
    pub(crate) fn collect_names<'a>(
        &mut self,
        config: &mut Config,
        module: impl Iterator<Item = &'a Spanned<TempGlobalStmt>>,
    ) {
        for (statement, _) in module {
            let (name, span) = match statement {
                TempGlobalStmt::Unit(v) => (config.symbol_name(&v.name), v.name_span),
                TempGlobalStmt::Enum(v) => (config.symbol_name(&v.name), v.name_span),
                TempGlobalStmt::Generic(v) => (config.symbol_name(&v.name), v.name_span),
                TempGlobalStmt::Variable(v) => (config.symbol_name(&v.name), v.name_span),
                TempGlobalStmt::Using(v) => (config.symbol_name(&v.name), v.name_span),
                TempGlobalStmt::Func(v) => (config.symbol_name(&v.symbol.name), v.symbol.name_span),
                TempGlobalStmt::Interface(v) => {
                    let owner = v
                        .symbol
                        .owner
                        .as_ref()
                        .map(|(path, _)| config.symbol_name(&SymbolName::path(&path.segments)));
                    (
                        owner
                            .as_deref()
                            .map(|owner| SymbolName::callable(Some(owner), &v.symbol.name))
                            .unwrap_or_else(|| config.symbol_name(&v.symbol.name)),
                        v.symbol.name_span,
                    )
                }
                TempGlobalStmt::Driver(_)
                | TempGlobalStmt::DriverAttribute(_)
                | TempGlobalStmt::Inject(_)
                | TempGlobalStmt::Import(_)
                | TempGlobalStmt::MacroFunc(_)
                | TempGlobalStmt::MacroBinding(_)
                | TempGlobalStmt::MacroUnit(_) => continue,
            };
            let has_owner =
                matches!(statement, TempGlobalStmt::Interface(v) if v.symbol.owner.is_some());
            let reserved =
                !has_owner && ast::builtins::lookup(name.rsplit("::").next().unwrap()).is_some();
            if reserved || !self.declarations_mut().names.insert(name.clone()) {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::DuplicateSymbol { name }),
                    span,
                );
                return;
            }
            let members: Vec<_> = match statement {
                // Members participate in the same fully qualified namespace.
                TempGlobalStmt::Unit(unit) => unit
                    .members
                    .iter()
                    .chain(&unit.aliases)
                    .map(|v| (&v.name, v.name_span))
                    .collect(),
                TempGlobalStmt::Enum(enumeration) => {
                    let mut variants = std::collections::HashSet::new();
                    for (variant, span) in &enumeration.variants {
                        if !variants.insert(variant) {
                            config.submit_error(
                                CompileError::IllegalUse(IllegalUseError::DuplicateSymbol {
                                    name: SymbolName::member(&name, variant),
                                }),
                                *span,
                            );
                            return;
                        }
                    }
                    Vec::new()
                }
                _ => Vec::new(),
            };
            self.declarations_mut()
                .declaration_spans
                .insert(name.clone(), span);
            for (member, span) in members {
                let member_name = SymbolName::member(&name, member);
                if !self.declarations_mut().names.insert(member_name.clone()) {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::DuplicateSymbol {
                            name: member_name,
                        }),
                        span,
                    );
                    return;
                }
                self.declarations_mut()
                    .declaration_spans
                    .insert(member_name, span);
            }
            if let TempGlobalStmt::Using(using) = statement {
                let TempType::Path(_) = &using.target.0 else {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::UnsupportedUsingTarget),
                        using.target.1,
                    );
                    return;
                };
                if using.visibility == out::TempVisibility::Export {
                    self.declarations_mut().exported_usings.insert(name.clone());
                }
            }
        }
    }

    pub(crate) fn using_target(&self, config: &Config, name: &str) -> Option<String> {
        let key = config.symbol_name(name);
        self.usings
            .get(name)
            .or_else(|| self.usings.get(&key))
            .map(|target| {
                let prefix = SymbolName::member(&config.symbol_prefix(), "");
                target.strip_prefix(&prefix).unwrap_or(&target).to_owned()
            })
    }
}
