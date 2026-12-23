use mlc_elir::{InfixStep, infix_steps};
use mlc_syntax::{operators::Operator, parser::out::Span};

/// Choose native or overloaded operations at each reduction, including mixed chains.
pub fn infix<V, E>(
    operands: Vec<(V, Span)>,
    operators: &[Operator],
    apply: &mut dyn FnMut((V, Span), &Operator, (V, Span), Span) -> Result<V, E>,
) -> Result<V, E> {
    let mut pending = Vec::new();
    let mut operands = operands.into_iter();
    for step in infix_steps(operators) {
        match step {
            InfixStep::Operand(_) => pending.push(operands.next().unwrap()),
            InfixStep::BeforeRight(_) => (),
            InfixStep::Apply(op) => {
                let right: (V, Span) = pending.pop().unwrap();
                let left = pending.pop().unwrap();
                let span = (left.1.start..right.1.end).into();
                let value = apply(left, op, right, span)?;
                pending.push((value, span));
            }
        }
    }
    Ok(pending.pop().unwrap().0)
}

use crate::Access;

/// Queries needed to choose Deref or DerefMut without evaluating the receiver.
pub trait Receiver<T> {
    fn field(&self, ty: T, name: &str) -> Option<T>;
    fn element(&self, ty: T) -> Option<T>;
    fn call_mut(&self, ty: T) -> bool;
    fn method_mut(&mut self, ty: T, name: &str) -> bool;
}

pub fn writes<T: Copy>(mut ty: T, mut access: Access<'_>, receiver: &mut dyn Receiver<T>) -> bool {
    loop {
        match access {
            Access::Call => return receiver.call_mut(ty),
            Access::Method(name) => {
                return match receiver.field(ty, name) {
                    Some(field) => receiver.call_mut(field),
                    None => receiver.method_mut(ty, name),
                };
            }
            Access::Field(name, next) => {
                let Some(field) = receiver.field(ty, name) else {
                    return false;
                };
                ty = field;
                access = *next;
            }
            Access::Element(next) => {
                let Some(element) = receiver.element(ty) else {
                    return false;
                };
                ty = element;
                access = *next;
            }
            Access::Read => return false,
            Access::Write => return true,
        }
    }
}
