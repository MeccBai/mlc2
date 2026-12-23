use crate::ast::{TypeIndex, gir};
use crate::parser::Scope;
use std::sync::Arc;

/// Bound once in the declaring module, then shared by all instance workers.
/// Macro boundaries retain their dedicated visibility and precheck handling.
#[derive(Debug, PartialEq)]
pub(crate) enum TemplateBody {
    Gir(gir::Body),
    Macro(Scope),
}

impl TemplateBody {
    #[cfg(test)]
    pub(crate) fn gir(&self) -> Option<&gir::Body> {
        match self {
            Self::Gir(body) => Some(body),
            Self::Macro(_) => None,
        }
    }

    pub(crate) fn bind(scope: &Scope, params: &[(TypeIndex, String)], receiver: bool) -> Arc<Self> {
        let names = receiver
            .then(|| "self".to_owned())
            .into_iter()
            .chain(
                params
                    .iter()
                    .filter(|(_, name)| name != "...")
                    .map(|(_, name)| name.clone()),
            )
            .collect::<Vec<_>>();
        Self::bind_names(scope, &names)
    }

    pub(crate) fn bind_names(scope: &Scope, names: &[String]) -> Arc<Self> {
        Arc::new(match gir::Body::bind(scope, names) {
            Some(body) => Self::Gir(body),
            None => Self::Macro(scope.clone()),
        })
    }
}
