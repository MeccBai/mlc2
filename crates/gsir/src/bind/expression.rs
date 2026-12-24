use super::*;
use mlc_syntax::parser::out::{TempCallee, TempExpr};

impl<'a> Binder<'a> {
    fn operands(&mut self, values: &'a [Spanned<TempExpr>]) -> Option<Vec<Operand>> {
        values.iter().map(|v| self.operand(v)).collect()
    }

    fn callee(&mut self, callee: &'a TempCallee) -> Option<Callee> {
        Some(match callee {
            TempCallee::Expr(value) => match self.operand(value)? {
                (Expr::Path(path), span) => Callee::Named((path, span)),
                value => Callee::Expr(Box::new(value)),
            },
            TempCallee::Associated { owner, name } => Callee::Associated {
                owner: owner.clone(),
                name: name.clone(),
            },
            TempCallee::GenericPath { path, args } => Callee::GenericPath {
                path: path.clone(),
                args: args.clone(),
            },
            TempCallee::PartialPath { path, args } => Callee::PartialPath {
                path: path.clone(),
                args: args.clone(),
            },
        })
    }

    pub(super) fn operand(&mut self, (expr, span): &'a Spanned<TempExpr>) -> Option<Operand> {
        let value = match expr {
            TempExpr::Path(path) => {
                if let [name] = path.segments.as_slice()
                    && let Some(&(_, slot)) = self.visible.iter().rev().find(|(n, _)| *n == name)
                {
                    Expr::Read(slot)
                } else {
                    Expr::Path(path.clone())
                }
            }
            TempExpr::Control(stmt) => match stmt.as_ref() {
                // In an expression list, a static for expands only after specialization.
                TempStmt::MacroFor {
                    binding,
                    sequence,
                    scope,
                } => {
                    let sequence = Box::new(self.operand(sequence)?);
                    let slot = self.slot(&binding.0);
                    Expr::Spread {
                        slot,
                        binding: binding.clone(),
                        sequence,
                        body: self.bound_block(scope, &binding.0, slot)?,
                    }
                }
                stmt => {
                    let mut i = self.instruction(stmt)?;
                    i.mark_value();
                    Expr::Control(Box::new(i))
                }
            },
            TempExpr::Literal { kind, text } => Expr::Literal {
                kind: *kind,
                text: text.clone(),
            },
            TempExpr::Group(value) => Expr::Group(Box::new(self.operand(value)?)),
            TempExpr::Unary { op, value } => Expr::Unary {
                op: op.clone(),
                value: Box::new(self.operand(value)?),
            },
            TempExpr::Binary {
                operands,
                operators,
            } => Expr::Binary {
                operands: self.operands(operands)?,
                operators: operators.clone(),
            },
            TempExpr::Call { callee, args } => Expr::Call {
                callee: self.callee(callee)?,
                args: self.operands(args)?,
            },
            TempExpr::Member {
                generics,
                base,
                indirect,
                name,
                name_span,
            } => Expr::Member {
                generics: generics.clone(),
                base: Box::new(self.operand(base)?),
                indirect: *indirect,
                name: name.clone(),
                name_span: *name_span,
            },
            TempExpr::Init { target, values } => Expr::Init {
                target: target.clone(),
                values: self.operands(values)?,
            },
            TempExpr::Array(values) => Expr::Array(self.operands(values)?),
            TempExpr::MacroCall {
                generics,
                path,
                args,
            } => Expr::MacroCall {
                generics: generics.clone(),
                path: path.clone(),
                args: self.operands(args)?,
            },
            TempExpr::MacroMember {
                base,
                indirect,
                binding,
            } => Expr::MacroMember {
                base: Box::new(self.operand(base)?),
                indirect: *indirect,
                binding: Box::new(self.operand(binding)?),
            },
            TempExpr::MacroLiteral {
                target,
                literal,
                check_only,
            } => Expr::MacroLiteral {
                target: target.clone(),
                literal: Box::new(self.operand(literal)?),
                check_only: *check_only,
            },
            TempExpr::MacroRequire {
                value,
                requirement,
                allow_reference,
            } => Expr::MacroRequire {
                value: Box::new(self.operand(value)?),
                requirement: requirement.clone(),
                allow_reference: *allow_reference,
            },
            TempExpr::MacroAutoCall {
                value,
                method,
                argument_owner,
            } => Expr::MacroAutoCall {
                value: Box::new(self.operand(value)?),
                method: method.clone(),
                argument_owner: *argument_owner,
            },
            TempExpr::MacroContain { left, right } => Expr::MacroContain {
                left: left.clone(),
                right: right.clone(),
            },
        };
        Some((value, *span))
    }
}
