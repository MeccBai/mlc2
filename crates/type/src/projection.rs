//! Type projection shared by indexing expressions and capability checking.
use mlc_core::{CompileType, DataType, Model, Projection, Storage};
pub trait Project: Model {
    fn read_only(ty: Self::TypeIndex, storage: &mut dyn Storage<Self>) -> Self::TypeIndex;
    fn dereference(ty: Self::TypeIndex, storage: &mut dyn Storage<Self>)
    -> Option<Self::TypeIndex>;
}
pub fn index_projection<M: Project>(
    base: M::TypeIndex,
    index: M::TypeIndex,
    base_writable: bool,
    symbols: &mut dyn Storage<M>,
) -> Option<Projection<M::TypeIndex>> {
    if M::is_empty(index)
        || !matches!(symbols.get_type(index).unqualified(symbols),CompileType::Base(b) if b.data_type()==DataType::Integer)
    {
        return None;
    }
    indexed_element(base, base_writable, symbols)
}

/// An index's width and sign do not affect its element. Abstract callers can
/// project after proving that the index is integral, without inventing a type.
pub fn indexed_element<M: Project>(
    base: M::TypeIndex,
    base_writable: bool,
    symbols: &mut dyn Storage<M>,
) -> Option<Projection<M::TypeIndex>> {
    if M::is_empty(base) {
        return None;
    }
    let (owner, element, writable, through_ref) = match symbols.get_type(base).unqualified(symbols)
    {
        CompileType::List(list) => (base, list.element_type, base_writable, false),
        CompileType::Ref(reference) => {
            let writable = reference.mut_base;
            let pointee = M::dereference(base, symbols).expect("checked reference element");
            (pointee, pointee, writable, true)
        }
        _ => return None,
    };
    let immutable = if through_ref {
        !writable
    } else {
        symbols.get_type(base).is_immutable()
    };
    let ty = if immutable {
        M::read_only(element, symbols)
    } else {
        element
    };
    Some(Projection {
        owner,
        ty,
        writable,
        through_ref,
    })
}

use mlc_core::{CompilerTypes, TypeIndex};
impl Project for CompilerTypes {
    fn read_only(ty: TypeIndex, storage: &mut dyn Storage<Self>) -> TypeIndex {
        ty.with_immutability(true, storage)
    }
    fn dereference(ty: TypeIndex, storage: &mut dyn Storage<Self>) -> Option<TypeIndex> {
        ty.deref(storage)
    }
}
