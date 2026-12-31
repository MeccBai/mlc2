//! Match an interface against concrete signatures without owning a symbol table.
//! Local variables are inferred only from the selected signature. The host
//! resolves nominal paths and materializes the concrete method substitutions.
use crate::{
    capability::{Checked, call_compatible},
    proof::{Bindings, bare, plain},
    solver::{method_key, path_type},
};
use mlc_core::{CompileType, DataType, Lookup, Model, SourceSummary, Storage};
use mlc_syntax::{
    operators::Operator,
    parser::out::{
        ReceiverKind, Spanned, TempConstraints, TempGenericParam, TempInterfaceSymbol, TempPath,
        TempType,
    },
};
use std::collections::{HashMap, HashSet};

pub struct Signature<M: Model, Evidence> {
    pub receiver: Option<M::TypeIndex>,
    pub params: Vec<M::TypeIndex>,
    pub ret: Option<M::TypeIndex>,
    pub contract: M::Contract,
    pub implementation: Option<Evidence>,
}

pub trait Host<M: Model> {
    type Arena: Storage<M> + ?Sized;
    type Evidence;
    fn arena(&self) -> &Self::Arena;
    fn arena_mut(&mut self) -> &mut Self::Arena;
    fn bindings(&self) -> &Bindings<M::TypeIndex>;
    fn bindings_mut(&mut self) -> &mut Bindings<M::TypeIndex>;
    fn resolve(&mut self, ty: &Spanned<TempType>) -> Checked<M::TypeIndex>;
    fn associated(&self, owner: M::TypeIndex, name: &str) -> Checked<M::TypeIndex>;
    fn signature(
        &mut self,
        owner: M::TypeIndex,
        method: &TempInterfaceSymbol,
    ) -> Checked<Signature<M, Self::Evidence>>;
    fn is_capability(&self, path: &TempPath) -> bool;
    fn check_capability(
        &mut self,
        path: &TempPath,
        args: &[Spanned<TempType>],
        ty: M::TypeIndex,
        span: mlc_syntax::parser::out::Span,
    ) -> Checked<()>;
    fn arguments(unit: &M::UnitType) -> Option<&[M::TypeIndex]>;
    fn contains_function(&self, ty: M::TypeIndex) -> bool;
    fn accepts(&self, target: M::TypeIndex, source: M::TypeIndex) -> bool;
    fn same_argument(&self, lhs: M::TypeIndex, rhs: M::TypeIndex) -> bool;
}

/// Ordered requirements can refer to earlier associated types. Method evidence
/// is discarded on failure, including a mismatch after a successful lookup.
pub fn verify<M: Model, H: Host<M>>(
    host: &mut H,
    owner: M::TypeIndex,
    parameters: &[TempGenericParam],
    requirements: &[Spanned<TempConstraints>],
) -> Checked<HashMap<(M::TypeIndex, String), H::Evidence>> {
    let locals = parameters
        .iter()
        .map(|p| p.name.as_str())
        .collect::<HashSet<_>>();
    let mut methods = HashMap::new();
    for (rule, _) in requirements {
        match rule {
            TempConstraints::Alias(_, rhs) => {
                // Check public visibility even when a nested type would otherwise
                // resolve with same-module access.
                for path in crate::aliases::projections(&rhs.0) {
                    if let Some(mut ty) = host.bindings().types.get(&path.segments[0]).copied() {
                        for member in &path.segments[1..] {
                            ty = host.associated(ty, member)?;
                        }
                    }
                }
                host.resolve(rhs)?;
            }
            TempConstraints::Using(name) => {
                let ty = host.associated(owner, name)?;
                host.bindings_mut().types.insert(name.to_owned(), ty);
            }
            TempConstraints::Interface(method) => {
                let key = method_key(method);
                let implementation = host
                    .signature(owner, method)
                    .and_then(|sig| {
                        compare(host, method, &sig, &locals)?;
                        Ok(sig.implementation)
                    })
                    .map_err(|msg| {
                        let ty = host.arena().get_type(owner).format(host.arena());
                        format!("required interface `{ty}::{key}` {msg}")
                    })?;
                if let Some(implementation) = implementation {
                    methods.insert((owner, key), implementation);
                }
            }
            _ => return Err("unsupported interface requirement".into()),
        }
    }
    Ok(methods)
}

pub fn check_receiver(
    expected: ReceiverKind,
    expected_op: Option<&Operator>,
    actual: ReceiverKind,
    actual_op: Option<&Operator>,
) -> Checked<()> {
    let compatible = match expected_op {
        Some(op) if op.is_call() => actual_op.is_some_and(|actual| call_compatible(op, actual)),
        _ => actual == expected,
    };
    compatible
        .then_some(())
        .ok_or_else(|| "incompatible receiver".into())
}

