use chumsky::{input::ValueInput, prelude::*};

use crate::lexer::{TokenPack, token::Token};
use crate::operators::Operator;

use super::{
    Expr, LiteralKind, ParseExtra, Spanned,
    out::{Span, TempCallee},
    split::{keyword, operator, path, spanned_ident, type_parser},
};

enum Postfix {
    ConditionalReturn,
    Call(Vec<Spanned<Expr>>),
    Member(bool, Spanned<String>, Vec<Spanned<super::TypeExpr>>),
    MacroMember(bool, Box<Spanned<Expr>>),
    Index(Spanned<Expr>),
}

fn binary<'tokens, I>(
    token: Token,
    op: Operator,
) -> impl Parser<'tokens, I, Operator, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    operator(token).to(op)
}

fn fold_binary<'tokens, I, P, O>(
    operand: P,
    op: O,
) -> impl Parser<'tokens, I, Spanned<Expr>, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
    P: Parser<'tokens, I, Spanned<Expr>, ParseExtra<'tokens>> + Clone + 'tokens,
    O: Parser<'tokens, I, Operator, ParseExtra<'tokens>> + Clone + 'tokens,
{
    operand
        .clone()
        .foldl_with(op.then(operand).repeated(), |lhs, (op, rhs), extra| {
            let span = extra.span();
            if op.changes_binary_result_type() {
                return (
                    Expr::Binary {
                        operands: vec![lhs, rhs],
                        operators: vec![op],
                    },
                    span,
                );
            }

            let mut operands = Vec::new();
            let mut operators = Vec::new();
            append_same_type_operand(lhs, &mut operands, &mut operators);
            operators.push(op);
            append_same_type_operand(rhs, &mut operands, &mut operators);
            (
                Expr::Binary {
                    operands,
                    operators,
                },
                span,
            )
        })
        .boxed()
}

fn append_same_type_operand(
    expr: Spanned<Expr>,
    operands: &mut Vec<Spanned<Expr>>,
    operators: &mut Vec<Operator>,
) {
    let (expr, span) = expr;
    match expr {
        Expr::Binary {
            operands: nested_operands,
            operators: nested_operators,
        } if nested_operators
            .iter()
            .all(|op| !op.changes_binary_result_type()) =>
        {
            operands.extend(nested_operands);
            operators.extend(nested_operators);
        }
        other => operands.push((other, span)),
    }
}

pub fn expression_parser<'tokens, I>()
-> impl Parser<'tokens, I, Spanned<Expr>, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    expression_with_initializers(true)
}

pub(super) fn iterator_expression_parser<'tokens, I>()
-> impl Parser<'tokens, I, Spanned<Expr>, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    expression_with_initializers(false)
}

