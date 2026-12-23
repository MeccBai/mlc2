//! Callable identity and EIR edges. Each pass selects its own roots and propagation rules.
use super::{Callee, FuncIndex, InterfaceIndex, LinearBody};
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    Function,
    config::FileId,
    symbols::{Resolution, SymbolTable},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Callable {
    Function(FuncIndex),
    Interface(InterfaceIndex),
}

impl Callable {
    pub fn of(f: &Function) -> Self {
        match f {
            Function::Func(body) => Self::Function(body.symbol),
            Function::Interface(body) => Self::Interface(body.symbol),
        }
    }
    pub fn from_call(callee: &Callee) -> Option<Self> {
        match callee {
            Callee::Function(id) => Some(Self::Function(*id)),
            Callee::Interface(id) => Some(Self::Interface(*id)),
            Callee::Builtin(_) | Callee::Indirect { .. } => None,
        }
    }
    pub fn file(self) -> FileId {
        match self {
            Self::Function(id) => id.file_id(),
            Self::Interface(id) => id.file_id(),
        }
    }
    pub(crate) fn name(self, symbols: &dyn SymbolLookup) -> &str {
        match self {
            Self::Function(id) => &symbols.get_function_regular(id).name,
            Self::Interface(id) => &symbols.get_interface_regular(id).name,
        }
    }
    pub fn is_instance(self, file: &SymbolTable) -> bool {
        match self {
            Self::Function(id) => file.instances.functions.contains_key(&id),
            Self::Interface(id) => file.instances.interfaces.contains_key(&id),
        }
    }
    pub fn instance(self, file: &SymbolTable) -> Option<Function> {
        match self {
            Self::Function(id) => file
                .instances
                .functions
                .get(&id)
                .cloned()
                .map(Function::Func),
            Self::Interface(id) => file
                .instances
                .interfaces
                .get(&id)
                .cloned()
                .map(Function::Interface),
        }
    }
}

pub type CallSite<'a> = mlc_eir::graph::CallSite<'a, super::CompilerModel>;
pub type CallGraph<'a> = mlc_eir::graph::CallGraph<'a, Function>;
impl mlc_eir::graph::Definition for Function {
    type Model = super::CompilerModel;
    type Body = LinearBody;
    fn node(&self) -> Callable {
        Callable::of(self)
    }
    fn body(&self) -> &LinearBody {
        self.eir().expect("checked EIR")
    }
}
