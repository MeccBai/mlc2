use mlc_semantic::ast::ops::*;
use std::collections::HashMap;

use mlc_semantic::ast::{
    TypeIndex,
    linear::{Callee, ConstantData, Expr, ExprResult, LinearBody, Stmt, TempId},
    types::{CompileType, UnionType},
};
use mlc_syntax::operators::Operator;

use crate::{CALL_LIMIT, EvalError, Interpreter, Place, STEP_LIMIT, Value, numeric};

pub(crate) struct Execution<'i, 'm> {
    pub(crate) interpreter: &'i Interpreter<'m>,
    storage: Vec<Option<Value>>,
    steps: usize,
    depth: usize,
}

pub(crate) struct Frame {
    variables: HashMap<String, Place>,
    temporaries: Vec<Option<Operand>>,
}

#[derive(Clone)]
pub(crate) enum Operand {
    Value(Value),
    Place(Place),
}

enum Flow {
    Next,
    Return(Option<Value>),
    Break,
    Continue,
}

impl Frame {
    fn new(body: &LinearBody) -> Self {
        Self {
            variables: HashMap::new(),
            temporaries: vec![None; body.temp_count()],
        }
    }

    pub(crate) fn set(&mut self, id: TempId, operand: Operand) -> Result<(), EvalError> {
        *self
            .temporaries
            .get_mut(id.0)
            .ok_or(EvalError::Invalid("temporary index"))? = Some(operand);
        Ok(())
    }

    pub(crate) fn temporary(&self, id: TempId) -> Result<Operand, EvalError> {
        self.temporaries
            .get(id.0)
            .and_then(Option::as_ref)
            .cloned()
            .ok_or(EvalError::Invalid("uninitialized temporary"))
    }

    pub(crate) fn operand(&self, expression: &ExprResult) -> Result<Operand, EvalError> {
        Ok(match expression {
            ExprResult::Value(id) | ExprResult::Place(id) => return self.temporary(*id),
            ExprResult::TypedValue(ident) | ExprResult::TypedPlace(ident) => {
                return self.temporary(ident.id);
            }
            ExprResult::Variable { id, .. } => {
                Operand::Place(self.variables.get(&id.name).cloned().ok_or(
                    EvalError::Unsupported("runtime local in constant expression"),
                )?)
            }
            ExprResult::Global { .. } => return Err(EvalError::Unsupported("runtime global")),
            ExprResult::Const { literal, .. } => Operand::Value(Value::Scalar(literal.clone())),
            ExprResult::ConstantData { value, .. } => Operand::Value(value.clone().into()),
            ExprResult::WideInt { value, .. } => Operand::Value(Value::Wide(*value)),
        })
    }
}

impl Operand {
    pub(crate) fn place(self) -> Result<Place, EvalError> {
        match self {
            Self::Place(place) => Ok(place),
            Self::Value(_) => Err(EvalError::Invalid("expected a place")),
        }
    }
}

impl<'i, 'm> Execution<'i, 'm> {
    pub(crate) fn new(interpreter: &'i Interpreter<'m>) -> Self {
        Self {
            interpreter,
            storage: Vec::new(),
            steps: STEP_LIMIT,
            depth: 0,
        }
    }

    pub(crate) fn step(&mut self) -> Result<(), EvalError> {
        self.steps = self.steps.checked_sub(1).ok_or(EvalError::BudgetExceeded)?;
        Ok(())
    }

    pub(crate) fn allocate(&mut self, value: Value) -> Result<Place, EvalError> {
        self.step()?;
        let slot = self.storage.len();
        self.storage.push(Some(value));
        Ok(Place {
            slot,
            path: Vec::new(),
        })
    }

    pub(crate) fn at(&mut self, place: &Place) -> Result<&mut Value, EvalError> {
        let mut value = self
            .storage
            .get_mut(place.slot)
            .and_then(Option::as_mut)
            .ok_or(EvalError::Undefined("reference outlived its target"))?;
        for index in &place.path {
            value = match value {
                Value::Aggregate { values, .. } => values
                    .get_mut(*index)
                    .ok_or(EvalError::Undefined("index out of range"))?,
                Value::Variant { payload, .. } if *index == 0 => payload,
                _ => {
                    return Err(EvalError::Undefined(
                        "access to a moved or non-aggregate place",
                    ));
                }
            };
        }
        Ok(value)
    }

    pub(crate) fn read(&mut self, operand: Operand) -> Result<Value, EvalError> {
        let value = match operand {
            Operand::Value(value) => value,
            Operand::Place(place) => self.at(&place)?.clone(),
        };
        if matches!(value, Value::Moved) {
            return Err(EvalError::Undefined("read of a moved value"));
        }
        Ok(value)
    }

