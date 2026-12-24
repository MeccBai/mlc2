//! Invocation rules on resolved types. The host owns interning, constant evaluation and diagnostics.
use crate::{Builtin, BuiltinDefinition};
use mlc_core::{
    CompileType, DataType, Lookup, Model,
    ir::{self, Callee, Intrinsic, OperandInput, OperandSource},
};
use mlc_syntax::parser::out::Span;

pub mod atomic;

#[derive(Debug, PartialEq, Eq)]
pub enum Form {
    Dispatch,
    Ordinary,
    Invalid,
}

pub fn form(kind: Builtin, explicit: bool) -> Form {
    match kind {
        Builtin::VPtr | Builtin::VMutPtr | Builtin::ResVPtr if !explicit => Form::Dispatch,
        Builtin::ReturnOf
        | Builtin::ArgsOf
        | Builtin::Types
        | Builtin::Predicate(_)
        | Builtin::Tuple
        | Builtin::VTable
        | Builtin::ResVTable
        | Builtin::VPtr
        | Builtin::VMutPtr
        | Builtin::ResVPtr => Form::Invalid,
        _ => Form::Ordinary,
    }
}
pub fn accepts_types(def: &BuiltinDefinition, count: usize) -> bool {
    count == def.type_arguments
        || (count == 0 && matches!(def.kind, Builtin::UnsafeCreate | Builtin::UnsafeDelete))
}

/// Bit operations reinterpret every base scalar at the common operand width.
pub fn bit_arguments<'a>(mut args: impl Iterator<Item = Option<&'a mlc_core::BaseType>>) -> bool {
    let Some(Some(first)) = args.next() else {
        return false;
    };
    args.all(|base| base.is_some_and(|b| b.bits() == first.bits()))
}

pub trait Host<M: Model> {
    fn types(&self) -> &dyn Lookup<M>;
    fn base(&self, kind: DataType, bits: usize, signed: bool) -> M::TypeIndex;
    fn reference(&mut self, ty: M::TypeIndex, mutable: bool) -> M::TypeIndex;
    fn resource(&mut self, ty: M::TypeIndex) -> M::TypeIndex;
    fn mutable_str(&mut self) -> M::TypeIndex;
    fn unqualified(&mut self, ty: M::TypeIndex) -> M::TypeIndex;
    fn compatible(&self, expected: M::TypeIndex, actual: M::TypeIndex, tolerant: bool) -> bool;
    fn has_res(&self, ty: M::TypeIndex) -> bool;
    fn is_async(&self, ty: M::TypeIndex) -> bool;
    fn count_fits(&mut self, uintptr: M::TypeIndex) -> bool;
}

pub enum Error {
    Invalid,
    ResourceAggregate,
    CountOverflow,
}

pub struct Plan<I: ir::Model> {
    intrinsic: Option<Intrinsic<I>>,
    pub result_type: Option<I::TypeIndex>,
    pub targets: [Option<I::TypeIndex>; 3],
}

impl<I: ir::Model> Plan<I> {
    pub fn source(
        self,
        kind: Builtin,
        values: Vec<OperandInput<I>>,
        span: Span,
    ) -> OperandSource<I> {
        match self.intrinsic {
            Some(op) => OperandSource::Intrinsic {
                result_type: self.result_type,
                op,
                values,
                span,
            },
            None => OperandSource::Call {
                result_type: self.result_type,
                callee: Callee::Builtin(kind),
                values,
                pipeline: false,
                span,
            },
        }
    }

    /// Construct a fresh aggregate directly from its fields, without copying a temporary.
    pub fn take_fields(
        &mut self,
        source: Option<&mut OperandSource<I>>,
    ) -> Option<Vec<OperandInput<I>>> {
        if let Some(Intrinsic::Create { aggregate, .. }) = &mut self.intrinsic
            && let Some(OperandSource::Aggregate {
                structure, values, ..
            }) = source
        {
            *aggregate = Some(*structure);
            return Some(std::mem::take(values));
        }
        None
    }
}

