use crate::table::{SymbolTable, TableModel};
use mlc_core::{FileId, FuncIndex, InterfaceIndex, TypeIndex, UnitIndex};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportSymbol {
    Capability(mlc_core::GenericIndex),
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
impl<M: TableModel> crate::Module for SymbolTable<M> {
    type Symbol = ExportSymbol;
    type Config = M::Config;
    fn valid(&self, symbol: Self::Symbol) -> bool {
        match symbol {
            ExportSymbol::Capability(index) => self.capabilities.contains_key(&index),
            ExportSymbol::Type(index) => self.types.contains(index),
            ExportSymbol::GenericUnit(index) => self.generics.units.contains(index),
            ExportSymbol::Function { index, generic } => {
                if generic {
                    self.generics.functions.contains(index)
                } else {
                    self.functions.contains(index)
                }
            }
            ExportSymbol::Interface { index, generic } => {
                if generic {
                    self.generics.interfaces.contains(index)
                } else {
                    self.interfaces.contains(index)
                }
            }
        }
    }
    fn usings(&self) -> &super::UsingTable {
        &self.usings
    }
    fn exported_usings(&self) -> &std::collections::HashSet<String> {
        &self.exported_usings
    }
    fn declared(&self, name: &str) -> bool {
        self.names.contains(name)
    }
    fn type_symbol(&self, name: &String) -> Option<Self::Symbol> {
        self.types.get_by_name(name).map(ExportSymbol::Type)
    }
    fn spans(&self) -> &std::collections::HashMap<String, mlc_syntax::parser::out::Span> {
        &self.declaration_spans
    }
}
impl crate::Symbol for ExportSymbol {
    fn file_id(self) -> FileId {
        self.file_id()
    }
    fn is_type_or_template(self) -> bool {
        matches!(self, Self::Type(_) | Self::GenericUnit(_))
    }
    fn is_type(self) -> bool {
        matches!(self, Self::Type(_))
    }
}
impl ExportSymbol {
    pub fn file_id(self) -> FileId {
        match self {
            Self::Capability(index) => index.file_id(),
            Self::Type(index) => index.file_id(),
            Self::GenericUnit(index) => index.file_id(),
            Self::Function { index, .. } => index.file_id(),
            Self::Interface { index, .. } => index.file_id(),
        }
    }
}