    pub(crate) fn value(&mut self, frame: &Frame, result: &ExprResult) -> Result<Value, EvalError> {
        self.read(frame.operand(result)?)
    }

    pub(crate) fn place(
        &mut self,
        frame: &Frame,
        result: &ExprResult,
        through_ref: bool,
    ) -> Result<Place, EvalError> {
        let operand = frame.operand(result)?;
        if through_ref {
            self.read(operand)?.reference()
        } else {
            match operand {
                Operand::Place(place) => Ok(place),
                Operand::Value(value) => self.allocate(value),
            }
        }
    }

    pub(crate) fn execute(
        &mut self,
        callee: &Callee,
        arguments: &[ConstantData],
    ) -> Result<Option<Value>, EvalError> {
        let callable = self.interpreter.function(callee)?;
        let params = callable
            .receiver
            .into_iter()
            .chain(callable.params.iter().map(|(ty, _)| *ty));
        if arguments.len() != callable.params.len() + usize::from(callable.receiver.is_some()) {
            return Err(EvalError::Invalid("incorrect argument count"));
        }
        let args = params
            .zip(arguments)
            .map(|(ty, value)| self.constant_input(ty, value))
            .collect::<Result<_, _>>()?;
        self.call(callee, args)
    }

    fn constant_input(&mut self, ty: TypeIndex, value: &ConstantData) -> Result<Value, EvalError> {
        use mlc_elir::ConstantData::*;
        self.step()?;
        if ty.has_res(self.interpreter.symbols) {
            return Err(EvalError::Unsupported(
                "owned type requires destructor execution",
            ));
        }
        let types = self.interpreter.symbols;
        let expected = types.get_type(ty).unqualified(types);
        let matches_type = |actual: TypeIndex| {
            !actual.is_empty()
                && types.file(actual.file_id()).is_some_and(|file| {
                    file.types.contains(actual)
                        && types.get_type(actual).unqualified(types) == expected
                })
        };
        Ok(match (expected, value) {
            (CompileType::Base(_) | CompileType::Enum(_), Scalar(input))
                if matches_type(input.ty) =>
            {
                self.interpreter.validate_scalar(input)?;
                Value::scalar(ty, input.value.clone())
            }
            (CompileType::Ref(_), Scalar(input)) if input.ty.is_empty() => {
                Value::Scalar(input.clone())
            }
            (CompileType::Ref(reference), StringPointer(text))
                if reference.level == 1
                    && !reference.mut_base
                    && matches!(types.get_type(reference.base).unqualified(types), CompileType::Base(base) if base.bits() == 8 && base.data_type() == mlc_semantic::ast::types::base_type::DataType::Integer) =>
            {
                Value::StringPointer(text.clone())
            }
            (CompileType::Str, String(value)) => Value::String(value.clone()),
            (CompileType::List(list), Array { ty: actual, values })
                if matches_type(*actual) && values.len() <= list.length =>
            {
                let mut elements = values
                    .iter()
                    .map(|value| self.constant_input(list.element_type, value))
                    .collect::<Result<Vec<_>, _>>()?;
                for _ in values.len()..list.length {
                    elements.push(self.zero(list.element_type)?);
                }
                Value::Aggregate {
                    ty,
                    structure: false,
                    values: elements,
                }
            }
            (CompileType::Unit(unit), Unit { ty: actual, values })
                if matches_type(*actual)
                    && unit.variant.is_none()
                    && values.len() == unit.members.len() =>
            {
                let values = unit
                    .members
                    .iter()
                    .zip(values)
                    .map(|(member, value)| self.constant_input(member.member_type, value))
                    .collect::<Result<_, _>>()?;
                Value::Aggregate {
                    ty,
                    structure: true,
                    values,
                }
            }
            _ => return Err(EvalError::Invalid("constant argument has the wrong type")),
        })
    }
    pub(crate) fn call(
        &mut self,
        callee: &Callee,
        args: Vec<Value>,
    ) -> Result<Option<Value>, EvalError> {
        self.step()?;
        if self.depth >= CALL_LIMIT {
            return Err(EvalError::BudgetExceeded);
        }
        let callable = self.interpreter.function(callee)?;
        if args.len() != callable.params.len() + usize::from(callable.receiver.is_some()) {
            return Err(EvalError::Invalid("incorrect argument count"));
        }
        let checkpoint = self.storage.len();
        let outcome = self.run(callable, args);
        // The arena preserves indices across calls but releases every completed frame's cells.
        self.storage[checkpoint..].fill(None);
        outcome
    }

