use crate::ast::{TypeIndex, gir};
use crate::parser::Scope;
use std::sync::Arc;

/// Bound once in the declaring module, then shared by all instance workers.
/// Syntax remains available for bodies and argument shapes not yet covered by GIR.
#[derive(Debug, PartialEq)]
pub(crate) struct TemplateBody {
    pub(super) syntax: Scope,
    pub(crate) gir: Option<gir::Body>,
}

impl TemplateBody {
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
        Arc::new(Self {
            syntax: scope.clone(),
            gir: gir::Body::bind(scope, &names),
        })
    }
}
