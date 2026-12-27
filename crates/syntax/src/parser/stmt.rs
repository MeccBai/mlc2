use chumsky::{input::ValueInput, prelude::*};

use crate::language::ValueType;
use crate::lexer::{TokenPack, token::Token};

use super::{
    MatchPattern, ParseExtra, Scope, Spanned, Statement,
    expr::{expression_parser, iterator_expression_parser},
    out::{Span, TempEnvBinding, TempForBinding, TempVar, TempVariantBinding},
    split::{ident, keyword, operator, spanned_ident, type_parser},
};

// A semicolon after a standalone control expression discards its result.
// Keep it outside the atom parser, where it belongs to the enclosing statement.
fn in_scope<'tokens, I>(
    statement: impl Parser<'tokens, I, Spanned<Statement>, ParseExtra<'tokens>> + Clone + 'tokens,
) -> impl Parser<'tokens, I, Spanned<Statement>, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    statement
        .then(keyword(Token::Semicolon).or_not())
        .try_map(|((stmt, at), end), span| {
            if end.is_none() {
                return Ok((stmt, at));
            }
            if !matches!(
                stmt,
                Statement::If { .. }
                    | Statement::Match { .. }
                    | Statement::VariantMatch { .. }
                    | Statement::Anonymous(_)
            ) {
                return Err(Rich::custom(span, "Unexpected semicolon"));
            }
            Ok((
                Statement::Expression((super::Expr::Control(Box::new(stmt)), at)),
                span,
            ))
        })
        .boxed()
}

