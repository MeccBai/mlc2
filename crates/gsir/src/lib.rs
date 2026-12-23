//! Generic bodies bind lexical slots and control flow once. Expressions
//! whose types depend on specialization remain explicit resolution requests.
//! No target-specific symbols or concrete variable IDs live in the program.

use mlc_syntax::parser::{
    Scope,
    out::{Span, Spanned, TempExpr, TempStmt, TempVar},
};
mod bind;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operand {
    Read { slot: usize, span: Span },
    Resolve(Box<Spanned<TempExpr>>),
}

impl Operand {
    pub fn span(&self) -> Span {
        match self {
            Self::Read { span, .. } => *span,
            Self::Resolve(value) => value.1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    Branch,
    Loop,
    Anonymous,
}

/// The declaration carries an unresolved initializer and optional type.
/// Existing scope-aware lowering owns assignments, match, for, env and
/// other operations requiring concrete types or their own local binders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Declare { slot: usize, variable: Box<TempVar> },
    Return(Option<Operand>),
    Evaluate(Operand),
    Lower(Box<TempStmt>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Instruction {
    Emit(Operation),
    Branch {
        condition: Operand,
        yes: Block,
        no: Option<Block>,
    },
    Loop {
        condition: Operand,
        body: Block,
    },
    Scope(Block),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Block(Vec<Spanned<Instruction>>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Body {
    parameters: Vec<String>,
    slots: usize,
    block: Block,
}

/// Interpret both arms in lexical order, without running the user program.
/// A failed operation has already emitted a diagnostic. Independent statements
/// are still visited, but the partial result is never published.
pub trait Target {
    type Condition;
    type Statement;

    fn emit(&mut self, operation: &Operation, span: Span) -> Option<Self::Statement>;
    fn condition(&mut self, value: &Operand) -> Option<Self::Condition>;
    fn enter(&mut self, region: Region);
    fn leave(&mut self);
    fn branch(
        &mut self,
        condition: Self::Condition,
        yes: Vec<Self::Statement>,
        no: Option<Vec<Self::Statement>>,
    ) -> Self::Statement;
    fn while_loop(
        &mut self,
        condition: Self::Condition,
        body: Vec<Self::Statement>,
    ) -> Self::Statement;
    fn anonymous(&mut self, body: Vec<Self::Statement>) -> Self::Statement;
    fn position(&mut self, _span: Span) -> Option<Self::Statement> {
        None
    }
}

impl Body {
    pub fn parameters(&self) -> &[String] {
        &self.parameters
    }

    pub fn slots(&self) -> usize {
        self.slots
    }

    pub fn tail(&self) -> Option<Span> {
        self.block.0.last().map(|(_, span)| *span)
    }

    pub fn interpret<T: Target>(&self, target: &mut T) -> Option<Vec<T::Statement>> {
        self.block.interpret(target)
    }
}

impl Block {
    fn nested<T: Target>(&self, target: &mut T, region: Region) -> Option<Vec<T::Statement>> {
        target.enter(region);
        let body = self.interpret(target);
        target.leave();
        body
    }

    fn interpret<T: Target>(&self, target: &mut T) -> Option<Vec<T::Statement>> {
        let mut statements = Vec::with_capacity(self.0.len());
        let mut failed = false;
        for (instruction, span) in &self.0 {
            if let Some(position) = target.position(*span) {
                statements.push(position);
            }
            match instruction.interpret(target, *span) {
                Some(stmt) => statements.push(stmt),
                None => failed = true,
            }
        }
        (!failed).then_some(statements)
    }
}

impl Instruction {
    fn interpret<T: Target>(&self, target: &mut T, span: Span) -> Option<T::Statement> {
        match self {
            Self::Emit(op) => target.emit(op, span),
            Self::Branch { condition, yes, no } => {
                let test = target.condition(condition)?;
                let yes = yes.nested(target, Region::Branch)?;
                let no = match no {
                    Some(block) => Some(block.nested(target, Region::Branch)?),
                    None => None,
                };
                Some(target.branch(test, yes, no))
            }
            Self::Loop { condition, body } => {
                let test = target.condition(condition)?;
                let body = body.nested(target, Region::Loop)?;
                Some(target.while_loop(test, body))
            }
            Self::Scope(block) => {
                let body = block.nested(target, Region::Anonymous)?;
                Some(target.anonymous(body))
            }
        }
    }
}

pub mod capability;
pub mod constraints;
pub mod evaluate;
pub mod flow;
pub mod interface;
pub mod predicate;
pub mod proof;
pub mod scopes;
pub mod solver;
pub mod specialize;
pub mod verify;
