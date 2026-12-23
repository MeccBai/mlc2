//! Member, index and unary rules on the shared type model.
use mlc_core::{CompileType, Lookup, Storage};
use mlc_syntax::operators::Operator;

pub use mlc_type::projection::{Project, index_projection};

pub use mlc_core::Projection;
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
