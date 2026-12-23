//! Capability declarations and the arguments supplied by a generic parameter.
//! The host resolves names and interned types in the appropriate lexical scope.
use crate::capability::Summary;
use mlc_core::FileId;
use mlc_syntax::parser::out::{Span, Spanned, TempGeneric, TempGenericParam, TempType};
use std::{collections::HashSet, sync::Arc};

#[derive(Clone, Debug, PartialEq)]
pub struct Declaration<Id> {
    pub syntax: Arc<TempGeneric>,
    pub exported: bool,
    pub variadic: bool,
    pub summary: Option<Arc<Summary<Id>>>,
}

impl<Id> Declaration<Id> {
    /// Includes the subject. A trailing pack may bind zero or more arguments.
    pub fn accepts_arity(&self, arity: usize) -> bool {
        let count = self.syntax.parameters.len();
        count != 0
            && if self.variadic {
                arity >= count - 1
            } else {
                arity == count
            }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum HeaderError {
    Legacy,
    MissingSubject,
    Duplicate(String),
    InvalidParameter,
}

/// Return the pack flag for declarations that can still enter the name table.
/// Recoverable parameter errors are reported in source order.
pub fn validate_header(
    syntax: &TempGeneric,
    is_pack: impl Fn(&TempGenericParam) -> bool,
    mut report: impl FnMut(Span, HeaderError),
) -> Option<bool> {
    if syntax.expression.is_none() {
        report(syntax.name_span, HeaderError::Legacy);
        return None;
    }
    if syntax.parameters.is_empty() {
        report(syntax.name_span, HeaderError::MissingSubject);
        return None;
    }
    let mut names = HashSet::new();
    let variadic = is_pack(syntax.parameters.last().unwrap());
    for (i, p) in syntax.parameters.iter().enumerate() {
        if !names.insert(&p.name) {
            report(p.name_span, HeaderError::Duplicate(p.name.clone()));
        }
        let trailing_pack = i + 1 == syntax.parameters.len() && variadic;
        if p.const_type.is_some()
            || p.specialization.is_some()
            || p.constraint.is_some() && (!trailing_pack || !p.constraint_args.is_empty())
        {
            report(p.name_span, HeaderError::InvalidParameter);
        }
    }
    Some(variadic)
}

pub use mlc_core::generic::Bound;

/// Keep the original argument syntax for Source Summary slot matching.
pub fn bind<Id, Ty: Copy>(
    id: Id,
    parameter: &TempGenericParam,
    void: Ty,
    mut resolve: impl FnMut(&Spanned<TempType>, &mut Vec<Ty>) -> Option<()>,
) -> Option<Bound<Id, Ty>> {
    let mut args = Vec::with_capacity(parameter.constraint_args.len());
    for arg in &parameter.constraint_args {
        let mut ty = &arg.0;
        while let TempType::Associated(_, inner) = ty {
            ty = &inner.0;
        }
        if matches!(ty, TempType::Path(path) if path.segments == ["void"]) {
            args.push(void);
        } else {
            resolve(arg, &mut args)?;
        }
    }
    Some(Bound {
        id,
        args,
        syntax: parameter.constraint_args.clone(),
        receiver_slot: parameter.receiver_slot,
        argument_owner: parameter.argument_owner.map(FileId::from_target),
    })
}

pub fn arguments<Id, Ty: Copy>(
    bound: &Bound<Id, Ty>,
    subject: Ty,
    mut substitute: impl FnMut(Ty) -> Option<Ty>,
) -> Result<Vec<Ty>, String> {
    let mut args = Vec::with_capacity(bound.args.len() + 1);
    args.push(subject);
    for &arg in &bound.args {
        args.push(substitute(arg).ok_or("Cannot resolve capability argument")?);
    }
    Ok(args)
}

/// Only an explicitly permitted match can retry, and only one reference layer.
/// Resolve the pointee lazily so successful and poisoned proofs intern no extra types.
pub fn match_subject<H: ?Sized, Ty, E>(
    host: &mut H,
    mut args: impl AsMut<[Ty]>,
    allow_reference: bool,
    mut prove: impl FnMut(&mut H, &[Ty]) -> Result<(), E>,
    pointee: impl FnOnce(&mut H) -> Option<Ty>,
) -> Result<(), E> {
    let args = args.as_mut();
    let result = prove(host, args);
    if result.is_err()
        && allow_reference
        && let Some(subject) = args.first_mut()
        && let Some(inner) = pointee(host)
    {
        *subject = inner;
        return prove(host, args);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlc_syntax::{
        lexer,
        parser::{self, TempGlobalStmt},
    };

    fn generic(source: &str) -> TempGeneric {
        let lexed = lexer::tokenize(source).unwrap();
        let (module, errors) = parser::parse(&lexed.tokens, source.len());
        assert!(errors.is_empty(), "{errors:?}");
        let TempGlobalStmt::Generic(def) = module.unwrap().remove(0).0 else {
            panic!()
        };
        def
    }

    #[test]
    fn only_the_last_parameter_can_be_a_pack_and_it_may_be_empty() {
        let mut syntax = generic("generic G(T,P:std::meta::Types) = T == T;");
        let is_pack = |p: &TempGenericParam| p.constraint.is_some();
        let variadic = validate_header(&syntax, is_pack, |_, e| panic!("{e:?}")).unwrap();
        let decl = Declaration::<usize> {
            syntax: Arc::new(syntax.clone()),
            exported: false,
            variadic,
            summary: None,
        };
        assert!(!decl.accepts_arity(0));
        assert!(decl.accepts_arity(1));
        assert!(decl.accepts_arity(3));
        syntax.parameters.swap(0, 1);
        syntax.parameters[1].name = syntax.parameters[0].name.clone();
        let mut errors = Vec::new();
        validate_header(&syntax, is_pack, |_, e| errors.push(e));
        assert_eq!(
            errors,
            [
                HeaderError::InvalidParameter,
                HeaderError::Duplicate("P".into())
            ]
        );
    }

    #[test]
    fn fallback_is_lazy_and_substitutes_only_the_subject_once() {
        let mut calls = Vec::new();
        let result = match_subject(
            &mut calls,
            [2, 7],
            true,
            |calls, args| {
                calls.push(args.to_vec());
                Err(args[0])
            },
            |_| Some(1),
        );
        assert_eq!(result, Err(1));
        assert_eq!(calls, [vec![2, 7], vec![1, 7]]);
        assert_eq!(
            match_subject(&mut (), [2], false, |_, _| Err(2), |_| panic!()),
            Err(2)
        );
        assert_eq!(
            match_subject(&mut (), [2], true, |_, _| Ok::<_, ()>(()), |_| panic!()),
            Ok(())
        );
    }
}