    fn run(
        &mut self,
        callable: crate::CallFrame<'_>,
        args: Vec<Value>,
    ) -> Result<Option<Value>, EvalError> {
        let mut frame = Frame::new(callable.elir);
        let receiver = callable.receiver.into_iter().map(|ty| (ty, "self"));
        let params = callable
            .params
            .iter()
            .map(|(ty, name)| (*ty, name.as_str()));
        for ((ty, name), value) in receiver.chain(params).zip(args) {
            let value = self.interpreter.cast(value, ty)?;
            frame
                .variables
                .insert(name.to_owned(), self.allocate(value)?);
        }
        self.depth += 1;
        let outcome = self.statements(callable.elir, &mut frame, callable.elir.statements());
        self.depth -= 1;
        match (outcome?, callable.returns) {
            (Flow::Return(Some(value)), Some(ty)) => Ok(Some(self.interpreter.cast(value, ty)?)),
            (Flow::Return(None) | Flow::Next, None) => Ok(None),
            _ => Err(EvalError::Invalid(
                "function did not return a matching value",
            )),
        }
    }

    pub(crate) fn fold(&mut self, body: &LinearBody, expression: Expr) -> Result<Value, EvalError> {
        self.expression_value(body, &mut Frame::new(body), expression)
    }

    fn expression(
        &mut self,
        body: &LinearBody,
        frame: &mut Frame,
        expression: Expr,
    ) -> Result<Operand, EvalError> {
        self.step()?;
        frame.temporaries[body.temp_range(expression)].fill(None);
        let range = body.range(expression);
        let mut position = range.start;
        while position < range.end {
            self.step()?;
            let instruction = &body.instruction_stream()[position];
            if let Some(target) = self.instruction(frame, instruction)? {
                if target <= position || target > range.end {
                    return Err(EvalError::Invalid("short circuit leaves expression range"));
                }
                position = target;
            } else {
                position += 1;
            }
        }
        frame.operand(body.result(expression))
    }

    fn expression_value(
        &mut self,
        body: &LinearBody,
        frame: &mut Frame,
        expression: Expr,
    ) -> Result<Value, EvalError> {
        let operand = self.expression(body, frame, expression)?;
        self.read(operand)
    }

    fn condition(
        &mut self,
        body: &LinearBody,
        frame: &mut Frame,
        expr: Expr,
    ) -> Result<bool, EvalError> {
        numeric::truth(&self.expression_value(body, frame, expr)?.scalar_value()?)
    }

    fn statements(
        &mut self,
        body: &LinearBody,
        frame: &mut Frame,
        statements: &[Stmt],
    ) -> Result<Flow, EvalError> {
        for statement in statements {
            let flow = self.statement(body, frame, statement)?;
            if !matches!(flow, Flow::Next) {
                return Ok(flow);
            }
        }
        Ok(Flow::Next)
    }