pub fn plan<M: Model, I: ir::Model<TypeIndex = M::TypeIndex>>(
    host: &mut dyn Host<M>,
    kind: Builtin,
    target: Option<M::TypeIndex>,
    mut args: impl Iterator<Item = M::TypeIndex>,
    constant: bool,
    str_type: M::TypeIndex,
    uintptr: M::TypeIndex,
) -> Result<Plan<I>, Error> {
    use Builtin::*;
    let source = args.next().expect("checked builtin arity");
    let mut targets = [None; 3];
    let byte = host.base(DataType::Integer, 8, true);
    let length = host.base(DataType::Integer, 64, false);
    let ty = |t| host.types().get_type(t).unqualified(host.types());
    let is_str = |t| matches!(ty(t), CompileType::Str);
    let integer =
        || matches!(ty(source), CompileType::Base(b) if b.data_type() == DataType::Integer);
    let (op, result_type) = match kind {
        Abort | Panic | CtfePrint | CtfePrintln | CtfeError | ConstCStr | StrAsPtr | StrLen
        | StrFirstByte | StrEq | StrAt | StrView | StrMutView => {
            if !is_str(source)
                || (!matches!(kind, StrAt | StrView | StrMutView) && !args.all(is_str))
            {
                return Err(Error::Invalid);
            }
            match kind {
                Abort => (Some(Intrinsic::Abort), None),
                Panic => (Some(Intrinsic::Panic), None),
                CtfePrint | CtfePrintln | CtfeError => (None, None),
                ConstCStr | StrAsPtr => {
                    (Some(Intrinsic::StrPtr), Some(host.reference(byte, false)))
                }
                StrLen => (Some(Intrinsic::StrLen), Some(length)),
                StrFirstByte => (
                    Some(Intrinsic::StrFirstByte),
                    Some(host.base(DataType::Integer, 8, false)),
                ),
                StrEq => (
                    Some(Intrinsic::StrEq),
                    Some(host.base(DataType::Boolean, 1, false)),
                ),
                StrAt => {
                    targets[1] = Some(length);
                    (
                        Some(Intrinsic::StrAt),
                        Some(host.base(DataType::Integer, 8, false)),
                    )
                }
                StrView | StrMutView => {
                    let result = if kind == StrMutView {
                        if !host.types().get_type(source).is_mutable_str(host.types()) {
                            return Err(Error::Invalid);
                        }
                        host.unqualified(source)
                    } else {
                        str_type
                    };
                    targets[1] = Some(length);
                    targets[2] = Some(length);
                    (Some(Intrinsic::StrView), Some(result))
                }
                _ => unreachable!(),
            }
        }
        StrFromParts | StrMutFromParts => {
            let mutable = kind == StrMutFromParts;
            let pointer = host.reference(byte, mutable);
            if !host.compatible(pointer, source, true) {
                return Err(Error::Invalid);
            }
            targets[1] = Some(length);
            (
                Some(Intrinsic::StrFromParts),
                Some(if mutable {
                    host.mutable_str()
                } else {
                    str_type
                }),
            )
        }
        Address => {
            let pointee = target.expect("address type");
            if !integer()
                || host.has_res(pointee)
                || (!constant && !host.compatible(uintptr, source, false))
            {
                return Err(Error::Invalid);
            }
            targets[0] = Some(uintptr);
            (
                Some(Intrinsic::Address { pointee }),
                Some(host.reference(pointee, true)),
            )
        }
        GetAddr => {
            if !matches!(ty(source),CompileType::Ref(r) if !r.ownership)
                && !matches!(ty(source), CompileType::Function(_))
            {
                return Err(Error::Invalid);
            }
            (Some(Intrinsic::Cast { target: uintptr }), Some(uintptr))
        }
        Cast => {
            let target = target.expect("cast type");
            if !matches!(
                (ty(source), ty(target)),
                (CompileType::Base(_), CompileType::Base(_))
            ) {
                return Err(Error::Invalid);
            }
            (
                Some(Intrinsic::Cast { target }),
                Some(host.unqualified(target)),
            )
        }
        UnsafeCreate => {
            let element_type = host.unqualified(target.unwrap_or(source));
            if !host.compatible(element_type, source, false)
                || matches!(
                    host.types().get_type(source).unqualified(host.types()),
                    CompileType::Ref(_)
                )
                || host.is_async(source)
            {
                return Err(Error::Invalid);
            }
            targets[0] = Some(element_type);
            (
                Some(Intrinsic::Create {
                    element_type,
                    aggregate: None,
                }),
                Some(host.reference(element_type, true)),
            )
        }
        Alloc | NullAlloc => {
            let element_type = target.expect("allocation element");
            if !integer() {
                return Err(Error::Invalid);
            }
            if kind == Alloc && host.has_res(element_type) {
                return Err(Error::ResourceAggregate);
            }
            if !host.count_fits(uintptr) {
                return Err(Error::CountOverflow);
            }
            (
                Some(Intrinsic::Alloc {
                    element_type,
                    null_init: kind == NullAlloc,
                    raw: false,
                }),
                Some(host.resource(element_type)),
            )
        }
        UnsafeDelete => {
            let CompileType::Ref(r) = ty(source) else {
                return Err(Error::Invalid);
            };
            if r.ownership
                || !r.mut_base
                || r.level != 1
                || target.is_some_and(|t| !host.compatible(t, r.base, false))
            {
                return Err(Error::Invalid);
            }
            let element = r.base;
            (
                Some(Intrinsic::Dealloc {
                    resource_type: host.resource(element),
                    raw: true,
                }),
                None,
            )
        }
        Dealloc => {
            let target = target.expect("deallocation element");
            if !matches!(ty(source),CompileType::Ref(r) if r.ownership && r.level==1 && host.compatible(target,r.base,false))
            {
                return Err(Error::Invalid);
            }
            targets[0] = Some(source);
            (
                Some(Intrinsic::Dealloc {
                    resource_type: source,
                    raw: false,
                }),
                None,
            )
        }
        _ => unreachable!("handled special builtin"),
    };
    Ok(Plan {
        intrinsic: op,
        result_type,
        targets,
    })
}

