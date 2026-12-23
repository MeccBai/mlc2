use super::*;
use mlc_semantic::ast::types::MacroType;

#[derive(Clone)]
pub(super) enum Pack {
    Args(Option<TempPath>),
    Homogeneous(Spanned<TempType>),
}

impl Pack {
    pub(super) fn parse(params: &[TempParam]) -> Result<Option<Self>, String> {
        let mut pack = None;
        for param in params {
            if pack.is_some() {
                return Err("A macro parameter pack must be last".into());
            }
            let (base, args) = match param.ty.as_ref().map(|t| &t.0) {
                Some(TempType::Path(path)) => (path, &[][..]),
                Some(TempType::Generic { base, args }) => (base, args.as_slice()),
                _ => continue,
            };
            if base.segments == ["std", "meta", "Pack"] {
                let [element] = args else {
                    return Err("std::meta::Pack expects one element type".into());
                };
                if matches!(element.0, TempType::ConstArgument(_)) {
                    return Err("Pack expects a type".into());
                }
                pack = Some(Self::Homogeneous(element.clone()));
            } else if base.segments == ["std", "meta", "Args"] {
                pack = Some(Self::Args(match args {
                    [] => None,
                    [(TempType::Path(req), _)] => Some(req.clone()),
                    _ => return Err("Args expects one named generic requirement".into()),
                }));
            }
        }
        Ok(pack)
    }

    pub(super) fn ty(&self) -> MacroType {
        match self {
            Self::Args(req) => MacroType::Args(req.as_ref().map(|p| p.segments.join("::"))),
            Self::Homogeneous(t) => MacroType::Pack(t.0.dump()),
        }
    }

    pub(super) fn parameter(
        &self,
        index: usize,
        owner: usize,
        span: Span,
        generics: &mut Vec<TempGenericParam>,
    ) -> Spanned<TempType> {
        match self {
            Self::Homogeneous(t) => t.clone(),
            Self::Args(req) => {
                let name = format!("__MacroType{index}");
                generics.push(TempGenericParam {
                    receiver_slot: None,
                    specialization: None,
                    const_type: None,
                    name: name.clone(),
                    name_span: span,
                    constraint: req.clone().map(|path| (path, span)),
                    argument_owner: Some(owner),
                    constraint_args: vec![],
                });
                ty(&name, span)
            }
        }
    }
}

pub(super) fn callee(name: &str, span: Span, types: Vec<Spanned<TempType>>) -> TempCallee {
    if types.is_empty() {
        TempCallee::Expr(Box::new(expr(name, span)))
    } else {
        TempCallee::GenericPath {
            path: path(name),
            args: types,
        }
    }
}