/// Native scalar operators have no named method to resolve.
#[derive(Debug, PartialEq, Eq)]
pub enum ScalarResult {
    Boolean,
    Operand,
}
pub fn scalar_result(
    data: DataType,
    op: &Operator,
    receiver: ReceiverKind,
) -> Option<ScalarResult> {
    if receiver != ReceiverKind::Shared {
        return None;
    }
    let number = matches!(data, DataType::Integer | DataType::Float);
    if (number && op.is_comparison())
        || (data == DataType::Boolean && matches!(op, Operator::Equal | Operator::NotEqual))
    {
        Some(ScalarResult::Boolean)
    } else if number
        && matches!(
            op,
            Operator::Add
                | Operator::Subtract
                | Operator::Divide
                | Operator::Multiply
                | Operator::Remainder
        )
    {
        Some(ScalarResult::Operand)
    } else {
        None
    }
}
fn compare<M: Model, H: Host<M>>(
    host: &mut H,
    method: &TempInterfaceSymbol,
    sig: &Signature<M, H::Evidence>,
    locals: &HashSet<&str>,
) -> Checked<()> {
    let mut expected = SourceSummary::default();
    let mut write_ranges = vec![];
    if !method.writes.is_empty() && method.receiver.present() {
        if sig.receiver.is_none() && method.writes.iter().any(|&(s, t)| s == 0 || t == 0) {
            return Err("a function pointer has no Self write endpoint".into());
        }
        write_ranges.push(0..usize::from(sig.receiver.is_some()));
    }
    if method.receiver.present() {
        let marks = method.receiver_slot.map(|x| vec![x]).unwrap_or_else(|| {
            host.bindings().marks["Self"]
                .first()
                .cloned()
                .unwrap_or_default()
        });
        if sig.receiver.is_none() {
            if !marks.is_empty() {
                return Err("a function pointer has no Self source".into());
            }
        } else {
            expected.inputs.push(marks);
        }
    }
    let invocation = crate::capability::tag(method)?.is_some_and(|op| op.is_call());
    let mut actual = sig.params.iter().copied();
    for p in &method.params {
        let ty = p.ty.as_ref().ok_or("missing required parameter type")?;
        let start = expected.inputs.len();
        let slots = host.bindings().slots(&ty.0);
        if let Some(id) = bare(&ty.0)
            .and_then(|n| host.bindings().types.get(n))
            .copied()
            && !M::is_empty(id)
            && let CompileType::TypePack(items) = host.arena().get_type(id)
        {
            for (i, item) in items.iter().enumerate() {
                let t = actual.next().ok_or("too few arguments")?;
                if !host.same_argument(*item, t) && !(invocation && host.accepts(t, *item)) {
                    let arena = host.arena();
                    if invocation {
                        return Err(format!(
                            "Callable argument {} type mismatch: expected {}, found {}",
                            sig.params.len() - actual.len(),
                            arena.get_type(t).format(arena),
                            arena.get_type(*item).format(arena)
                        ));
                    }
                    return Err(format!(
                        "type pack argument mismatch at {i}: expected {}, found {}",
                        arena.get_type(*item).format(arena),
                        arena.get_type(t).format(arena)
                    ));
                }
                expected
                    .inputs
                    .push(slots.get(i).cloned().unwrap_or_default());
            }
        } else {
            let t = actual.next().ok_or("too few arguments")?;
            check_type(host, ty, Some(t), locals, true)?;
            expected
                .inputs
                .push(slots.first().cloned().unwrap_or_default());
        }
        if !method.writes.is_empty() {
            write_ranges.push(start..expected.inputs.len());
        }
    }
    for &(src, dst) in &method.writes {
        for i in write_ranges[src].clone() {
            for j in write_ranges[dst].clone() {
                expected.writes.push((i, j));
            }
        }
    }
    if actual.next().is_some() {
        return Err("too many arguments".into());
    }
    if let Some(ty) = &method.return_type {
        check_type(host, ty, sig.ret, locals, false)?;
        expected.output = host
            .bindings()
            .slots(&ty.0)
            .first()
            .cloned()
            .unwrap_or_default();
    } else if sig.ret.is_some() {
        return Err("expected void".into());
    }
    while expected.inputs.last().is_some_and(Vec::is_empty) {
        expected.inputs.pop();
    }
    if !sig.contract.as_ref().fits::<M>(
        &expected,
        sig.receiver
            .iter()
            .copied()
            .chain(sig.params.iter().copied())
            .map(Some),
        sig.ret,
        host.arena(),
    ) {
        return Err("return source exceeds the required contract".into());
    }
    Ok(())
}