pub fn wide_integer<I: ir::Model>(
    kind: Builtin,
    at: Span,
    get: impl FnOnce() -> Option<i128>,
) -> Option<OperandInput<I>> {
    let bits = match kind {
        Builtin::Cast => 128,
        Builtin::Alloc | Builtin::NullAlloc => 64,
        _ => return None,
    };
    let value = get()?;
    if i32::try_from(value).is_ok() {
        return None;
    }
    Some(OperandInput {
        source: OperandSource::WideInt {
            value,
            bits,
            span: at,
        },
        target: None,
        transfer: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dispatch_constructors_reject_explicit_type_arguments() {
        for kind in [Builtin::VPtr, Builtin::VMutPtr, Builtin::ResVPtr] {
            assert_eq!(form(kind, false), Form::Dispatch);
            assert_eq!(form(kind, true), Form::Invalid);
        }
        assert_eq!(form(Builtin::VTable, false), Form::Invalid);
    }
    #[test]
    fn only_create_and_delete_infer_their_element_type() {
        for def in crate::FUNCTIONS.iter().filter(|d| d.type_arguments > 0) {
            assert!(accepts_types(def, def.type_arguments));
            assert!(!accepts_types(def, def.type_arguments + 1));
            assert_eq!(
                accepts_types(def, 0),
                matches!(def.kind, Builtin::UnsafeCreate | Builtin::UnsafeDelete)
            );
        }
    }
}
