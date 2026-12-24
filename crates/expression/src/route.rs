//! Call selection in language precedence order. The host only answers symbol queries.
use crate::{Callee, Input, Kind, Node, call::Target};
use mlc_builtin::{BuiltinDefinition, numeric_constant};
use mlc_core::DataType;
use mlc_syntax::parser::out::{Span, Spanned, TempPath, TempType};
type Types = Vec<Spanned<TempType>>;

pub trait Lookup<F, I, T> {
    fn matches_owner(&self, ty: T, owner: &[String]) -> bool;
    fn symbol(&self, path: &TempPath) -> Symbol<F, I>;
}

pub enum Symbol<F, I> {
    Function(F, bool, Option<mlc_builtin::Builtin>),
    Missing,
    Variable,
    Method(I, bool),
    Other,
}
pub enum Route<'a, F, I, T> {
    Associated(Spanned<TempType>, String),
    Member(Input<'a>, String, Span, bool, Types, Span),
    Number(DataType, usize, bool, String),
    Address(Types),
    Indirect(bool),
    Builtin(Option<F>, &'static BuiltinDefinition, Types),
    InferredOwner(T, String),
    Method(I, bool, Option<Types>, bool),
    Function(Target<F>, Callee<'a>),
    Value(Input<'a>, Types, bool),
    InvalidGenerics,
    Unsupported,
    Unresolved(Option<TempPath>),
}

pub fn select<'a, F: Copy, I: Copy, T: Copy>(
    lookup: &dyn Lookup<F, I, T>,
    callee: Callee<'a>,
    expected: Option<T>,
    span: Span,
) -> Route<'a, F, I, T> {
    use Route::*;
    let callee = match callee {
        Callee::Associated { owner, name } => return Associated(owner, name),
        Callee::Expr(inner) if inner.0.is_member() => {
            let (expr, at) = *inner;
            let Kind::Member {
                base,
                name,
                name_span,
                indirect,
                generics,
            } = expr.into_kind()
            else {
                unreachable!()
            };
            return Member(*base, name, name_span, indirect, generics, at);
        }
        other => other,
    };
    let path = match &callee {
        Callee::Expr(expr) => expr
            .0
            .path()
            .map(|path| (path, None, expr.1.start > span.start)),
        Callee::GenericPath { path, args } => Some((path, Some(args), false)),
        _ => None,
    };
    if let Some((path, explicit, pipeline)) = path {
        if let Some((kind, bits, signed, value)) = numeric_constant(&path.segments) {
            return if explicit.is_some() {
                InvalidGenerics
            } else {
                Number(kind, bits, signed, value)
            };
        }
        if path.segments == ["function_get"] {
            return Address(explicit.cloned().unwrap_or_default());
        }
        if path.segments == ["function_call"] {
            return if explicit.is_some() {
                InvalidGenerics
            } else {
                Indirect(pipeline)
            };
        }
        let symbol = lookup.symbol(path);
        let resolved = match symbol {
            Symbol::Function(index, _, Some(kind)) => Some((index, kind)),
            _ => None,
        };
        if let Some(def) = mlc_builtin::call_definition(
            &path.segments,
            explicit.is_none() && matches!(symbol, Symbol::Variable),
            resolved.map(|(_, kind)| kind),
        ) {
            return Builtin(
                resolved.map(|(index, _)| index),
                def,
                explicit.cloned().unwrap_or_default(),
            );
        }
        if explicit.is_none()
            && let Some(ty) = expected
            && let Some((name, owner)) = path.segments.split_last()
            && !owner.is_empty()
            && matches!(symbol, Symbol::Missing | Symbol::Method(_, true))
            && lookup.matches_owner(ty, owner)
        {
            return InferredOwner(ty, name.clone());
        }
        if let Symbol::Method(index, generic) = symbol
            && (generic || explicit.is_none())
        {
            return Method(index, generic, explicit.cloned(), pipeline);
        }
        if !matches!(symbol, Symbol::Variable) {
            return match crate::call::target(&callee, |_| ordinary(symbol)) {
                Some(target) => Function(target, callee),
                None => Unresolved(Some(path.clone())),
            };
        }
    } else if let Some(target) = crate::call::target(&callee, |p| ordinary(lookup.symbol(p))) {
        return Function(target, callee);
    }
    let (expr, types) = match callee {
        Callee::Expr(expr) => (*expr, vec![]),
        Callee::GenericPath { path, args } => ((Node::from_kind(Kind::Path(path)), span), args),
        _ => return Unsupported,
    };
    let pipeline = expr.1.start > span.start;
    Value(expr, types, pipeline)
}
fn ordinary<F, I>(symbol: Symbol<F, I>) -> Option<(F, bool)> {
    if let Symbol::Function(id, generic, None) = symbol {
        Some((id, generic))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    struct Scope(Cell<usize>);
    impl Lookup<u32, u32, u32> for Scope {
        fn matches_owner(&self, ty: u32, owner: &[String]) -> bool {
            ty == 7 && owner == ["Vec"]
        }
        fn symbol(&self, path: &TempPath) -> Symbol<u32, u32> {
            self.0.set(self.0.get() + 1);
            match path.segments.last().unwrap().as_str() {
                "new" => Symbol::Method(4, true),
                "cast" => Symbol::Variable,
                _ => Symbol::Function(2, false, None),
            }
        }
    }
    fn path(name: &str) -> Callee<'static> {
        Callee::Expr(Box::new((
            Node::from_kind(Kind::Path(TempPath {
                segments: name.split("::").map(str::to_owned).collect(),
            })),
            (4..8).into(),
        )))
    }
    #[test]
    fn syntax_and_bound_calls_query_scope_once_and_keep_pipeline_order() {
        use mlc_syntax::parser::out::{TempCallee, TempExpr};
        let run = TempPath {
            segments: vec!["run".into()],
        };
        let at: Span = (4..8).into();
        let expr = TempExpr::Call {
            callee: TempCallee::Expr(Box::new((TempExpr::Path(run.clone()), at))),
            args: vec![],
        };
        let bound = mlc_gsir::Expr::Call {
            callee: mlc_gsir::Callee::Named((run, at)),
            args: vec![],
        };
        let context = crate::input::Bound::new(&[], None, |_, _, _, _, _, _| unreachable!());
        for node in [Node::Syntax(expr), Node::Bound(&bound, context)] {
            let Kind::Call { callee, .. } = node.into_kind() else {
                panic!()
            };
            let scope = Scope(Cell::new(0));
            let span: Span = (0..10).into();
            let Route::Function(target, callee) = select(&scope, callee, None, span) else {
                panic!()
            };
            assert_eq!(target, Target::Direct(2));
            assert_eq!(scope.0.get(), 1);
            assert!(
                crate::call::plan(target, callee, span, |_| unreachable!())
                    .unwrap()
                    .pipeline
            );
        }
    }
    #[test]
    fn variable_shadows_builtin_and_keeps_pipeline_order() {
        let scope = Scope(Cell::new(0));
        assert!(matches!(
            select(&scope, path("cast"), None, (0..10).into()),
            Route::Value(_, _, true)
        ));
    }
    #[test]
    fn inferred_owner_must_match_the_visible_template() {
        let scope = Scope(Cell::new(0));
        assert!(matches!(
            select(&scope, path("Vec::new"), Some(7), (4..10).into()),
            Route::InferredOwner(7, _)
        ));
        assert!(matches!(
            select(&scope, path("Vec::new"), Some(8), (4..10).into()),
            Route::Method(4, true, None, false)
        ));
    }
}