// Match only the interface's local variables. Full resolution afterwards
// validates the enclosing constructor, reference kind and array length.
fn infer_local<M: Model, H: Host<M>>(
    host: &mut H,
    pattern: &TempType,
    actual: M::TypeIndex,
    locals: &HashSet<&str>,
) -> Checked<()> {
    if M::is_empty(actual) {
        return Err("cannot infer a local type from void".into());
    }
    if let Some(name) = bare(pattern)
        && locals.contains(name)
    {
        if let Some(&bound) = host.bindings().types.get(name)
            && !host.same_argument(bound, actual)
        {
            return Err(format!("inconsistent inferred type for `{name}`"));
        }
        host.bindings_mut().types.insert(name.to_owned(), actual);
        return Ok(());
    }
    let storage = host.arena();
    match (
        plain(pattern),
        storage.get_type(actual).unqualified(storage),
    ) {
        (TempType::Reference { inner, .. }, CompileType::Ref(reference)) => {
            let pointed = reference
                .clone()
                .deref(host.arena_mut())
                .ok_or("expected reference")?;
            infer_local(host, &inner.0, pointed, locals)?;
        }
        (TempType::Array { element, .. }, CompileType::List(list)) => {
            let item = list.element_type;
            infer_local(host, &element.0, item, locals)?;
        }
        (TempType::Generic { args, .. }, CompileType::Unit(unit)) => {
            if let Some(items) = H::arguments(unit) {
                let items = items.to_vec();
                for ((ty, _), item) in args.iter().zip(items) {
                    infer_local(host, ty, item, locals)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}
fn check_type<M: Model>(
    host: &mut impl Host<M>,
    raw: &Spanned<TempType>,
    actual: Option<M::TypeIndex>,
    locals: &HashSet<&str>,
    input: bool,
) -> Checked<()> {
    if !locals.is_empty()
        && let Some(actual) = actual
    {
        infer_local(host, &raw.0, actual, locals)?;
    }
    if let Some((path, args)) = path_type(plain(&raw.0))
        && !bare(&raw.0).is_some_and(|n| host.bindings().types.contains_key(n))
        && host.is_capability(path)
    {
        return host.check_capability(path, args, actual.ok_or("expected non-void result")?, raw.1);
    }
    let expected = host.resolve(raw)?;
    let Some(actual) = actual else {
        return if M::is_empty(expected) {
            Ok(())
        } else {
            Err("unexpected void".into())
        };
    };
    if M::is_empty(expected) {
        return Err("expected void".into());
    }
    // Callable results drop the outer binding qualifier. Keep the inner
    // qualification (notably mut str) and the source contract intact.
    let expected = match host.arena().get_type(expected) {
        CompileType::Qualified { base, immut: true } if !input => *base,
        _ => expected,
    };
    let fits = if host.contains_function(expected) {
        if input {
            host.accepts(actual, expected)
        } else {
            host.accepts(expected, actual)
        }
    } else {
        host.same_argument(expected, actual)
    };
    if !fits {
        let arena = host.arena();
        return Err(format!(
            "expected `{}`, found `{}`",
            arena.get_type(expected).format(arena),
            arena.get_type(actual).format(arena)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn receiver_matching_only_relaxes_callable_direction() {
        use ReceiverKind::*;
        assert!(check_receiver(Shared, Option::None, Exclusive, Option::None).is_err());
        assert!(
            check_receiver(
                Exclusive,
                Some(&Operator::CallMut),
                Shared,
                Some(&Operator::Call)
            )
            .is_ok()
        );
        assert!(
            check_receiver(
                Shared,
                Some(&Operator::Call),
                Exclusive,
                Some(&Operator::CallMut)
            )
            .is_err()
        );
        assert!(check_receiver(Shared, Some(&Operator::Call), Shared, Option::None).is_err());
    }

    #[test]
    fn scalar_requirements_are_distinct_from_methods() {
        use ReceiverKind::{Exclusive, Shared};
        assert_eq!(
            scalar_result(DataType::Boolean, &Operator::Equal, Shared),
            Some(ScalarResult::Boolean)
        );
        assert_eq!(
            scalar_result(DataType::Boolean, &Operator::Add, Shared),
            None
        );
        assert_eq!(
            scalar_result(DataType::Integer, &Operator::Add, Shared),
            Some(ScalarResult::Operand)
        );
        assert_eq!(
            scalar_result(DataType::Float, &Operator::Add, Exclusive),
            None
        );
    }
}
