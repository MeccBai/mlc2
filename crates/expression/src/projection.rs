//! Member, index and unary rules on the shared type model.
use mlc_core::{CompileType, DataType, Lookup, Model, Storage};
use mlc_syntax::operators::Operator;

pub trait Project: Model {
    fn read_only(ty: Self::TypeIndex, storage: &mut dyn Storage<Self>) -> Self::TypeIndex;
    fn dereference(ty: Self::TypeIndex, storage: &mut dyn Storage<Self>)
    -> Option<Self::TypeIndex>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Projection<T> {
    pub owner: T,
    pub ty: T,
    pub through_ref: bool,
    pub writable: bool,
}
pub enum UnaryError {
    InvalidAssignment,
    InvalidFunctionPointerOperation,
    InvalidStringOperation,
    InvalidDereference,
}
pub enum MemberAccessError {
    MissingReference,
    MissingMember,
}

pub fn member_projection<M: Project>(
    source: M::TypeIndex,
    base_writable: bool,
    name: &str,
    indirect: bool,
    receiver: bool,
    symbols: &mut dyn Storage<M>,
) -> Result<(usize, Projection<M::TypeIndex>), MemberAccessError> {
    if M::is_empty(source) {
        return Err(MemberAccessError::MissingMember);
    }
    let (owner, writable) = if indirect {
        let CompileType::Ref(reference) = symbols.get_type(source).unqualified(symbols) else {
            return Err(MemberAccessError::MissingReference);
        };
        let writable = reference.mut_base;
        (
            M::dereference(source, symbols).expect("checked reference owner"),
            writable,
        )
    } else {
        (source, base_writable)
    };
    let CompileType::Unit(unit) = symbols.get_type(owner).unqualified(symbols) else {
        return Err(MemberAccessError::MissingMember);
    };
    let (field, member) = M::unit(unit)
        .members
        .iter()
        .enumerate()
        .find(|(_, member)| member.name == name && (receiver || member.public))
        .ok_or(MemberAccessError::MissingMember)?;
    let ty = member.member_type;
    let ty = if symbols.get_type(owner).is_immutable() {
        M::read_only(ty, symbols)
    } else {
        ty
    };
    Ok((
        field,
        Projection {
            owner,
            ty,
            through_ref: indirect,
            writable,
        },
    ))
}

pub fn validate_unary<M: Project>(
    op: &Operator,
    ty: M::TypeIndex,
    writable: bool,
    initializer: bool,
    symbols: &dyn Lookup<M>,
) -> Result<(), UnaryError> {
    if initializer {
        return Err(UnaryError::InvalidAssignment);
    }
    let reference_operator = matches!(op, Operator::AddressOf | Operator::MutOf);
    if !M::is_empty(ty) && !reference_operator {
        match symbols.get_type(ty).unqualified(symbols) {
            CompileType::Function(_) => {
                return Err(UnaryError::InvalidFunctionPointerOperation);
            }
            CompileType::Str => return Err(UnaryError::InvalidStringOperation),
            _ => {}
        }
    }
    if *op == Operator::MutOf && !writable {
        return Err(UnaryError::InvalidAssignment);
    }
    if *op == Operator::Dereference
        && !matches!(
            symbols.get_type(ty).unqualified(symbols),
            CompileType::Ref(_)
        )
    {
        return Err(UnaryError::InvalidDereference);
    }
    Ok(())
}

pub fn index_projection<M: Project>(
    base: M::TypeIndex,
    index: M::TypeIndex,
    base_writable: bool,
    symbols: &mut dyn Storage<M>,
) -> Option<Projection<M::TypeIndex>> {
    if M::is_empty(base)
        || !matches!(symbols.get_type(index).unqualified(symbols),CompileType::Base(b) if b.data_type()==DataType::Integer)
    {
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