pub fn statement_parser<'tokens, I>()
-> impl Parser<'tokens, I, Spanned<Statement>, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    recursive(|statement| {
        let statement = in_scope(super::stack_check().ignore_then(statement));
        let expression = expression_parser();
        let semicolon = keyword(Token::Semicolon);

        let scope = statement
            .clone()
            .repeated()
            .collect::<Vec<_>>()
            .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace))
            .map(|statements| Scope {
                origin: None,
                statements,
            });

        let declared_type = operator(Token::Colon).ignore_then(type_parser()).or_not();
        let initializer = operator(Token::Assign).ignore_then(expression.clone());

        let variable = choice((
            keyword(Token::Variable).to(ValueType::Flex),
            keyword(Token::Value).to(ValueType::Final),
            keyword(Token::Constant).to(ValueType::Constant),
        ))
        .then(spanned_ident())
        .then(declared_type)
        .then(initializer)
        .then_ignore(semicolon.clone())
        .map(|(((value_type, (name, name_span)), ty), initializer)| {
            Statement::Variable(TempVar {
                attributes: Vec::new(),
                exported: false,
                value_type,
                name,
                name_span,
                ty,
                initializer,
            })
        });

        let return_ = keyword(Token::Return)
            .ignore_then(expression.clone().or_not())
            .then_ignore(semicolon.clone())
            .map(Statement::Return);

        let break_ = keyword(Token::Break)
            .then_ignore(semicolon.clone())
            .to(Statement::Break);
        let continue_ = keyword(Token::Continue)
            .then_ignore(semicolon.clone())
            .to(Statement::Continue);

        // Preserve the inner expression span for parenthesized conditions.
        let condition = iterator_expression_parser().map(|expr| match expr {
            (super::Expr::Group(inner), _) => *inner,
            other => other,
        });
        let tail = expression
            .clone()
            .map_with(|value, e| (Statement::Tail(value), e.span()));
        let value_scope = statement
            .clone()
            .repeated()
            .collect::<Vec<_>>()
            .then(tail.clone().or_not())
            .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace))
            .map(|(mut statements, last)| {
                statements.extend(last);
                Scope {
                    origin: None,
                    statements,
                }
            });
        let arm = value_scope.clone().or(tail.map(|v| Scope {
            origin: None,
            statements: vec![v],
        }));

        let if_ = recursive(|if_statement| {
            let if_statement = super::stack_check().ignore_then(if_statement);
            let else_scope = value_scope.clone().or(if_statement.map(|statement| Scope {
                origin: None,
                statements: vec![statement],
            }));

            let pattern = keyword(Token::Variable)
                .to(TempVariantBinding::Var)
                .or(keyword(Token::Value).to(TempVariantBinding::Val))
                .then(spanned_ident())
                .then_ignore(operator(Token::Colon))
                .then(type_parser())
                .then_ignore(operator(Token::Assign));
            keyword(Token::If)
                .ignore_then(pattern.or_not())
                .then(condition.clone())
                .then(value_scope.clone())
                .then(keyword(Token::Else).ignore_then(else_scope).or_not())
                .map_with(|(((pattern, condition), then_scope), else_scope), extra| {
                    let statement = match pattern {
                        Some(((kind, binding), ty)) => Statement::VariantMatch {
                            kind,
                            binding,
                            value: condition,
                            branches: vec![
                                (Some(ty), then_scope),
                                (
                                    None,
                                    else_scope.unwrap_or_else(|| Scope {
                                        origin: None,
                                        statements: Vec::new(),
                                    }),
                                ),
                            ],
                        },
                        None => Statement::If {
                            condition,
                            then_scope,
                            else_scope,
                        },
                    };
                    (statement, extra.span())
                })
        })
        .map(|(statement, _)| statement);

        let while_ = keyword(Token::While)
            .ignore_then(condition.clone())
            .then(scope.clone())
            .map(|(condition, scope)| Statement::While { condition, scope });

        let match_pattern = keyword(Token::Default)
            .to(MatchPattern::Default)
            .or(expression.clone().map(MatchPattern::Expression));
        let match_branch = match_pattern
            .then_ignore(keyword(Token::FatArrow))
            .then(arm.clone());
        let match_branches = match_branch
            .clone()
            .separated_by(operator(Token::Comma))
            .allow_trailing()
            .collect::<Vec<_>>()
            .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace));
        let match_ = keyword(Token::Match)
            .ignore_then(condition.clone())
            .then(match_branches.clone())
            .map(|(value, branches)| Statement::Match { value, branches });

        let variant_match = keyword(Token::Match)
            .ignore_then(
                spanned_ident()
                    .then_ignore(operator(Token::Assign))
                    .then(expression.clone())
                    .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
                    .or(spanned_ident()
                        .then_ignore(operator(Token::Assign))
                        .then(condition)),
            )
            .then(
                keyword(Token::Default)
                    .to(None)
                    .or(type_parser().map(Some))
                    .then_ignore(keyword(Token::FatArrow))
                    .then(arm)
                    .then_ignore(operator(Token::Comma).or_not())
                    .repeated()
                    .collect::<Vec<_>>()
                    .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace)),
            )
            .map(|((binding, value), branches)| Statement::VariantMatch {
                kind: TempVariantBinding::Match,
                binding,
                value,
                branches,
            });

        let static_if = keyword(Token::Static)
            .ignore_then(keyword(Token::If))
            .ignore_then(super::expr::iterator_expression_parser())
            .then(scope.clone())
            .then(keyword(Token::Else).ignore_then(scope.clone()).or_not())
            .map(
                |((condition, then_scope), else_scope)| Statement::StaticIf {
                    condition,
                    then_scope,
                    else_scope,
                },
            );
        let static_match = keyword(Token::Static)
            .ignore_then(keyword(Token::Match))
            .ignore_then(
                expression
                    .clone()
                    .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
            )
            .then(
                match_branch
                    .then_ignore(operator(Token::Comma).or_not())
                    .repeated()
                    .collect::<Vec<_>>()
                    .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace)),
            )
            .map(|(value, branches)| Statement::StaticMatch { value, branches });

        let macro_for = keyword(Token::Static)
            .ignore_then(keyword(Token::For))
            .ignore_then(spanned_ident())
            .then_ignore(keyword(Token::In))
            .then(expression.clone())
            .then(scope.clone())
            .map(|((binding, sequence), scope)| Statement::MacroFor {
                binding,
                sequence,
                scope,
            });

        let for_binding = operator(Token::Dereference)
            .ignore_then(keyword(Token::Mut).or_not())
            .map(|mutable| {
                if mutable.is_some() {
                    TempForBinding::MutRef
                } else {
                    TempForBinding::Ref
                }
            })
            .or_not()
            .then(spanned_ident());
        let for_ = keyword(Token::For)
            .ignore_then(for_binding)
            .then_ignore(keyword(Token::In))
            .then(iterator_expression_parser())
            .then(scope.clone())
            .map(|(((mode, binding), iterator), scope)| Statement::For {
                binding,
                mode: mode.unwrap_or(TempForBinding::Value),
                iterator,
                scope,
            });

        let assignment_operator = choice((
            operator(Token::Assign).to(None),
            operator(Token::AddAssign).to(Some(crate::operators::Operator::Add)),
            operator(Token::SubAssign).to(Some(crate::operators::Operator::Subtract)),
            operator(Token::MulAssign).to(Some(crate::operators::Operator::Multiply)),
            operator(Token::DivAssign).to(Some(crate::operators::Operator::Divide)),
            operator(Token::RemAssign).to(Some(crate::operators::Operator::Remainder)),
        ));
        let assignment = expression
            .clone()
            .then(assignment_operator)
            .then(expression.clone())
            .then_ignore(semicolon.clone())
            .map(|((target, op), value)| match op {
                Some(op) => Statement::CompoundAssignment { target, op, value },
                None => Statement::Assignment { target, value },
            });

        let bindings = spanned_ident()
            .then_ignore(operator(Token::Assign))
            .then(expression.clone())
            .map(|((name, name_span), value)| TempEnvBinding {
                name,
                name_span,
                value,
            })
            .separated_by(operator(Token::Comma))
            .at_least(1)
            .allow_trailing()
            .collect::<Vec<_>>()
            .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
            .try_map(|bindings, _| {
                let mut seen = std::collections::HashSet::new();
                if let Some(binding) = bindings.iter().find(|binding| !seen.insert(&binding.name)) {
                    return Err(Rich::custom(binding.name_span, "Duplicate env binding"));
                }
                Ok(bindings)
            });
        let expression_statement = expression.then_ignore(semicolon).map(Statement::Expression);
        let anonymous = keyword(Token::Anonymous)
            .ignore_then(keyword(Token::Environment).ignore_then(bindings).or_not())
            .then(value_scope)
            .map(|(bindings, scope)| match bindings {
                Some(bindings) => Statement::Environment { bindings, scope },
                None => Statement::Anonymous(scope),
            });

        choice((
            variable,
            return_,
            break_,
            continue_,
            if_,
            while_,
            static_if,
            static_match,
            macro_for,
            for_,
            variant_match,
            match_,
            anonymous,
            choice((
                keyword(Token::If),
                keyword(Token::Match),
                keyword(Token::Anonymous),
            ))
            .not()
            .rewind()
            .ignore_then(assignment.or(expression_statement)),
        ))
        .map_with(|statement, extra| (statement, extra.span()))
        .labelled("statement")
    })
    .boxed()
}

pub fn scope_parser<'tokens, I>() -> impl Parser<'tokens, I, Scope, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    in_scope(statement_parser())
        .repeated()
        .collect::<Vec<_>>()
        .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace))
        .map(|statements| Scope {
            origin: None,
            statements,
        })
        .labelled("scope")
        .boxed()
}
