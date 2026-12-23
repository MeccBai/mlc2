use std::sync::Arc;

use super::{BindingLookup, ExportSymbol, StatementView, SymbolLookup, SymbolTable};
use crate::ast::{
    Config, GenericIndex,
    arena::{FuncIndex, InterfaceIndex},
    statement::Binding,
    symbol_name::SymbolName,
};
use crate::ast::{TypeIndex, config::FileId, operand::EnumValue, types::CompileType};
use crate::diagnostic::error::ResolveError;
use crate::parser::out::TempPath;
use mlc_symbols::path::{self, EnumError, Names, Paths};

pub use mlc_symbols::{PATH_SEARCH_ORDER, PathSymbolKind};
#[derive(Debug, Clone)]
pub enum PathSymbol {
    GenericParameter(GenericIndex),
    Variable(Arc<Binding>),
    EnumValue(crate::ast::operand::EnumValue),
    Interface {
        index: InterfaceIndex,
        generic: bool,
    },
    Function {
        index: FuncIndex,
        generic: bool,
    },
}

impl SymbolTable {
    /// Resolve once, then let the use site check whether this symbol is usable.
    /// Explicit generic arguments never bypass a higher-priority binding.
    pub fn resolve_path(
        &self,
        config: &Config,
        path: &TempPath,
        context: Option<&dyn StatementView>,
    ) -> Option<PathSymbol> {
        SymbolLookup::resolve_path(self, config, path, context)
    }
}
pub(super) struct Site<'a, S: ?Sized> {
    symbols: &'a S,
    config: &'a Config,
}
impl<'a, S: SymbolLookup + ?Sized> Site<'a, S> {
    pub(super) fn new(symbols: &'a S, config: &'a Config) -> Self {
        Self { symbols, config }
    }
    pub(super) fn enum_value(&self, path: &[String]) -> Result<EnumValue, ResolveError> {
        path::enum_value(self, path)
            .map(|(enum_type, value)| EnumValue { enum_type, value })
            .map_err(|err| match err {
                EnumError::Unknown(name) => ResolveError::UnknownEnum { name },
                EnumError::NotEnum(name) => ResolveError::NotAnEnum { name },
                EnumError::UnknownVariant { owner, variant } => {
                    ResolveError::UnknownEnumVariant { owner, variant }
                }
            })
    }
}
impl<S: SymbolLookup + ?Sized> Names for Site<'_, S> {
    type Type = TypeIndex;
    type Export = ExportSymbol;
    fn qualify(&self, name: &str) -> String {
        self.config.symbol_name(name)
    }
    fn lexical_name(&self, name: &str) -> Option<String> {
        self.symbols
            .lexical_symbols()
            .map(|(_, site)| site.symbol_name(name))
    }
    fn lexical_type(&self, qualified: &String) -> Option<TypeIndex> {
        self.symbols.lexical_symbols()?.0.type_by_name(qualified)
    }
    fn local_type(&self, name: &str) -> Option<TypeIndex> {
        self.symbols.local_type(name)
    }
    fn alias(&self, name: &str) -> Option<String> {
        self.symbols.using_target(self.config, name)
    }
    fn export(&self, name: &str) -> Option<ExportSymbol> {
        self.symbols.lookup_export(name)
    }
    fn as_type(symbol: ExportSymbol) -> Option<TypeIndex> {
        if let ExportSymbol::Type(ty) = symbol {
            Some(ty)
        } else {
            None
        }
    }
    fn variants(&self, ty: TypeIndex) -> Option<&[String]> {
        match self.symbols.get_type(ty).unqualified(self.symbols) {
            CompileType::Enum(e) => Some(&e.variants),
            _ => None,
        }
    }
}
impl<S: SymbolLookup + ?Sized> Paths for Site<'_, S> {
    type Context = dyn BindingLookup;
    type Value = PathSymbol;
    fn prefix(&self) -> String {
        self.symbols
            .lexical_symbols()
            .map_or(self.config, |(_, site)| site)
            .symbol_prefix()
    }
    fn local(
        &self,
        name: &String,
        qualified: &String,
        context: Option<&dyn BindingLookup>,
        kind: PathSymbolKind,
    ) -> Option<PathSymbol> {
        let table = self
            .symbols
            .lexical_symbols()
            .map_or_else(|| self.symbols.current_symbols().0, |(table, _)| table.0);
        match kind {
            PathSymbolKind::GenericParameter => context
                .and_then(|ctx| ctx.generic_parameter(name))
                .map(PathSymbol::GenericParameter),
            PathSymbolKind::LocalVariable => context
                .and_then(|ctx| ctx.lookup(name))
                .cloned()
                .map(PathSymbol::Variable),
            PathSymbolKind::EnumValue => None,
            PathSymbolKind::GlobalVariable => table
                .globals
                .get(name)
                .or_else(|| table.globals.get(qualified))
                .map(|(_, variable)| PathSymbol::Variable(variable.clone())),
            PathSymbolKind::Interface => table
                .interfaces
                .get_by_name(name)
                .or_else(|| table.interfaces.get_by_name(qualified))
                .map(|index| PathSymbol::Interface {
                    index,
                    generic: false,
                })
                .or_else(|| {
                    table
                        .generics
                        .interfaces
                        .get_by_name(name)
                        .or_else(|| table.generics.interfaces.get_by_name(qualified))
                        .map(|index| PathSymbol::Interface {
                            index,
                            generic: true,
                        })
                }),
            // mlc_symbols::path::resolve handles aliases and associated lookup.
            PathSymbolKind::Using => None,
            PathSymbolKind::Function => table
                .functions
                .get_by_name(name)
                .or_else(|| table.functions.get_by_name(qualified))
                .map(|index| PathSymbol::Function {
                    index,
                    generic: false,
                })
                .or_else(|| {
                    table
                        .generics
                        .functions
                        .get_by_name(name)
                        .or_else(|| table.generics.functions.get_by_name(qualified))
                        .map(|index| PathSymbol::Function {
                            index,
                            generic: true,
                        })
                }),
        }
    }

    fn declaration_file(&self, full: &str) -> Option<FileId> {
        self.symbols.declaration_file(full)
    }
    fn imports(&self, owner: FileId) -> bool {
        self.symbols.imports_file(owner)
    }
    fn exported_global(&self, owner: FileId, name: &str) -> Option<PathSymbol> {
        let table = self.symbols.symbols_in(owner).0;
        if !table.exported_globals.contains(name) {
            return None;
        }
        Some(PathSymbol::Variable(table.globals.get(name)?.1.clone()))
    }
    fn callable(symbol: ExportSymbol, kind: PathSymbolKind) -> Option<PathSymbol> {
        match (kind, symbol) {
            (PathSymbolKind::Function, ExportSymbol::Function { index, generic }) => {
                Some(PathSymbol::Function { index, generic })
            }
            (PathSymbolKind::Interface, ExportSymbol::Interface { index, generic }) => {
                Some(PathSymbol::Interface { index, generic })
            }
            _ => None,
        }
    }
    fn variant(enum_type: TypeIndex, value: usize) -> PathSymbol {
        PathSymbol::EnumValue(EnumValue { enum_type, value })
    }
    fn template_method(&self, owner: &String, method: &str) -> Option<PathSymbol> {
        let template = super::type_resolution::generic_unit(self.config, owner, self.symbols)?;
        let index = self.symbols.generic_associated(template, method)?;
        Some(PathSymbol::Interface {
            index,
            generic: true,
        })
    }
    fn method(&self, owner: TypeIndex, method: &str) -> Option<PathSymbol> {
        let s = self.symbols;
        let name = SymbolName::member(&s.get_type(owner).unqualified(s).format(s), method);
        let index = s.associated_interface(owner, &name)?;
        (s.get_interface(index, false).exported
            || s.symbols_in(owner.file_id()).file_id() == s.current_symbols().file_id())
        .then_some(PathSymbol::Interface {
            index,
            generic: false,
        })
    }
}
