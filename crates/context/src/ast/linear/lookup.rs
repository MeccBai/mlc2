use super::{Callee, TypeIndex};
use crate::ast::{
    arena::{ArenaStore, TypeArena},
    contract::Contract,
    symbols::{PackageSymbolTable, SymbolTable},
    types::TypeLookup,
};
pub struct Signature<'a> {
    pub contract: &'a Contract,
    pub receiver: Option<TypeIndex>,
    pub params: &'a [(TypeIndex, String)],
    pub result: Option<TypeIndex>,
}

pub trait CallLookup: TypeLookup {
    fn unlocks(&self, _callee: &Callee) -> bool {
        false
    }
    fn signature(&self, _callee: &Callee) -> Option<Signature<'_>> {
        None
    }
}
impl CallLookup for PackageSymbolTable {
    fn unlocks(&self, callee: &Callee) -> bool {
        matches!(callee,Callee::Interface(id) if self.get_interface(*id,false).attributes.contains(&crate::ast::attribute::FuncAttribute::Unlock))
    }
    fn signature(&self, callee: &Callee) -> Option<Signature<'_>> {
        Some(match callee {
            Callee::Function(id) | Callee::Indirect { signature: id, .. } => {
                let s = self.get_function(*id, false);
                Signature {
                    contract: &s.contract,
                    receiver: None,
                    params: &s.params,
                    result: s.ret_type,
                }
            }
            Callee::Interface(id) => {
                let s = self.get_interface(*id, false);
                Signature {
                    contract: &s.contract,
                    receiver: s.receiver_type,
                    params: &s.params,
                    result: s.ret_type,
                }
            }
            Callee::Builtin(_) => return None,
        })
    }
}
impl<T: CallLookup + ?Sized> CallLookup for &mut T {
    fn unlocks(&self, callee: &Callee) -> bool {
        (**self).unlocks(callee)
    }
    fn signature(&self, c: &Callee) -> Option<Signature<'_>> {
        (**self).signature(c)
    }
}
impl CallLookup for SymbolTable {}
impl CallLookup for TypeArena {}
impl CallLookup for ArenaStore<SymbolTable> {}
