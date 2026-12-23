//! Generic bodies bind once to formal parameter slots. Interpretation builds
//! both control-flow arms for a concrete signature, without executing the
//! user's program or retaining target-specific type and variable identifiers.

use mlc_syntax::parser::{
    Scope,
    out::{Span, Spanned, TempExpr, TempStmt},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Read {
    slot: usize,
    span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Instruction {
    Return(Read),
    Branch {
        condition: Read,
        yes: Block,
        no: Option<Block>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Block(Vec<Spanned<Instruction>>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Body {
    names: Vec<String>,
    block: Block,
}

impl Body {
    pub fn bind(scope: &Scope, names: &[String]) -> Option<Self> {
        Some(Self {
            block: Block::bind(scope, names)?,
            names: names.to_vec(),
        })
    }
}

impl Block {
    /// Selection is all-or-nothing. Do not register reads, publish diagnostics
    /// or mutate the instance while deciding whether a template is supported.
    fn bind(scope: &Scope, parameters: &[String]) -> Option<Self> {
        if scope.origin.is_some() {
            return None;
        }
        let read = |(value, span): &Spanned<TempExpr>| {
            let TempExpr::Path(path) = value else {
                return None;
            };
            let [name] = &path.segments[..] else {
                return None;
            };
            Some(Read {
                slot: parameters.iter().position(|p| p == name)?,
                span: *span,
            })
        };
        let mut instructions = Vec::new();
        for (stmt, span) in &scope.statements {
            let op = match stmt {
                TempStmt::Return(Some(value)) => Instruction::Return(read(value)?),
                TempStmt::If {
                    condition,
                    then_scope,
                    else_scope,
                } => Instruction::Branch {
                    condition: read(condition)?,
                    yes: Self::bind(then_scope, parameters)?,
                    no: match else_scope {
                        Some(scope) => Some(Self::bind(scope, parameters)?),
                        None => None,
                    },
                },
                _ => return None,
            };
            instructions.push((op, *span));
        }
        Some(Self(instructions))
    }
}

/// The caller supplies type resolution, conversions and structured operations.
/// Errors are already diagnosed by the target. Each independent statement is
/// still visited. A failed interpretation must never be retried as syntax.
pub trait Target {
    type Value;
    type Condition;
    type Statement;

    fn read(&mut self, slot: usize, span: Span) -> Self::Value;
    fn transfer(&mut self, value: Self::Value, span: Span) -> Option<Self::Statement>;
    fn condition(&mut self, value: Self::Value, span: Span) -> Option<Self::Condition>;
    fn branch(
        &mut self,
        condition: Self::Condition,
        yes: Vec<Self::Statement>,
        no: Option<Vec<Self::Statement>>,
    ) -> Self::Statement;
    fn position(&mut self, _span: Span) -> Option<Self::Statement> {
        None
    }
}

impl Body {
    /// A pack expansion can change the calling convention. The client must
    /// verify the slot names against the specialized parameter list first.
    pub fn parameters(&self) -> &[String] {
        &self.names
    }

    pub fn tail(&self) -> Option<Span> {
        self.block.0.last().map(|(_, span)| *span)
    }

    pub fn interpret<T: Target>(&self, target: &mut T) -> Option<Vec<T::Statement>> {
        self.block.interpret(target)
    }
}

impl Block {
    fn interpret<T: Target>(&self, target: &mut T) -> Option<Vec<T::Statement>> {
        let mut statements = Vec::with_capacity(self.0.len());
        let mut failed = false;
        for (instruction, span) in &self.0 {
            if let Some(position) = target.position(*span) {
                statements.push(position);
            }
            match instruction.interpret(target) {
                Some(stmt) => statements.push(stmt),
                None => failed = true,
            }
        }
        (!failed).then_some(statements)
    }
}

impl Instruction {
    fn interpret<T: Target>(&self, target: &mut T) -> Option<T::Statement> {
        match self {
            Self::Return(read) => {
                let input = target.read(read.slot, read.span);
                target.transfer(input, read.span)
            }
            Self::Branch { condition, yes, no } => {
                let input = target.read(condition.slot, condition.span);
                let test = target.condition(input, condition.span)?;
                let yes = yes.interpret(target)?;
                let no = match no {
                    Some(block) => Some(block.interpret(target)?),
                    None => None,
                };
                Some(target.branch(test, yes, no))
            }
        }
    }
}
