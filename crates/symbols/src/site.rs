//! Resolve paths in the lexical scope, keeping local bindings at the call site.
use crate::{
    ExportSymbol, FileConfig, PathSymbolKind, SymbolName,
    path::{self, EnumError, Names, Paths},
    resolution::SymbolLookup,
    statement::BindingLookup,
    table::TableModel,
};
use mlc_core::{
    CompileType, FileId, FuncIndex, GenericIndex, InterfaceIndex, TypeIndex, binding::Binding,
    constant::EnumValue,
};
use mlc_diagnostic::error::ResolveError;
use std::sync::Arc;
#[derive(Debug, Clone)]
pub enum PathSymbol {
    GenericParameter(GenericIndex),
    Variable(Arc<Binding>),
    EnumValue(mlc_core::constant::EnumValue),
    Interface {
        index: InterfaceIndex,
        generic: bool,
    },
    Function {
        index: FuncIndex,
        generic: bool,
    },
}

pub(super) struct Site<'a, M: TableModel, S: ?Sized> {
    symbols: &'a S,
    config: &'a M::Config,
}
impl<'a, M: TableModel, S: SymbolLookup<M> + ?Sized> Site<'a, M, S> {
    pub(super) fn new(symbols: &'a S, config: &'a M::Config) -> Self {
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
impl<M: TableModel, S: SymbolLookup<M> + ?Sized> Names for Site<'_, M, S> {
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
impl<M: TableModel, S: SymbolLookup<M> + ?Sized> Paths for Site<'_, M, S> {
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
            .map_or_else(|| self.symbols.current_symbols(), |(table, _)| table);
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
                .global(name)
                .or_else(|| table.global(qualified))
                .cloned()
                .map(PathSymbol::Variable),
            PathSymbolKind::Interface => [false, true].into_iter().find_map(|generic| {
                table
                    .interface_index(name, generic)
                    .or_else(|| table.interface_index(qualified, generic))
                    .map(|index| PathSymbol::Interface { index, generic })
            }),
            // mlc_symbols::path::resolve handles aliases and associated lookup.
            PathSymbolKind::Using => None,
            PathSymbolKind::Function => [false, true].into_iter().find_map(|generic| {
                table
                    .function_named(name, generic)
                    .or_else(|| table.function_named(qualified, generic))
                    .map(|index| PathSymbol::Function { index, generic })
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
        self.symbols
            .symbols_in(owner)
            .exported_global(name)
            .cloned()
            .map(PathSymbol::Variable)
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
        let template = generic_unit(self.config, owner, self.symbols)?;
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

pub fn generic_unit<M: TableModel>(
    config: &M::Config,
    path: &String,
    symbols: &(impl SymbolLookup<M> + ?Sized),
) -> Option<mlc_core::UnitIndex> {
    let (table, config) = symbols
        .lexical_symbols()
        .unwrap_or((symbols.current_symbols(), config));
    let lookup = |name: &String| {
        table
            .unit_by_name(&config.symbol_name(name))
            .or_else(|| table.unit_by_name(name))
            .or_else(|| match symbols.named_export(config, name) {
                Some(ExportSymbol::GenericUnit(index)) => Some(index),
                _ => None,
            })
    };
    lookup(path)
        .or_else(|| {
            symbols
                .using_target(config, path)
                .and_then(|target| lookup(&target))
        })
        // A reflected concrete receiver can belong to the binding module.
        .or_else(|| {
            symbols
                .lexical_symbols()
                .and_then(|_| symbols.current_symbols().unit_by_name(path))
        })
}
