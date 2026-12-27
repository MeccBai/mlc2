use super::{Binding, Statement, VariantMatch};
use crate::ast::symbols::{StatementScope, StatementView};
use crate::ast::{
    self,
    config::Config,
    symbols,
    symbols::{Resolution, StatementContext, SupperScopeType},
    types::{self, CompileType, resolve_type},
};
use mlc_diagnostic::error::{CompileError, IllegalUseError};
use mlc_syntax::parser::out::{Spanned, TempType, TempVariantBinding};
use std::sync::Arc;

fn resolve_branch(
    config: &mut Config,
    candidate: Spanned<TempType>,
    owner: ast::TypeIndex,
    candidates: &[ast::TypeIndex],
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Option<(usize, ast::TypeIndex)> {
    use crate::infer::UnionTemplate;
    let bindings = context.map(|ctx| ctx as &dyn types::TypeContext);
    let span = candidate.1;
    if let TempType::Path(path) = &candidate.0 {
        let name = path.segments.join("::");
        if !bindings.is_some_and(|ctx| ctx.resolve_generic(&name, symbols).is_some()) {
            let template = symbols::resolver::generic_unit(config, &name, symbols);
            match crate::infer::union_template(template, candidates, symbols) {
                UnionTemplate::Unique(tag) => {
                    let ty = candidates[tag];
                    ast::semantic::type_occurrence(config, span, ty, symbols);
                    return Some((tag, ty));
                }
                UnionTemplate::Ambiguous => {
                    config.submit_error(CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                        reason: format!("Multiple union variants match `{name}`. Specify generic arguments explicitly"),
                    }), span);
                    return None;
                }
                UnionTemplate::Missing => {}
            }
        }
    }
    let ty = resolve_type(config, candidate, symbols, bindings)?;
    let key = symbols
        .get_type(ty)
        .without_immutability(symbols)
        .format(symbols);
    if let Some(tag) = candidates.iter().position(|candidate| {
        symbols
            .get_type(*candidate)
            .without_immutability(symbols)
            .format(symbols)
            == key
    }) {
        return Some((tag, ty));
    }
    config.submit_error(
        CompileError::IllegalUse(IllegalUseError::InvalidUnion {
            reason: format!(
                "{} is not a candidate of {}",
                ty.format(symbols),
                owner.format(symbols)
            ),
        }),
        span,
    );
    None
}

impl super::StatementBuilder {
    pub fn create_variant_match<B: super::StatementBody>(
        config: &mut Config,
        kind: TempVariantBinding,
        binding: Spanned<String>,
        value: mlc_expression::Input<'_>,
        branches: Vec<(Option<Spanned<TempType>>, B)>,
        symbols: &mut dyn Resolution,
        context: Option<&dyn StatementView>,
    ) -> Statement {
        let span = value.1;
        let value = match crate::ast::linear::build::resolve(config, value, symbols, context) {
            Ok(value) => value,
            Err(error) => return Statement::LoweringError(error),
        };
        let ty = value.ty;
        if ty.is_empty() {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::CannotInferType),
                span,
            );
            return Statement::Poison;
        }
        let (owner, mutable, owned) = match symbols.get_type(ty).unqualified(symbols) {
            CompileType::Ref(r) if r.level == 1 && !r.ownership => (r.base, r.mut_base, false),
            CompileType::Ref(_) => {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                        reason:
                            "Union match requires a value or a non-owning, single-level reference"
                                .into(),
                    }),
                    span,
                );
                return Statement::Poison;
            }
            _ => (ty, false, true),
        };
        let Some((unit, variant)) = (match symbols.get_type(owner).unqualified(symbols) {
            CompileType::Unit(unit) => unit.variant.as_ref().map(|variant| (unit, variant)),
            _ => None,
        }) else {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                    reason: "Expected a union value or a reference to a union".into(),
                }),
                span,
            );
            return Statement::Poison;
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
            return Statement::Poison;
        }
        let variant = variant.clone();
        let mut parsed = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut default = None;
        for (candidate, scope) in branches {
            let mut child = StatementContext::fork_from(context);
            child.push_scope(SupperScopeType::Match);
            let Some(candidate) = candidate else {
                if default.is_some() {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::DuplicateDefaultBranch),
                        span,
                    );
                    return Statement::Poison;
                }
                default = Some(scope.lower(config, symbols, &mut child));
                if config.is_poisoned() {
                    return Statement::Poison;
                }
                continue;
            };
            let candidate_span = candidate.1;
            let Some((tag, candidate)) = resolve_branch(
                config,
                candidate,
                owner,
                &variant.candidates,
                symbols,
                context,
            ) else {
                return Statement::Poison;
            };
            if !seen.insert(tag) {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                        reason: "Duplicate union match branch".into(),
                    }),
                    candidate_span,
                );
                return Statement::Poison;
            }
            let var_type = if owned {
                candidate
            } else {
                candidate.make_ref(symbols, mutable)
            };
            let var_type = match kind {
                TempVariantBinding::Match => var_type,
                TempVariantBinding::Val => var_type.with_immutability(true, symbols),
                TempVariantBinding::Var => var_type.with_immutability(false, symbols),
            };
            let variable = Arc::new(Binding {
                constant: Default::default(),
                usage: Default::default(),
                declaration_span: binding.1,
                name: binding.0.clone(),
                var_type,
            });
            if !child.declare(config, variable.clone(), binding.1) {
                return Statement::Poison;
            }
            let body = scope.lower(config, symbols, &mut child);
            if config.is_poisoned() {
                return Statement::Poison;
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
            return Statement::Poison;
        }
        let mut value = match value.into_input(span) {
            Ok(input) => input,
            Err(error) => return Statement::LoweringError(error),
        };
        if owned {
            value.target = Some(owner);
            value.transfer =
                ast::linear::operands::transfer(&value.source, ty, value.target, symbols);
        }
        Statement::VariantMatch(VariantMatch {
            owned,
            value,
            owner,
            branches: parsed,
            default,
        })
    }
}
