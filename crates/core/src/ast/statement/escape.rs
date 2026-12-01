use super::Statement;
use crate::ast::{
    TypeIndex,
    config::Config,
    expression::{Access, CompAtom, Expression, FuncCall, InitialList, UnaryExpr},
    symbols::{EnumBool, Resolution},
    types::CompileType,
};
use crate::diagnostic::error::{CompileError, IllegalUseError};

pub(super) fn check(
    body: &[Statement],
    result: Option<TypeIndex>,
    params: &[(TypeIndex, String)],
    receiver: Option<TypeIndex>,
    config: &mut Config,
    symbols: &dyn Resolution,
) {
    let borrowed = |ty: TypeIndex| {
        !ty.is_empty()
            && matches!(symbols.get_type(ty).unqualified(), CompileType::Ref(r) if !r.ownership)
    };
    if !result.is_some_and(borrowed)
        || params.iter().any(|(ty, _)| borrowed(*ty))
        || receiver.is_some_and(borrowed)
    {
        return;
    }
    let mut return_span = None;
    let mut has_source = false;
    statements(body, &mut |expr, returned| {
        if returned && return_span.is_none() {
            return_span = Some(expr.span());
        }
        has_source |= expression(expr, symbols, &borrowed);
    });
    if !has_source && let Some(span) = return_span {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::ReferenceReturnWithoutSource),
            span,
        );
    }
}

fn statements(body: &[Statement], visit: &mut impl FnMut(&Expression, bool)) {
    for stmt in body {
        match stmt {
            Statement::VariableDecl(v) => visit(&v.init_val, false),
            Statement::Assignment(a) => {
                visit(&a.variable, false);
                visit(&a.value, false);
            }
            Statement::Expression(e) => visit(e, false),
            Statement::FuncCall(c) => {
                visit(&Expression::FuncCallE(c.clone(), (0..0).into()), false)
            }
            Statement::ReturnBlock(r) => {
                if let Some(e) = &r.value {
                    visit(e, true);
                }
            }
            Statement::IfBlock(b) => {
                visit(&b.condition, false);
                statements(&b.then_branch, visit);
                if let Some(body) = &b.else_branch {
                    statements(body, visit);
                }
            }
            Statement::WhileBlock(b) => {
                visit(&b.condition, false);
                statements(&b.stmts, visit);
            }
            Statement::ForBlock(b) => {
                if let Some(init) = &b.init {
                    statements(std::slice::from_ref(init.as_ref()), visit);
                }
                visit(&b.condition, false);
                if let Some(step) = &b.execution {
                    statements(std::slice::from_ref(step.as_ref()), visit);
                }
                statements(&b.stmts, visit);
            }
            Statement::MatchBlock(b) => {
                visit(&b.value, false);
                for (_, body) in &b.branches {
                    statements(body, visit);
                }
            }
            Statement::VariantMatch(b) => {
                visit(&b.value, false);
                for (_, _, body) in &b.branches {
                    statements(body, visit);
                }
                if let Some(body) = &b.default {
                    statements(body, visit);
                }
            }
            Statement::AnonymousBlock(b) => statements(&b.statements, visit),
            _ => {}
        }
    }
}

fn expression(
    expr: &Expression,
    symbols: &dyn Resolution,
    borrowed: &impl Fn(TypeIndex) -> bool,
) -> bool {
    match expr {
        Expression::FuncCallE(call, ..) => callable(call, symbols, borrowed),
        Expression::UnaryExprE(expr, ..) => unary(expr, symbols, borrowed),
        Expression::CompositeE(c, ..) => c.members.iter().any(|a| atom(a, symbols, borrowed)),
        Expression::InitListE(
            InitialList::Array { values, .. } | InitialList::List { values, .. },
            ..,
        ) => values.iter().any(|v| expression(v, symbols, borrowed)),
        _ => false,
    }
}

fn atom(atom: &CompAtom, symbols: &dyn Resolution, borrowed: &impl Fn(TypeIndex) -> bool) -> bool {
    match atom {
        CompAtom::FuncCallA(call, ..) => callable(call, symbols, borrowed),
        CompAtom::UnaryExprA(expr, ..) => unary(expr, symbols, borrowed),
        CompAtom::CompositeA(c, ..) => c.members.iter().any(|a| self::atom(a, symbols, borrowed)),
        _ => false,
    }
}

fn unary(
    expr: &UnaryExpr,
    symbols: &dyn Resolution,
    borrowed: &impl Fn(TypeIndex) -> bool,
) -> bool {
    match expr {
        UnaryExpr::Operator { value, .. }
        | UnaryExpr::Access(Access::Member { base: value, .. }) => atom(value, symbols, borrowed),
        UnaryExpr::Access(Access::Index { base, index }) => {
            expression(base, symbols, borrowed) || expression(index, symbols, borrowed)
        }
        _ => false,
    }
}

fn callable(
    call: &FuncCall,
    symbols: &dyn Resolution,
    borrowed: &impl Fn(TypeIndex) -> bool,
) -> bool {
    let result = match call.func {
        EnumBool::False(index) => symbols.get_function_regular(index).ret_type,
        EnumBool::True(index) => symbols.get_interface_regular(index).ret_type,
    };
    result.is_some_and(borrowed)
        || call
            .callee
            .as_deref()
            .is_some_and(|e| expression(e, symbols, borrowed))
        || call.args.iter().any(|e| expression(e, symbols, borrowed))
}