    fn statement(
        &mut self,
        body: &LinearBody,
        frame: &mut Frame,
        statement: &Stmt,
    ) -> Result<Flow, EvalError> {
        self.step()?;
        match statement {
            Stmt::SourcePosition(_) => {}
            Stmt::Initialize {
                binding,
                initializer,
            }
            | Stmt::Declare {
                binding,
                initializer,
            } => {
                let value = self.expression_value(body, frame, *initializer)?;
                let value = self.interpreter.cast(value, binding.ty)?;
                let place = self.allocate(value)?;
                frame.variables.insert(binding.name.clone(), place);
            }
            Stmt::Assign {
                left,
                right,
                target_type,
            } => {
                let place = self.expression(body, frame, *left)?.place()?;
                let value = self.expression_value(body, frame, *right)?;
                *self.at(&place)? = self.interpreter.cast(value, *target_type)?;
            }
            Stmt::Evaluate(expr) => {
                self.expression(body, frame, *expr)?;
            }
            Stmt::Return(expr) => {
                return Ok(Flow::Return(
                    expr.map(|expr| self.expression_value(body, frame, expr))
                        .transpose()?,
                ));
            }
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let branch = if self.condition(body, frame, *condition)? {
                    then_branch
                } else {
                    else_branch.as_deref().unwrap_or_default()
                };
                return self.statements(body, frame, branch);
            }
            Stmt::While {
                condition,
                body: loop_body,
            } => {
                return self.run_loop(body, frame, *condition, loop_body, None);
            }
            Stmt::For {
                init,
                condition,
                execution,
                body: loop_body,
            } => {
                if let Some(init) = init {
                    let flow = self.statement(body, frame, init)?;
                    if !matches!(flow, Flow::Next) {
                        return Ok(flow);
                    }
                }
                return self.run_loop(body, frame, *condition, loop_body, execution.as_deref());
            }
            Stmt::Match { value, branches } => {
                let value = self.expression_value(body, frame, *value)?;
                let mut default = None;
                for (test, statements) in branches {
                    if let Some(test) = test {
                        let test = self.expression_value(body, frame, *test)?;
                        if self.equal(value.clone(), test)? {
                            return self.statements(body, frame, statements);
                        }
                    } else {
                        default = Some(statements);
                    }
                }
                if let Some(default) = default {
                    return self.statements(body, frame, default);
                }
            }
            Stmt::VariantMatch {
                value,
                branches,
                default,
                ..
            } => {
                let (tag, payload) = match self.expression_value(body, frame, *value)? {
                    Value::Variant { tag, payload } => (tag, *payload),
                    Value::Reference(owner) => {
                        let Value::Variant { tag, .. } = self.at(&owner)? else {
                            return Err(EvalError::Invalid("expected a variant"));
                        };
                        (*tag, Value::Reference(owner.project(0)))
                    }
                    _ => return Err(EvalError::Invalid("expected a variant")),
                };
                for (index, binding, statements) in branches {
                    if UnionType::tag_for_index(*index) == tag {
                        frame
                            .variables
                            .insert(binding.name.clone(), self.allocate(payload)?);
                        return self.statements(body, frame, statements);
                    }
                }
                return match default {
                    Some(default) => self.statements(body, frame, default),
                    None => Err(EvalError::Undefined("invalid union tag")),
                };
            }
            Stmt::ValueBlock {
                body: statements, ..
            }
            | Stmt::Block(statements) => return self.statements(body, frame, statements),
            Stmt::Break => return Ok(Flow::Break),
            Stmt::Continue => return Ok(Flow::Continue),
        }
        Ok(Flow::Next)
    }

    fn run_loop(
        &mut self,
        body: &LinearBody,
        frame: &mut Frame,
        condition: Expr,
        statements: &[Stmt],
        increment: Option<&Stmt>,
    ) -> Result<Flow, EvalError> {
        while self.condition(body, frame, condition)? {
            match self.statements(body, frame, statements)? {
                Flow::Next | Flow::Continue => {}
                Flow::Break => break,
                flow @ Flow::Return(_) => return Ok(flow),
            }
            if let Some(increment) = increment {
                let flow = self.statement(body, frame, increment)?;
                if !matches!(flow, Flow::Next) {
                    return Ok(flow);
                }
            }
        }
        Ok(Flow::Next)
    }

    fn equal(&self, left: Value, right: Value) -> Result<bool, EvalError> {
        numeric::truth(
            &self
                .interpreter
                .binary(&Operator::Equal, left, right)?
                .scalar_value()?,
        )
    }

    pub(crate) fn zero(&mut self, ty: TypeIndex) -> Result<Value, EvalError> {
        self.step()?;
        Ok(
            match self
                .interpreter
                .symbols
                .get_type(ty)
                .unqualified(self.interpreter.symbols)
            {
                CompileType::Base(base) => Value::scalar(
                    ty,
                    if base.data_type() == mlc_semantic::ast::types::base_type::DataType::Boolean {
                        "false".into()
                    } else {
                        "0".into()
                    },
                ),
                CompileType::Enum(_) => Value::scalar(ty, "0".into()),
                CompileType::Str => Value::String(String::new()),
                CompileType::Ref(_) => {
                    Value::Scalar(mlc_semantic::ast::operand::ConstValue::null())
                }
                CompileType::List(list) => {
                    let values = (0..list.length)
                        .map(|_| self.zero(list.element_type))
                        .collect::<Result<_, _>>()?;
                    Value::Aggregate {
                        ty,
                        structure: false,
                        values,
                    }
                }
                CompileType::Unit(unit) if unit.variant.is_some() => Value::Variant {
                    tag: 0,
                    payload: Box::new(Value::Void),
                },
                CompileType::Unit(unit) => {
                    let values = unit
                        .members
                        .iter()
                        .map(|member| self.zero(member.member_type))
                        .collect::<Result<_, _>>()?;
                    Value::Aggregate {
                        ty,
                        structure: true,
                        values,
                    }
                }
                _ => return Err(EvalError::Unsupported("zero initialization for this type")),
            },
        )
    }
}
