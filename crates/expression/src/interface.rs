//! Interface calls. Resolve names in the host, keep receiver conventions,
//! parameter ordering, specialization and final ELIR assembly here.
use crate::call::{Arguments, EmptySpreads};
use mlc_core::{InterfaceIndex, TypeIndex, signature::InterfaceSymbol};
use mlc_elir::{Callee, ElirError, OperandInput, OperandSource};
use mlc_syntax::{
    operators::Operator,
    parser::out::{ReceiverKind, Span, Spanned, TempType},
};

type Types = Vec<Spanned<TempType>>;
type Result<T> = std::result::Result<T, ElirError>;

#[derive(Debug, PartialEq, Eq)]
pub enum Invalid {
    OwnedThroughReference,
    Immutable,
    Constants,
}

/// The receiver can be implicit, supplied explicitly on a path, or absent.
pub enum Origin<T, V> {
    Associated(T),
    Path,
    Member { base: V, at: Span, indirect: bool },
}

pub trait Host<V> {
    fn symbol(&self, index: InterfaceIndex, generic: bool) -> &InterfaceSymbol;
    fn mark_write(&self, base: &V);
    fn writable(&self, base: &V) -> bool;
    fn borrow(&mut self, base: V, op: Operator, at: Span) -> Result<V>;
    fn environment(
        &mut self,
        index: InterfaceIndex,
        generic: bool,
        args: &mut Vec<(Span, V)>,
        explicit_receiver: bool,
    ) -> Result<()>;
    fn infer(
        &mut self,
        index: InterfaceIndex,
        owner: Option<TypeIndex>,
        args: &[(Span, V)],
        constants: Types,
    ) -> Result<InterfaceIndex>;
    fn invalid(&mut self, cause: Invalid, span: Span) -> ElirError;
}

fn receiver(
    kind: ReceiverKind,
    indirect: bool,
    writable: impl FnOnce() -> bool,
) -> std::result::Result<Option<Operator>, Invalid> {
    if kind.owned() && indirect {
        return Err(Invalid::OwnedThroughReference);
    }
    if kind.owned() || indirect {
        return Ok(None);
    }
    if kind.mutable() {
        if !writable() {
            return Err(Invalid::Immutable);
        }
        Ok(Some(Operator::MutOf))
    } else {
        Ok(Some(Operator::AddressOf))
    }
}

/// Complete the environment before inserting the receiver. Empty spreads
/// retain their evaluation positions relative to the explicit arguments.
pub fn bind<V, E>(
    host: &mut dyn Host<V>,
    index: InterfaceIndex,
    generic: bool,
    origin: Origin<TypeIndex, V>,
    constants: Types,
    (mut args, mut effects): Arguments<V, E>,
    span: Span,
) -> Result<(InterfaceIndex, Arguments<V, E>)> {
    let symbol = host.symbol(index, generic);
    let explicit_receiver = matches!(origin, Origin::Path) && symbol.receiver_type.is_some();
    let mut implicit = None;
    let mut owner = None;
    match origin {
        Origin::Associated(ty) => owner = Some(ty),
        Origin::Member { base, at, indirect } if symbol.receiver_type.is_some() => {
            let kind = symbol.receiver;
            if !indirect && kind.mutable() {
                host.mark_write(&base);
            }
            let op = receiver(kind, indirect, || host.writable(&base)).map_err(|cause| {
                let position = if cause == Invalid::OwnedThroughReference {
                    at
                } else {
                    span
                };
                host.invalid(cause, position)
            })?;
            let value = match op {
                Some(op) => host.borrow(base, op, at)?,
                None => base,
            };
            effects.after_receiver();
            implicit = Some((at, value));
        }
        _ => {}
    }
    host.environment(index, generic, &mut args, explicit_receiver)?;
    if let Some(receiver) = implicit {
        args.insert(0, receiver);
    }
    let index = if generic {
        host.infer(index, owner, &args, constants)?
    } else if !constants.is_empty() {
        return Err(host.invalid(Invalid::Constants, span));
    } else {
        index
    };
    Ok((index, (args, effects)))
}

pub fn parameters(symbol: &InterfaceSymbol, has_owner: bool) -> Vec<TypeIndex> {
    symbol
        .receiver_type
        .filter(|_| !has_owner)
        .into_iter()
        .chain(symbol.params.iter().map(|p| p.0))
        .collect()
}

