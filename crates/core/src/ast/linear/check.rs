use crate::ast::{TypeIndex, operand::Projection, symbols::Resolution, types::CompileType};
use crate::diagnostic::error::IllegalUseError;
use mlc_syntax::operators::Operator;

pub(in crate::ast) enum MemberAccessError {
    MissingReference,
    MissingMember,
}

pub(in crate::ast) fn member_projection(
    source: TypeIndex,
    base_writable: bool,
    name: &str,
    indirect: bool,
    receiver: bool,
    symbols: &mut dyn Resolution,
) -> Result<(usize, Projection), MemberAccessError> {
    if source.is_empty() {
        return Err(MemberAccessError::MissingMember);
    }
    let (owner, writable) = if indirect {
        let CompileType::Ref(reference) = symbols.get_type(source).unqualified(symbols) else {
            return Err(MemberAccessError::MissingReference);
        };
        let writable = reference.mut_base;
        (
            source.deref(symbols).expect("checked reference owner"),
            writable,
        )
    } else {
        (source, base_writable)
    };
    let CompileType::Unit(unit) = symbols.get_type(owner).unqualified(symbols) else {
        return Err(MemberAccessError::MissingMember);
    };
    if unit
        .attributes
        .contains(&crate::ast::attribute::UnitAttribute::Atomic)
    {
        return Err(MemberAccessError::MissingMember);
    }
    let (field, member) = unit
        .members
        .iter()
        .enumerate()
        .find(|(_, member)| member.name == name && (receiver || member.public))
        .ok_or(MemberAccessError::MissingMember)?;
    let ty = member.member_type;
    let ty = if owner.is_immutable(symbols) {
        ty.with_immutability(true, symbols)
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

pub(in crate::ast) fn validate_unary(
    op: &Operator,
    ty: TypeIndex,
    writable: bool,
    initializer: bool,
    symbols: &dyn Resolution,
) -> Result<(), IllegalUseError> {
    if initializer {
        return Err(IllegalUseError::InvalidAssignment);
    }
    let reference_operator = matches!(op, Operator::AddressOf | Operator::MutOf);
    if !ty.is_empty() && !reference_operator {
        match symbols.get_type(ty).unqualified(symbols) {
            CompileType::Function(_) => {
                return Err(IllegalUseError::InvalidFunctionPointerOperation);
            }
            CompileType::Str => return Err(IllegalUseError::InvalidStringOperation),
            _ => {}
        }
    }
    if *op == Operator::MutOf && !writable {
        return Err(IllegalUseError::InvalidAssignment);
    }
    if *op == Operator::Dereference && !ty.is_ref(symbols) {
        return Err(IllegalUseError::InvalidDereference);
    }
    Ok(())
}

pub(in crate::ast) fn index_projection(
    base: TypeIndex,
    index: TypeIndex,
    base_writable: bool,
    symbols: &mut dyn Resolution,
) -> Option<Projection> {
    if base.is_empty() || !index.is_integer(symbols) {
        return None;
    }
    let (owner, element, writable, through_ref) = match symbols.get_type(base).unqualified(symbols)
    {
        CompileType::List(list) => (base, list.element_type, base_writable, false),
        CompileType::Ref(reference) => {
            let writable = reference.mut_base;
            let pointee = base.deref(symbols).expect("checked reference element");
            (pointee, pointee, writable, true)
        }
        _ => return None,
    };
    let immutable = if through_ref {
        !writable
    } else {
        base.is_immutable(symbols)
    };
    let ty = if immutable {
        element.with_immutability(true, symbols)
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
