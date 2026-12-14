use mlc_core::ast::{
    TypeIndex,
    builtins::Builtin,
    linear::{Callee, ExprInst, ExprResult, Init, Intrinsic},
    types::{CompileType, base_type::DataType},
};

use crate::{
    EvalError, Value,
    context::{Execution, Frame, Operand},
    numeric::{parse_integer, truth},
};

impl Execution<'_, '_> {
    pub(crate) fn instruction(
        &mut self,
        frame: &mut Frame,
        instruction: &ExprInst,
    ) -> Result<Option<usize>, EvalError> {
        use ExprInst::*;
        let (dst, value) = match instruction {
            Intrinsic {
                dst,
                op,
                args,
                result_type,
                ..
            } => {
                let args = self.arguments(frame, args)?;
                (
                    *dst,
                    Operand::Value(self.intrinsic(*op, args, *result_type)?),
                )
            }
            Todo { message, .. } => return Err(EvalError::Aborted(message.clone())),
            IndexBase {
                dst,
                source,
                through_ref,
            } => (
                *dst,
                Operand::Place(self.place(frame, source, *through_ref)?),
            ),
            IndexAddress {
                dst,
                pointer,
                index,
                ..
            } => {
                let index = self.index(frame, index)?;
                let place = frame.temporary(*pointer)?.place()?.project(index);
                self.at(&place)?;
                (dst.id, Operand::Place(place))
            }
            MemberAddress {
                dst,
                base,
                through_ref,
                field,
                ..
            } => {
                let place = self.place(frame, base, *through_ref)?.project(*field);
                self.at(&place)?;
                (dst.id, Operand::Place(place))
            }
            DerefAddress { dst, source, .. } => {
                let place = self.value(frame, source)?.reference()?;
                self.at(&place)?;
                (dst.id, Operand::Place(place))
            }
            Prepare {
                dst,
                source,
                target,
            } => {
                let value = self.value(frame, source)?;
                let value = match target {
                    Some(ty) => self.interpreter.cast(value, *ty)?,
                    None => value,
                };
                (*dst, Operand::Value(value))
            }
            Read { dst, source } | Copy { dst, source } => {
                (*dst, Operand::Value(self.value(frame, source)?))
            }
            Binary {
                dst,
                left,
                op,
                right,
            } => {
                let left = self.value(frame, left)?;
                let right = self.value(frame, right)?;
                (
                    *dst,
                    Operand::Value(self.interpreter.binary(op, left, right)?),
                )
            }
            CheckNonZero { divisor, .. } => {
                let value = self.value(frame, divisor)?;
                if self.interpreter.is_zero(value)? {
                    return Err(EvalError::Undefined("division by zero"));
                }
                return Ok(None);
            }
            Unary { dst, op, input, .. } => {
                let input = self.value(frame, input)?;
                (
                    dst.id,
                    Operand::Value(self.interpreter.unary(op, input, dst.ty)?),
                )
            }
            EnumPayload { dst, source } => {
                let scalar = self.value(frame, source)?.scalar_value()?;
                (dst.id, Operand::Value(Value::scalar(dst.ty, scalar.value)))
            }
            RefOf { dst, place, .. } | MutRefOf { dst, place, .. } | SubRef { dst, place, .. } => (
                dst.id,
                Operand::Value(Value::Reference(self.place(frame, place, false)?)),
            ),
            RefCopy { dst, source, .. } => (dst.id, Operand::Value(self.value(frame, source)?)),
            Move { dst, source, .. } => {
                let moved = match frame.operand(source)? {
                    Operand::Value(value) => value,
                    Operand::Place(place) => std::mem::replace(self.at(&place)?, Value::Moved),
                };
                if matches!(moved, Value::Moved) {
                    return Err(EvalError::Undefined("move of an already moved value"));
                }
                (dst.id, Operand::Value(moved))
            }
            Call {
                dst,
                callee,
                args,
                result_type,
                ..
            } => {
                let args = self.arguments(frame, args)?;
                let value = match callee {
                    Callee::Builtin(kind) => self.builtin(*kind, args, *result_type)?,
                    _ => self.call(callee, args)?.unwrap_or(Value::Void),
                };
                (*dst, Operand::Value(value))
            }
            FunctionAddress { .. } => return Err(EvalError::Unsupported("function address")),
            Initialize {
                dst,
                init: Init::String { value, .. },
                ..
            } => (*dst, Operand::Value(Value::String(value.clone()))),
            Initialize {
                dst,
                init: Init::Aggregate { owner, structure },
                values,
                ..
            } => {
                let values = self.arguments(frame, values)?;
                let value = self.aggregate(*owner, *structure, values)?;
                (*dst, Operand::Place(self.allocate(value)?))
            }
            InitializeUnion {
                dst, tag, payload, ..
            } => {
                let payload = Box::new(self.value(frame, payload)?);
                let value = Value::Variant { tag: *tag, payload };
                (*dst, Operand::Place(self.allocate(value)?))
            }
            ShortCircuit {
                condition,
                when,
                target,
            } => {
                let value = self.value(frame, condition)?.scalar_value()?;
                return Ok((truth(&value)? == *when).then_some(*target));
            }
        };
        frame.set(dst, value)?;
        Ok(None)
    }