/// Ignore the receiver and the unnamed C variadic tail when collecting inlay hints.
pub fn lower<M: mlc_elir::Model, V>(
    index: M::InterfaceIndex,
    receiver: Option<M::TypeIndex>,
    params: &[(M::TypeIndex, String)],
    result_type: Option<M::TypeIndex>,
    args: Vec<(Span, V)>,
    effects: EmptySpreads<OperandInput<M>>,
    pipeline: bool,
    span: Span,
    mut convert: impl FnMut(V, Option<M::TypeIndex>, Span) -> Result<OperandInput<M>>,
) -> Result<(OperandSource<M>, Vec<(Span, String)>)> {
    let parameters = args
        .iter()
        .skip(usize::from(receiver.is_some()))
        .zip(params)
        .filter(|(_, (_, name))| name != "...")
        .map(|((span, _), (_, name))| (*span, name.clone()))
        .collect();
    let mut types = receiver.into_iter().chain(
        params
            .iter()
            .filter(|(_, name)| name != "...")
            .map(|(ty, _)| *ty),
    );
    let mut values = args
        .into_iter()
        .map(|(at, value)| convert(value, types.next(), at))
        .collect::<Result<Vec<_>>>()?;
    effects.insert(&mut values, 0);
    Ok((
        OperandSource::Call {
            result_type,
            callee: Callee::Interface(index),
            pipeline,
            values,
            span,
        },
        parameters,
    ))
}

#[derive(Clone, Copy)]
pub enum Site {
    Associated,
    Member { on_self: bool },
    Auto { argument: bool },
}
#[derive(Debug, PartialEq, Eq)]
pub enum LookupError {
    Unknown,
    Inaccessible,
}
pub trait Lookup<T, I> {
    fn candidate(&mut self, owner: T, name: &str) -> Option<I>;
    fn pointee(&mut self, ty: T) -> Option<T>;
    fn has_receiver(&self, index: I) -> bool;
    fn visible(&self, index: I, on_self: bool) -> bool;
    fn guaranteed(&self, owner: T, index: I) -> bool;
}

/// A macro argument checks visibility at its original site. It cannot borrow
/// generic constraints from the expansion site.
pub fn select<T: Copy, I: Copy>(
    host: &mut dyn Lookup<T, I>,
    owner: T,
    name: &str,
    site: Site,
) -> std::result::Result<(I, Option<T>), LookupError> {
    let (index, pointee) = if matches!(site, Site::Auto { .. }) {
        auto_candidate(
            host,
            owner,
            |h, t| h.candidate(t, name),
            |h, t| h.pointee(t),
        )
    } else {
        (host.candidate(owner, name), None)
    };
    let index = index.ok_or(LookupError::Unknown)?;
    let visible = match site {
        Site::Associated => !host.has_receiver(index) && host.visible(index, false),
        Site::Member { on_self } => host.visible(index, on_self) || host.guaranteed(owner, index),
        Site::Auto { argument } => {
            host.has_receiver(index)
                && (host.visible(index, false) || !argument && host.guaranteed(owner, index))
        }
    };
    visible
        .then_some((index, pointee))
        .ok_or(LookupError::Inaccessible)
}

/// Name lookup and access are deliberately separate. An inaccessible direct
/// candidate shadows an accessible method on the pointee.
fn auto_candidate<T: Copy, I, S: ?Sized>(
    host: &mut S,
    original: T,
    mut lookup: impl FnMut(&mut S, T) -> Option<I>,
    pointee: impl FnOnce(&mut S, T) -> Option<T>,
) -> (Option<I>, Option<T>) {
    if let Some(candidate) = lookup(host, original) {
        return (Some(candidate), None);
    }
    let Some(ty) = pointee(host, original) else {
        return (None, None);
    };
    (lookup(host, ty), Some(ty))
}

pub enum Member<T> {
    EnumValue(T),
    FirstByte,
    Field,
    Method,
}
/// Callable fields shadow named methods. Built-in accessors require zero arguments.
pub fn member<M: mlc_core::Model>(
    types: &dyn mlc_core::Lookup<M>,
    owner: M::TypeIndex,
    name: &str,
    indirect: bool,
    explicit: bool,
    arity: usize,
) -> Option<Member<M::TypeIndex>> {
    use mlc_core::CompileType;
    match types.get_type(owner).unqualified(types) {
        CompileType::Enum(e) if !explicit && !indirect && name == "value" => {
            (arity == 0).then_some(Member::EnumValue(e.underlying))
        }
        CompileType::Str if !explicit && name == "first_byte" => {
            (arity == 0).then_some(Member::FirstByte)
        }
        CompileType::Unit(unit) if M::unit(unit).members.iter().any(|m| m.name == name) => {
            Some(Member::Field)
        }
        _ => Some(Member::Method),
    }
}
use crate::operand::{OperandModel, ResolvedOperand};

