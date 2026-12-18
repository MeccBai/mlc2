use super::*;
use crate::ast::{
    self,
    config::Config,
    symbols,
    symbols::{Resolution, StatementContext, SupperScopeType},
    types::{self, CompileType, resolve_type},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Spanned, TempExpr, TempScope, TempType};

impl Statement {
    pub(super) fn create_variant_match(
        config: &mut Config,
        binding: Spanned<String>,
        value: Spanned<TempExpr>,
        branches: Vec<(Option<Spanned<TempType>>, TempScope)>,
        symbols: &mut dyn Resolution,
        context: Option<&StatementContext>,
    ) -> Self {
        let span = value.1;
        let value = match crate::ast::linear::build::resolve(config, value, symbols, context) {
            Ok(value) => value,
            Err(error) => return Self::LoweringError(error),
        };
        let ty = value.ty;
        if ty.is_empty() {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::CannotInferType),
                span,
            );
            return Self::Poison;
        }
        let CompileType::Ref(reference) = symbols.get_type(ty).unqualified(symbols) else {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                    reason: "Union match requires a reference to a union".into(),
                }),
                span,
            );
            return Self::Poison;
        };
        if reference.level != 1 || reference.ownership {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                    reason: "Union match requires a non-owning, single-level reference to a union"
                        .into(),
                }),
                span,
            );
            return Self::Poison;
        }
        let owner = reference.base;
        let mutable = reference.mut_base;
        let Some((unit, variant)) = (match symbols.get_type(owner).unqualified(symbols) {
            CompileType::Unit(unit) => unit.variant.as_ref().map(|variant| (unit, variant)),
            _ => None,
        }) else {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                    reason: "Borrowed type match requires a union".into(),
                }),
                span,
            );
            return Self::Poison;
        };
        let declaring_file = unit
            .application
            .as_ref()
            .map(|app| app.template.file_id())
            .or_else(|| symbols.declaration_file(&unit.name))
            .unwrap_or_else(|| owner.file_id());
        if declaring_file != config.file_id()
            && let Some(name) = variant.candidates.iter().find_map(|candidate| {
                types::visibility::private_type(*candidate, symbols, Some(config.file_id()))
            })
        {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                    reason: format!("Cannot match a union with non-exported variant type `{name}` outside its module"),
                }),
                span,
            );
            return Self::Poison;
        }
        let variant = variant.clone();
        let mut parsed = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut default = None;
        for (candidate, scope) in branches {
            let mut child = context.cloned().unwrap_or_else(|| {
                StatementContext::new(symbols::EnumBool::False(ast::FuncIndex::empty()))
            });
            child.push_scope(SupperScopeType::Match);
            let Some(candidate) = candidate else {
                if default.is_some() {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::DuplicateDefaultBranch),
                        span,
                    );
                    return Self::Poison;
                }
                default = Some(Self::parse_scope(config, scope, symbols, &mut child));
                if config.is_poisoned() {
                    return Self::Poison;
                }
                continue;
            };
            let candidate_span = candidate.1;
            let Some(candidate) = resolve_type(
                config,
                candidate,
                symbols,
                context.map(|ctx| ctx as &dyn types::TypeContext),
            ) else {
                return Self::Poison;
            };
            let Some(tag) = variant.candidates.iter().position(|ty| {
                symbols
                    .get_type(*ty)
                    .without_immutability(symbols)
                    .format(symbols)
                    == symbols
                        .get_type(candidate)
                        .without_immutability(symbols)
                        .format(symbols)
            }) else {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                        reason: format!(
                            "{} is not a candidate of {}",
                            candidate.format(symbols),
                            owner.format(symbols)
                        ),
                    }),
                    candidate_span,
                );
                return Self::Poison;
            };
            if !seen.insert(tag) {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                        reason: "Duplicate union match branch".into(),
                    }),
                    candidate_span,
                );
                return Self::Poison;
            }
            let var_type = candidate.make_ref(symbols, mutable);
            let variable = Arc::new(Binding {
                constant: Default::default(),
                read_count: Default::default(),
                declaration_span: binding.1,
                name: binding.0.clone(),
                var_type,
            });
            if !child.declare(config, variable.clone(), binding.1) {
                return Self::Poison;
            }
            let body = Self::parse_scope(config, scope, symbols, &mut child);
            if config.is_poisoned() {
                return Self::Poison;
            }
            parsed.push((tag, variable, body));
        }
        if default.is_none() && seen.len() != variant.candidates.len() {
            let missing = variant
                .candidates
                .iter()
                .enumerate()
                .filter(|(tag, _)| !seen.contains(tag))
                .map(|(_, ty)| ty.format(symbols))
                .collect::<Vec<_>>()
                .join(", ");
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                    reason: format!("Union match must be exhaustive; missing: {missing}"),
                }),
                span,
            );
            return Self::Poison;
        }
        let value = match value.into_input(span) {
            Ok(input) => input,
            Err(error) => return Self::LoweringError(error),
        };
        Self::VariantMatch(VariantMatch {
            value,
            owner,
            branches: parsed,
            default,
        })
    }
}
