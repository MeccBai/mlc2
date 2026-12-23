use mlc_core::TypeIndex;
use mlc_syntax::parser::Scope;
use std::sync::Arc;

/// Bound once in the declaring module, then shared by all instance workers.
/// Macro boundaries retain their dedicated visibility and precheck handling.
#[derive(Debug, PartialEq)]
pub enum TemplateBody {
    Gsir(mlc_gsir::Body),
    Macro(Scope),
}

impl TemplateBody {
    #[cfg(feature = "test-bodies")]
    pub fn gsir(&self) -> Option<&mlc_gsir::Body> {
        match self {
            Self::Gsir(body) => Some(body),
            Self::Macro(_) => None,
        }
    }

    pub fn bind(scope: &Scope, params: &[(TypeIndex, String)], receiver: bool) -> Arc<Self> {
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

    pub fn bind_names(scope: &Scope, names: &[String]) -> Arc<Self> {
        Arc::new(match mlc_gsir::Body::bind(scope, names) {
            Some(body) => Self::Gsir(body),
            None => Self::Macro(scope.clone()),
        })
    }
}