pub fn enum_value<M: OperandModel>(
    mut base: ResolvedOperand<M>,
    ty: M::TypeIndex,
    base_span: Span,
    span: Span,
    config: &mut M::Config,
    symbols: &M::Symbols<'_>,
) -> Result<ResolvedOperand<M>> {
    let constant = base.constant.take();
    if let Some(literal) = constant.clone().and_then(|v| v.scalar(config, symbols)) {
        return Ok(ResolvedOperand::scalar_constant(
            M::scalar(ty, M::literal(&literal).to_owned()),
            span,
        ));
    }
    let input = Box::new(base.into_input(base_span)?.source);
    let mut value = ResolvedOperand::value(
        OperandSource::Unary {
            op: Operator::EnumValue,
            input,
            ty,
            span,
        },
        ty,
    );
    value.constant = constant;
    Ok(value)
}

pub fn first_byte<M: OperandModel>(
    mut base: ResolvedOperand<M>,
    owner: M::TypeIndex,
    ty: M::TypeIndex,
    indirect: bool,
    base_span: Span,
    span: Span,
    config: &mut M::Config,
    symbols: &M::Symbols<'_>,
) -> Result<ResolvedOperand<M>> {
    if !indirect
        && let Some(mlc_elir::ConstantData::String(value)) = base.take_constant(config, symbols)
    {
        let byte = value.as_bytes().first().copied().unwrap_or(0);
        return Ok(ResolvedOperand::scalar_constant(
            M::scalar(ty, byte.to_string()),
            span,
        ));
    }
    let mut input = base.into_input(base_span)?;
    if indirect {
        input.source = OperandSource::Deref {
            source: Box::new(input.source),
            pointee: owner,
            writable: false,
            span: base_span,
        };
    }
    Ok(ResolvedOperand::value(
        OperandSource::Intrinsic {
            result_type: Some(ty),
            op: mlc_elir::Intrinsic::StrFirstByte,
            values: vec![input],
            span,
        },
        ty,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn borrow_only_direct_shared_or_exclusive_receivers() {
        assert_eq!(
            receiver(ReceiverKind::Shared, false, || false),
            Ok(Some(Operator::AddressOf))
        );
        assert_eq!(
            receiver(ReceiverKind::Exclusive, false, || false),
            Err(Invalid::Immutable)
        );
        assert_eq!(
            receiver(ReceiverKind::Exclusive, true, || panic!()),
            Ok(None)
        );
        assert_eq!(
            receiver(ReceiverKind::MutableValue, false, || panic!()),
            Ok(None)
        );
        assert_eq!(
            receiver(ReceiverKind::Value, true, || panic!()),
            Err(Invalid::OwnedThroughReference)
        );
    }
    #[test]
    fn direct_candidate_shadows_pointee() {
        assert_eq!(
            auto_candidate(&mut (), 1, |_, _| Some(7), |_, _| panic!()),
            (Some(7), None)
        );
        assert_eq!(
            auto_candidate(&mut (), 1, |_, ty| (ty == 2).then_some(8), |_, _| Some(2)),
            (Some(8), Some(2))
        );
    }

    #[test]
    fn auto_argument_may_not_use_expansion_site_proof() {
        struct Methods;
        impl Lookup<u8, u8> for Methods {
            fn candidate(&mut self, ty: u8, _: &str) -> Option<u8> {
                Some(ty)
            }
            fn pointee(&mut self, _: u8) -> Option<u8> {
                unreachable!()
            }
            fn has_receiver(&self, _: u8) -> bool {
                true
            }
            fn visible(&self, _: u8, on_self: bool) -> bool {
                on_self
            }
            fn guaranteed(&self, _: u8, _: u8) -> bool {
                true
            }
        }
        assert_eq!(
            select(&mut Methods, 2, "display", Site::Auto { argument: true }),
            Err(LookupError::Inaccessible)
        );
        assert_eq!(
            select(&mut Methods, 2, "display", Site::Auto { argument: false }),
            Ok((2, None))
        );
        assert_eq!(
            select(&mut Methods, 2, "display", Site::Associated),
            Err(LookupError::Inaccessible)
        );
    }
}