fn expression_with_initializers<'tokens, I>(
    allow_initializers: bool,
) -> impl Parser<'tokens, I, Spanned<Expr>, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    recursive(move |expr| {
        let expr = super::stack_check().ignore_then(expr);
        let nested = if allow_initializers {
            expr.clone().boxed()
        } else {
            expression_with_initializers(true).boxed()
        };
        let literal = select! {
            TokenPack::Data { kind, text } => (kind, text),
        }
        .map(|(kind, text)| {
            let kind = match kind {
                Token::IntLiteral => LiteralKind::Integer,
                Token::FloatLiteral => LiteralKind::Float,
                Token::StringLiteral => LiteralKind::String,
                Token::True | Token::False => LiteralKind::Boolean,
                Token::Null => LiteralKind::Null,
                _ => unreachable!("lexer emitted a non-literal as data"),
            };
            Expr::Literal { kind, text }
        })
        .map_with(|expr, extra| (expr, extra.span()));

        let path_expr = path()
            .try_map(|path, span| {
                if path.segments == ["std", "meta", "code_of"] {
                    Err(Rich::custom(
                        span,
                        "std::meta::code_of is only available as a direct inject argument",
                    ))
                } else {
                    Ok(Expr::Path(path))
                }
            })
            .map_with(|expr, extra| (expr, extra.span()));

        // Reuse the statement loop shape, with one yielded expression per element.
        let expansion = keyword(Token::Static)
            .ignore_then(keyword(Token::For))
            .ignore_then(spanned_ident())
            .then_ignore(keyword(Token::In))
            .then(nested.clone())
            .then(
                nested
                    .clone()
                    .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace)),
            )
            .map_with(|((binding, sequence), body), e| {
                use super::out::{TempScope, TempStmt};
                let span = e.span();
                let scope = TempScope {
                    origin: None,
                    statements: vec![(TempStmt::Yield(body), span)],
                };
                (
                    Expr::Control(Box::new(TempStmt::MacroFor {
                        binding,
                        sequence,
                        scope,
                    })),
                    span,
                )
            })
            .boxed();

        let list = expansion
            .or(nested.clone())
            .boxed()
            .separated_by(operator(Token::Comma))
            .allow_trailing()
            .collect::<Vec<_>>();

        let init_list = list
            .clone()
            .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace));

        let parenthesized = nested
            .clone()
            .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
            .map_with(|expr, extra| (Expr::Group(Box::new(expr)), extra.span()));

        let bare_init = init_list
            .clone()
            .map(|values| Expr::Init {
                target: None,
                values,
            })
            .map_with(|expr, extra| (expr, extra.span()));

        let typed_init = type_parser()
            .then(init_list.clone())
            .map(|(target, values)| Expr::Init {
                target: Some(target),
                values,
            })
            .map_with(|expr, extra| (expr, extra.span()));

        let array = list
            .clone()
            .delimited_by(keyword(Token::LeftBracket), keyword(Token::RightBracket))
            .map(Expr::Array)
            .map_with(|expr, extra| (expr, extra.span()));

        let macro_call = path()
            .then_ignore(operator(Token::LogicalNot))
            .then(
                super::split::const_argument()
                    .or(type_parser())
                    .separated_by(operator(Token::Comma))
                    .at_least(1)
                    .collect::<Vec<_>>()
                    .delimited_by(operator(Token::LAngle), operator(Token::RAngle))
                    .or_not(),
            )
            .then(
                list.clone()
                    .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
            )
            .map(|((path, generics), args)| Expr::MacroCall {
                path,
                generics: generics.unwrap_or_default(),
                args,
            })
            .map_with(|expr, extra| (expr, extra.span()));

        let template_args = super::split::const_argument()
            .or(type_parser())
            .or(parenthesized
                .clone()
                .map(|(expr, span)| (super::TypeExpr::ConstArgument(Box::new(expr)), span)))
            .separated_by(operator(Token::Comma))
            .at_least(1)
            .collect::<Vec<_>>()
            .delimited_by(operator(Token::LAngle), operator(Token::RAngle))
            .boxed();
        // A dispatch table's arguments are types, including nested applications.
        let table_call = path()
            .filter(|p| {
                matches!(
                    p.segments.last().map(String::as_str),
                    Some("VTable" | "ResVTable")
                )
            })
            .then(
                type_parser()
                    .separated_by(operator(Token::Comma))
                    .at_least(1)
                    .collect::<Vec<_>>()
                    .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
            )
            // Simple paths use the ordinary call grammar, including user-defined names.
            .filter(|(_, args)| {
                args.iter()
                    .any(|(ty, _)| !matches!(ty, crate::parser::out::TempType::Path(_)))
            })
            .map(|(path, args)| Expr::Call {
                callee: TempCallee::GenericPath { path, args },
                args: vec![],
            })
            .map_with(|expr, extra| (expr, extra.span()))
            .boxed();
        let generic_call = path()
            .then(template_args.clone())
            .map_with(|(path, args), extra| (path, args, extra.span()))
            .then(
                operator(Token::ColonColon)
                    .ignore_then(spanned_ident())
                    .or_not(),
            )
            .then(
                list.clone()
                    .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
            )
            .map(
                |(((path, generic_args, owner_span), member), args)| Expr::Call {
                    callee: if let Some((name, _)) = member {
                        TempCallee::Associated {
                            owner: (
                                super::TypeExpr::Generic {
                                    base: path,
                                    args: generic_args,
                                },
                                owner_span,
                            ),
                            name,
                        }
                    } else {
                        TempCallee::GenericPath {
                            path,
                            args: generic_args,
                        }
                    },
                    args,
                },
            )
            .map_with(|expr, extra| (expr, extra.span()));

        let control = choice((
            keyword(Token::If),
            keyword(Token::Match),
            keyword(Token::Anonymous),
        ))
        .rewind()
        .ignore_then(custom(|input| input.parse(super::stmt::statement_parser())))
        .map(|(stmt, span)| (Expr::Control(Box::new(stmt)), span));
        let anonymous = super::func::anonymous();
        let atom = if allow_initializers {
            choice((
                control.clone(),
                literal,
                macro_call,
                table_call.clone(),
                generic_call,
                typed_init,
                path_expr,
                anonymous.clone(),
                parenthesized,
                bare_init,
                array,
            ))
            .boxed()
        } else {
            choice((
                control.clone(),
                literal,
                macro_call,
                table_call,
                generic_call,
                path_expr,
                anonymous.clone(),
                parenthesized,
            ))
            .boxed()
        }
        .labelled("expression");

        let call = list
            .clone()
            .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
            .map(Postfix::Call);

        let replace_member = super::macros::ident("std")
            .then_ignore(operator(Token::ColonColon))
            .then_ignore(super::macros::ident("meta"))
            .then_ignore(operator(Token::ColonColon))
            .then_ignore(super::macros::ident("replace"))
            .ignore_then(
                nested
                    .clone()
                    .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
                    .map(Box::new),
            );
        let access = choice((
            operator(Token::Dot).to(false),
            operator(Token::Arrow).to(true),
        ));
        let member = access
            .clone()
            .then(replace_member)
            .map(|(access, binding)| Postfix::MacroMember(access, binding))
            .or(access
                .then(spanned_ident())
                .then(
                    template_args
                        .then_ignore(keyword(Token::LParen).rewind())
                        .or_not(),
                )
                .map(|((access, name), args)| {
                    Postfix::Member(access, name, args.unwrap_or_default())
                }));

        let index = nested
            .clone()
            .delimited_by(keyword(Token::LeftBracket), keyword(Token::RightBracket))
            .map(Postfix::Index);

        let postfix = atom.foldl_with(
            choice((
                call,
                member,
                index,
                operator(Token::Question).map(|_| Postfix::ConditionalReturn),
            ))
            .repeated(),
            |base, postfix, extra| {
                let expr = match postfix {
                    Postfix::ConditionalReturn => Expr::Unary {
                        op: Operator::ConditionalReturn,
                        value: Box::new(base),
                    },
                    Postfix::Call(args) => Expr::Call {
                        callee: TempCallee::Expr(Box::new(base)),
                        args,
                    },
                    Postfix::Member(indirect, (name, name_span), generics) => Expr::Member {
                        generics,
                        base: Box::new(base),
                        indirect,
                        name,
                        name_span,
                    },
                    Postfix::MacroMember(indirect, binding) => Expr::MacroMember {
                        base: Box::new(base),
                        indirect,
                        binding,
                    },
                    Postfix::Index(index) => Expr::Binary {
                        operands: vec![base, index],
                        operators: vec![Operator::Index],
                    },
                };
                (expr, extra.span())
            },
        );

        let prefix = choice((
            operator(Token::Minus).to(Operator::Negate),
            operator(Token::LogicalNot).to(Operator::LogicalNot),
            operator(Token::AddressOf)
                .then(keyword(Token::Mut).or_not())
                .map(|(_, mutable)| {
                    if mutable.is_some() {
                        Operator::MutOf
                    } else {
                        Operator::AddressOf
                    }
                }),
            operator(Token::Dereference).to(Operator::Dereference),
        ));

        let unary = prefix
            .repeated()
            .collect::<Vec<_>>()
            .then(postfix)
            .map_with(|(ops, value), extra| {
                let span = extra.span();
                ops.into_iter().rev().fold(value, |value, op| {
                    (
                        Expr::Unary {
                            op,
                            value: Box::new(value),
                        },
                        span,
                    )
                })
            });

        let product_op = choice((
            binary(Token::Multi, Operator::Multiply),
            binary(Token::Div, Operator::Divide),
            binary(Token::Mod, Operator::Remainder),
        ));
        let product = fold_binary(unary, product_op);

        let sum_op = choice((
            binary(Token::Plus, Operator::Add),
            binary(Token::Minus, Operator::Subtract),
        ));
        let sum = fold_binary(product, sum_op);

        let compare_op = choice((
            binary(Token::Equal, Operator::Equal),
            binary(Token::NotEqual, Operator::NotEqual),
            binary(Token::LAngle, Operator::Less),
            binary(Token::LessOrEqual, Operator::LessOrEqual),
            binary(Token::RAngle, Operator::Greater),
            binary(Token::GreaterOrEqual, Operator::GreaterOrEqual),
        ));
        // A comparison has exactly two operands. Parentheses start a new expression.
        let compare = sum
            .clone()
            .then(compare_op.clone().then(sum).or_not())
            .then(compare_op.map_with(|_, extra| extra.span()).or_not())
            .try_map(|((lhs, comparison), extra_op), span| {
                if let Some(at) = extra_op {
                    return Err(Rich::custom(
                        at,
                        "Chained comparisons are not allowed. Combine separate comparisons with &&",
                    ));
                }
                Ok(match comparison {
                    None => lhs,
                    Some((op, rhs)) => (
                        Expr::Binary {
                            operands: vec![lhs, rhs],
                            operators: vec![op],
                        },
                        span,
                    ),
                })
            })
            .boxed();
        let logical_and = fold_binary(compare, binary(Token::LogicalAnd, Operator::LogicalAnd));
        let logical_or = fold_binary(logical_and, binary(Token::LogicalOr, Operator::LogicalOr));

        let pipe_target = path()
            .then(
                list.clone()
                    .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
                    .or_not(),
            )
            .map_with(|target, extra| (target, extra.span()));

        logical_or.foldl_with(
            operator(Token::Pipe).ignore_then(pipe_target).repeated(),
            |input, ((callee, explicit_args), callee_span), extra| {
                let mut args = match input {
                    (
                        Expr::Init {
                            target: None,
                            values,
                        },
                        _,
                    ) => values,
                    input => vec![input],
                };
                args.extend(explicit_args.unwrap_or_default());

                let callee = (Expr::Path(callee), callee_span);
                (
                    Expr::Call {
                        callee: TempCallee::Expr(Box::new(callee)),
                        args,
                    },
                    extra.span(),
                )
            },
        )
    })
    .boxed()
}
