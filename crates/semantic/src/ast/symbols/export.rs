use crate::ast::arena::InterfaceIndex;
use crate::ast::config::FileId;
use crate::ast::symbols::PackageSymbolTable;
use crate::ast::{Config, FuncIndex, TypeIndex, generic::UnitIndex};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportSymbol {
    Capability(crate::ast::GenericIndex),
    Type(TypeIndex),
    GenericUnit(UnitIndex),
    Function {
        index: FuncIndex,
        generic: bool,
    },
    Interface {
        index: InterfaceIndex,
        generic: bool,
    },
}

pub type ExportTable = mlc_symbols::ExportTable<ExportSymbol>;
pub(crate) fn collect(
    config: &Config,
    package: &PackageSymbolTable,
    exported_types: &HashSet<String>,
) -> ExportTable {
    let file = package.file(config.file_id()).expect("prepared file");
    let mut out = ExportTable::empty(config.file_id());
    for (&id, declaration) in &file.capabilities {
        out.insert(
            config.symbol_name(&declaration.syntax.name),
            ExportSymbol::Capability(id),
            declaration.exported,
        );
    }
    for (name, index, _) in file.types.entries() {
        out.insert(
            name.clone(),
            ExportSymbol::Type(index),
            exported_types.contains(name),
        );
    }
    for (name, index, unit) in file.generics.units.entries() {
        // Tuple templates are synthesized independently in each resolving module.
        if unit.is_tuple() {
            continue;
        }
        out.insert(
            name.clone(),
            ExportSymbol::GenericUnit(index),
            unit.exported,
        );
    }
    for (generic, arena) in [(false, &file.functions), (true, &file.generics.functions)] {
        for (name, index, symbol) in arena.entries() {
            out.insert(
                config.symbol_name(name),
                ExportSymbol::Function { index, generic },
                symbol.exported,
            );
        }
    }
    for (generic, arena) in [(false, &file.interfaces), (true, &file.generics.interfaces)] {
        for (name, index, symbol) in arena.entries() {
            out.insert(
                if symbol.owner.is_empty() {
                    config.symbol_name(name)
                } else {
                    name.clone()
                },
                ExportSymbol::Interface { index, generic },
                symbol.exported,
            );
        }
    }
    out
}
