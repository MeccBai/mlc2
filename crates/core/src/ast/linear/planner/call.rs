use super::*;
use crate::ast::{
    builtins::Builtin, expression::FuncCall, function::FuncSymbol, symbols::EnumBool,
};

impl EirPlanner<'_> {
    pub(super) fn call(
        &self,
        call: &FuncCall,
        expected: Option<TypeIndex>,
        span: Span,
    ) -> Option<OperandSource> {
        let (callee, receiver, params, result_type) = match call.func {
            EnumBool::True(index) => {
                let symbol = self.symbols.get_interface_regular(index);
                (
                    Callee::Interface(index),
                    symbol.receiver_type,
                    &symbol.params,
                    symbol.ret_type,
                )
            }
            EnumBool::False(index) => {
                let symbol = self.symbols.get_function_regular(index);
                if call.callee.is_none()
                    && let Some(kind) = symbol.builtin()
                {
                    return self.builtin(kind, symbol, &call.args, expected, span);
                }
                (
                    Callee::Function(index),
                    None,
                    &symbol.params,
                    symbol.ret_type,
                )
            }
        };
        let mut types = receiver.into_iter().chain(
            params
                .iter()
                .filter(|(_, name)| name != "...")
                .map(|(ty, _)| *ty),
        );
        let values = call
            .args
            .iter()
            .map(|arg| self.operand(arg, types.next()))
            .collect::<Option<Vec<_>>>()?;
        Some(if let Some(pointer) = &call.callee {
            let Callee::Function(signature) = callee else {
                unreachable!("function pointer signature")
            };
            let pointer = Box::new(self.operand(pointer, None)?.source);
            OperandSource::IndirectCall {
                result_type,
                pointer,
                signature,
                pipeline: call.pipeline,
                values,
                span,
            }
        } else {
            OperandSource::Call {
                result_type,
                callee,
                pipeline: call.pipeline,
                values,
                span,
            }
        })
    }

    fn builtin(
        &self,
        kind: Builtin,
        symbol: &FuncSymbol,
        args: &[Expression],
        expected: Option<TypeIndex>,
        span: Span,
    ) -> Option<OperandSource> {
        if kind == Builtin::Todo {
            let Expression::InitListE(InitialList::String { value }, ..) = &args[0] else {
                unreachable!("checked todo requires a diagnostic literal");
            };
            return Some(OperandSource::Todo {
                message: value.clone(),
                result_type: expected.or(symbol.ret_type),
                span,
            });
        }
        let op = match kind {
            Builtin::CtfePrint | Builtin::CtfePrintln => None,
            Builtin::Alloc | Builtin::ZeroAlloc => Some(Intrinsic::Alloc {
                element_type: self.reference_base(symbol)?,
                zeroed: kind == Builtin::ZeroAlloc,
            }),
            Builtin::Dealloc => Some(Intrinsic::Dealloc {
                resource_type: symbol.params[0].0,
            }),
            Builtin::Cast => Some(Intrinsic::Cast {
                target: symbol.ret_type?,
            }),
            Builtin::Address => Some(Intrinsic::Address {
                pointee: self.reference_base(symbol)?,
            }),
            Builtin::Abort => Some(Intrinsic::Abort),
            Builtin::Panic => Some(Intrinsic::Panic),
            Builtin::StrFirstByte => Some(Intrinsic::StrFirstByte),
            Builtin::StrFromParts => Some(Intrinsic::StrFromParts),
            Builtin::StrLen => Some(Intrinsic::StrLen),
            Builtin::ConstCStr | Builtin::StrAsPtr => Some(Intrinsic::StrPtr),
            _ => return None,
        };
        let values = args
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let bits = match kind {
                    Builtin::Cast => Some(128),
                    Builtin::Alloc | Builtin::ZeroAlloc => Some(64),
                    _ => None,
                };
                if let Some(bits) = bits
                    && let Some(integer) = self.wide_integer(value)
                {
                    return Some(OperandInput {
                        source: OperandSource::WideInt {
                            value: integer,
                            bits,
                            span: value.span(),
                        },
                        target: None,
                        transfer: None,
                    });
                }
                let target = (matches!(kind, Builtin::Address | Builtin::Dealloc)
                    || kind == Builtin::StrFromParts && index == 1)
                    .then(|| symbol.params[index].0);
                self.operand(value, target)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(match op {
            Some(op) => OperandSource::Intrinsic {
                op,
                values,
                span,
                result_type: symbol.ret_type,
            },
            None => OperandSource::Call {
                result_type: symbol.ret_type,
                callee: Callee::Builtin(kind),
                pipeline: false,
                values,
                span,
            },
        })
    }

    fn wide_integer(&self, expression: &Expression) -> Option<i128> {
        let Expression::ConstValueE(value, ..) = expression else {
            return None;
        };
        let integer = value.value.parse::<i128>().ok()?;
        (value.ty.is_integer(self.symbols) && i32::try_from(integer).is_err()).then_some(integer)
    }

    fn reference_base(&self, symbol: &FuncSymbol) -> Option<TypeIndex> {
        let CompileType::Ref(reference) = self.symbols.get_type(symbol.ret_type?).unqualified()
        else {
            return None;
        };
        Some(reference.base)
    }
}