    fn arguments(&mut self, frame: &Frame, args: &[ExprResult]) -> Result<Vec<Value>, EvalError> {
        args.iter().map(|arg| self.value(frame, arg)).collect()
    }

    fn index(&mut self, frame: &Frame, index: &ExprResult) -> Result<usize, EvalError> {
        let value = self.value(frame, index)?.scalar_value()?;
        usize::try_from(parse_integer(&value)?)
            .map_err(|_| EvalError::Undefined("index out of range"))
    }

    fn aggregate(
        &mut self,
        ty: TypeIndex,
        structure: bool,
        mut values: Vec<Value>,
    ) -> Result<Value, EvalError> {
        if ty.has_res(self.interpreter.symbols) {
            return Err(EvalError::Unsupported(
                "owned type requires destructor execution",
            ));
        }
        match self.interpreter.symbols.get_type(ty).unqualified() {
            CompileType::List(list) if !structure && values.len() <= list.length => {
                for _ in values.len()..list.length {
                    values.push(self.zero(list.element_type)?);
                }
            }
            CompileType::Unit(unit)
                if structure && unit.variant.is_none() && values.len() == unit.members.len() => {}
            _ => {
                return Err(EvalError::Invalid(
                    "aggregate initializer has the wrong shape",
                ));
            }
        }
        Ok(Value::Aggregate {
            ty,
            structure,
            values,
        })
    }

    fn builtin(
        &mut self,
        builtin: Builtin,
        args: Vec<Value>,
        ty: Option<TypeIndex>,
    ) -> Result<Value, EvalError> {
        use Builtin::*;
        if let Some(op) = builtin.bit_operator() {
            return match args.as_slice() {
                [input] => self
                    .interpreter
                    .unary(&op, input.clone(), required_type(ty)?),
                [left, right] => self.interpreter.binary(&op, left.clone(), right.clone()),
                _ => Err(EvalError::Invalid("incorrect builtin argument count")),
            };
        }
        let op = match builtin {
            Abort => Intrinsic::Abort,
            Panic => Intrinsic::Panic,
            StrLen => Intrinsic::StrLen,
            StrFirstByte => Intrinsic::StrFirstByte,
            StrAsPtr | ConstCStr => Intrinsic::StrPtr,
            StrFromParts => Intrinsic::StrFromParts,
            StrEq => Intrinsic::StrEq,
            StrAt => Intrinsic::StrAt,
            StrView => Intrinsic::StrView,
            Cast => Intrinsic::Cast {
                target: required_type(ty)?,
            },
            _ => return Err(EvalError::Unsupported("builtin operation")),
        };
        self.intrinsic(op, args, ty)
    }

