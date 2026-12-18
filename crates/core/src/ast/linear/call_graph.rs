//! Callable identity and EIR edges. Each pass selects its own roots and propagation rules.
use super::{Callee, ExprInst, FuncIndex, InterfaceIndex, LinearBody, Span, TypeIndex};
use crate::ast::{
    Function,
    config::FileId,
    symbols::{Resolution, SymbolTable},
};
use std::collections::HashMap;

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
    pub(crate) fn name(self, symbols: &dyn Resolution) -> &str {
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

pub struct CallSite<'a> {
    pub callee: &'a Callee,
    pub span: Span,
    pub result_type: Option<TypeIndex>,
}

impl LinearBody {
    pub fn calls(&self) -> impl Iterator<Item = CallSite<'_>> {
        self.instruction_stream()
            .iter()
            .filter_map(|inst| match inst {
                ExprInst::Call {
                    callee,
                    span,
                    result_type,
                    ..
                } => Some(CallSite {
                    callee,
                    span: *span,
                    result_type: *result_type,
                }),
                _ => None,
            })
    }

    /// Taking an address keeps the function alive without executing its body.
    pub fn references(&self) -> impl Iterator<Item = Callable> + '_ {
        self.instruction_stream()
            .iter()
            .filter_map(|inst| match inst {
                ExprInst::Call { callee, .. } => Callable::from_call(callee),
                ExprInst::FunctionAddress { function, .. } => Some(Callable::Function(*function)),
                _ => None,
            })
    }
}

/// Index checked definitions without copying instruction streams. Edges are
/// read lazily, so unreachable private bodies do not need a separate scan.
#[derive(Default)]
pub struct CallGraph<'a> {
    bodies: HashMap<Callable, &'a LinearBody>,
}
impl<'a> CallGraph<'a> {
    pub fn insert(&mut self, f: &'a Function) -> Callable {
        let node = Callable::of(f);
        self.bodies.insert(node, f.eir().expect("checked EIR"));
        node
    }
    pub fn body(&self, node: Callable) -> Option<&'a LinearBody> {
        self.bodies.get(&node).copied()
    }
    pub fn reachable(&self, mut roots: Vec<Callable>) -> std::collections::HashSet<Callable> {
        let mut seen = std::collections::HashSet::new();
        while let Some(node) = roots.pop() {
            if seen.insert(node)
                && let Some(body) = self.body(node)
            {
                roots.extend(body.references());
            }
        }
        seen
    }
}