    fn intrinsic(
        &self,
        op: Intrinsic,
        args: Vec<Value>,
        ty: Option<TypeIndex>,
    ) -> Result<Value, EvalError> {
        use Intrinsic::*;
        let mut args = args.into_iter();
        match op {
            Atomic { .. } | ThreadStart | ThreadWait | ThreadCancelled => {
                Err(EvalError::Invalid("concurrency requires runtime execution"))
            }
            Abort => Err(EvalError::Aborted("abort".into())),
            Panic => {
                let message = match args.next() {
                    Some(Value::String(message)) => message,
                    _ => "panic".into(),
                };
                Err(EvalError::Aborted(message))
            }
            Cast { target } => self
                .interpreter
                .cast(required_argument(args.next())?, target),
            StrLen | StrFirstByte | StrPtr => {
                let Value::String(value) = required_argument(args.next())? else {
                    return Err(EvalError::Invalid("expected str"));
                };
                match op {
                    StrLen => {
                        let ty = ty
                            .unwrap_or_else(|| self.interpreter.base(DataType::Integer, 64, false));
                        Ok(Value::scalar(ty, value.len().to_string()))
                    }
                    StrFirstByte => {
                        let byte = value.as_bytes().first().copied().unwrap_or_default();
                        Ok(Value::scalar(required_type(ty)?, byte.to_string()))
                    }
                    StrPtr => Ok(Value::StringPointer(value)),
                    _ => unreachable!(),
                }
            }
            StrEq | StrAt | StrView => {
                let Value::String(text) = required_argument(args.next())? else {
                    return Err(EvalError::Invalid("expected str"));
                };
                if matches!(op, StrEq) {
                    let Value::String(other) = required_argument(args.next())? else {
                        return Err(EvalError::Invalid("expected str"));
                    };
                    return Ok(Value::scalar(
                        required_type(ty)?,
                        (text == other).to_string(),
                    ));
                }
                let mut index = || {
                    let value = required_argument(args.next())?.scalar_value()?;
                    usize::try_from(parse_integer(&value)?)
                        .map_err(|_| EvalError::Undefined("string index is out of range"))
                };
                let start = index()?;
                if matches!(op, StrAt) {
                    let byte = text
                        .as_bytes()
                        .get(start)
                        .ok_or(EvalError::Undefined("string index is out of range"))?;
                    return Ok(Value::scalar(required_type(ty)?, byte.to_string()));
                }
                let length = index()?;
                let view = start
                    .checked_add(length)
                    .and_then(|end| text.get(start..end))
                    .ok_or(EvalError::Undefined(
                        "string view is outside valid UTF-8 boundaries",
                    ))?;
                Ok(Value::String(view.into()))
            }
            StrFromParts => {
                let Value::StringPointer(mut bytes) = required_argument(args.next())? else {
                    return Err(EvalError::Unsupported(
                        "str::from_parts pointer is not a string literal",
                    ));
                };
                let length = required_argument(args.next())?.scalar_value()?;
                let length = usize::try_from(parse_integer(&length)?)
                    .map_err(|_| EvalError::Undefined("string length is out of range"))?;
                if length > bytes.len() || !bytes.is_char_boundary(length) {
                    return Err(EvalError::Undefined("string view is outside valid UTF-8"));
                }
                bytes.truncate(length);
                Ok(Value::String(bytes))
            }
            Alloc { .. } | Dealloc { .. } | Address { .. } => {
                Err(EvalError::Unsupported("allocation or raw address builtin"))
            }
        }
    }
}

fn required_argument(value: Option<Value>) -> Result<Value, EvalError> {
    value.ok_or(EvalError::Invalid("missing builtin argument"))
}

fn required_type(ty: Option<TypeIndex>) -> Result<TypeIndex, EvalError> {
    ty.ok_or(EvalError::Invalid("missing builtin result type"))
}
