//! Bind the type application engine to compiler symbols and instance creation.
use crate::ast::ops::*;
use crate::ast::symbols::type_resolution::generic_unit;
use crate::ast::types::{CompilerTypes, FunctionBinding, callable, pack, unit_type::tuple};
use crate::ast::{
    Config, TypeIndex,
    symbols::Resolution,
    types::{CompileType, TypeContext, resolve_type_with_bindings},
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
use crate::parser::out::{Span, Spanned, TempPath, TempType};
use mlc_type::application::{self, Context, Error};
use std::collections::HashMap;

pub fn resolve_type(
    config: &mut crate::ast::Config,
    temp: Spanned<TempType>,
    symbols: &mut dyn Resolution,
    bindings: &dyn TypeContext,
) -> Option<TypeIndex> {
    if config.is_poisoned() {
        return None;
    }
    if let Some(result) =
        crate::ast::types::callable::query(config, &temp, symbols, Some(bindings), false, false)
    {
        return result;
    }

    if let Some(result) =
        crate::ast::dispatch::resolve_pointer(config, &temp.0, symbols, bindings, temp.1)
    {
        return result;
    }
    mlc_type::application::resolve(
        &mut Site {
            config,
            symbols,
            bindings,
        },
        temp,
    )
}

struct Site<'a> {
    config: &'a mut Config,
    symbols: &'a mut (dyn Resolution + 'a),
    bindings: &'a dyn TypeContext,
}

impl<'a> Context<CompilerTypes> for Site<'a> {
    type Arena = dyn Resolution + 'a;
    fn arena(&mut self) -> &mut Self::Arena {
        self.symbols
    }
    fn report(&mut self, error: Error, span: Span) {
        report(self.config, error, span)
    }
    fn resolve(&mut self, ty: Spanned<TempType>, record: bool) -> Option<TypeIndex> {
        let resolve = if record {
            resolve_type_with_bindings
        } else {
            resolve_type
        };
        resolve(self.config, ty, self.symbols, self.bindings)
    }
    fn binding(&mut self, path: &str) -> Option<TypeIndex> {
        self.bindings.resolve_generic(path, self.symbols)
    }
    fn named(&self, path: &str) -> Option<TypeIndex> {
        self.symbols.named_type(self.config, path)
    }
    fn string(&mut self) -> Option<TypeIndex> {
        Some(
            self.symbols
                .local_type("str")?
                .with_immutability(true, self.symbols),
        )
    }
    fn qualify(&mut self, ty: TypeIndex, immutable: bool) -> TypeIndex {
        ty.with_immutability(immutable, self.symbols)
    }
    fn is_pack(&self, ty: TypeIndex) -> bool {
        pack::parameter(ty, self.symbols).is_some()
            || matches!(self.symbols.get_type(ty), CompileType::TypePack(_))
    }
    fn project(&mut self, owner: TypeIndex, name: String, span: Span) -> Option<TypeIndex> {
        callable::project(owner, name, self.config, self.symbols, span)
    }
    fn function(
        &mut self,
        writes: Vec<(usize, usize)>,
        params: Vec<Spanned<TempType>>,
        returns: Option<Box<Spanned<TempType>>>,
        variadic: bool,
    ) -> Option<TypeIndex> {
        let (config, symbols, bindings) = (&mut *self.config, &mut *self.symbols, self.bindings);
        let mut contract = crate::ast::contract::Contract::new(
            params.iter().map(|p| &p.0),
            returns.as_deref().map(|r| &r.0),
        );
        contract.writes = writes;
        let params = pack::resolve_slots(config, params, symbols, Some(bindings))?;
        let params = pack::expand_params(params, &mut contract, symbols);
        let returns = match returns {
            Some(ty) => crate::ast::types::callable::returns(config, *ty, symbols, bindings),
            None => None,
        };
        Some(crate::ast::types::FunctionType::declare(
            params, returns, variadic, contract, symbols,
        ))
    }

    fn const_length(&self, name: &str) -> Option<Result<usize, ()>> {
        let (ty, value) = self.config.const_arguments().get(name)?;
        Some(match value {
            crate::ast::linear::ConstantData::Scalar(value) if ty.is_integer(self.symbols) => {
                value.value.parse::<usize>().map_err(|_| ())
            }
            _ => Err(()),
        })
    }
    fn instantiate(
        &mut self,
        base: TempPath,
        mut args: Vec<Spanned<TempType>>,
        policy: bool,
        span: Span,
    ) -> Option<TypeIndex> {
        let (config, symbols, bindings) = (&mut *self.config, &mut *self.symbols, self.bindings);
        let path = base.segments.join("::");
        let mut index = if !policy && tuple::is_tuple(config, &base, symbols) {
            if args.is_empty() {
                return Some(tuple::empty(symbols));
            }
            tuple::template(symbols, args.len())
        } else {
            match generic_unit(config, &path, symbols) {
                Some(index) => index,
                None => {
                    config.submit_error(CompileError::Resolve(ResolveError::UnknownGeneric), span);
                    return None;
                }
            }
        };

        let owner = &symbols.get_generic_unit(index).name;
        if let Some(implementation) = crate::ast::specialization::select(
            config,
            symbols,
            index.file_id(),
            owner.rsplit("::").next().unwrap(),
            &mut args,
            span,
        )
        .ok()?
        {
            let file = symbols.symbols_in(implementation.file);
            if args.is_empty() {
                if let Some(id) = file.type_by_name(&implementation.full) {
                    return Some(id);
                }
            }
            index = file.unit_by_name(&implementation.full).or_else(|| {
                crate::ast::const_generic::invalid(config, "Specialized Unit is unavailable", span);
                None
            })?;
        }
        let mut unit = symbols.get_generic_unit(index).clone();
        application::check_policy::<CompilerTypes>(&unit, &path, policy)
            .map_err(|error| report(config, error, span))
            .ok()?;
        let const_args = pack::split_constants(
            config,
            &mut args,
            unit.const_generics.len(),
            &unit.generics,
            &unit.generic_map,
            symbols,
            span,
        )?;
        let mut resolved = pack::resolve_list(config, args, symbols, Some(bindings))?;
        let variadic = pack::trailing(&unit.generics, &unit.generic_map, symbols);
        let pending = !policy
            && (pack::unresolved(&resolved, symbols)
                || (variadic && resolved.iter().any(|ty| ty.is_generic(symbols))));
        if pending && const_args.is_empty() {
            return Some(crate::ast::types::UnitType::pending_application(
                index,
                resolved,
                Default::default(),
                symbols,
            ));
        }
        if unit.is_tuple() && resolved.len() != unit.generics.len() {
            if resolved.is_empty() {
                return Some(tuple::empty(symbols));
            }
            index = tuple::template(symbols, resolved.len());
            unit = symbols.get_generic_unit(index).clone();
        }
        let pending_args = pending.then(|| resolved.clone());
        if !pending {
            resolved = pack::bind(
                config,
                resolved,
                unit.generics.len(),
                variadic,
                span,
                symbols,
            )?;
        }
        let params = application::bind::<CompilerTypes>(
            &unit,
            &unit.generics,
            &unit.generic_map,
            resolved,
            symbols,
        )
        .map_err(|error| report(config, error, span))
        .ok()?;
        if const_args.is_empty() {
            return unit.instantiation(config, &params, symbols, None, span);
        }
        let concrete = unit
            .generic_map
            .iter()
            .filter_map(|(name, id)| Some((name.clone(), *params.get(id)?)))
            .collect::<HashMap<_, _>>();
        let types = crate::ast::symbols::owner::in_owner(
            config,
            symbols,
            index.file_id(),
            unit.exported,
            span,
            |config, symbols| {
                config.with_definition_spans(|config| {
                    unit.const_generics
                        .iter()
                        .map(|param| resolve_type(config, param.ty.clone(), symbols, &concrete))
                        .collect::<Option<Vec<_>>>()
                })
            },
        )
        .flatten()?;
        let constants = config.lowering().const_arguments(
            config,
            &unit.const_generics,
            types,
            const_args,
            symbols,
            bindings.statement_context(),
        )?;
        if let Some(args) = pending_args {
            return Some(crate::ast::types::UnitType::pending_application(
                index, args, constants, symbols,
            ));
        }
        unit.instantiate_with_consts(
            config,
            &params,
            constants,
            symbols,
            None,
            span,
            index.file_id(),
        )
    }
}

fn report(config: &mut Config, error: Error, span: Span) {
    let error = match error {
        Error::UnknownType => CompileError::Resolve(ResolveError::UnknownType),
        Error::UnknownGeneric => CompileError::Resolve(ResolveError::UnknownGeneric),
        Error::MissingInitializer => {
            CompileError::IllegalUse(IllegalUseError::ResourceInferenceRequiresInitializer)
        }
        Error::InvalidArgument(reason) => {
            return crate::ast::const_generic::invalid(config, &reason, span);
        }
        Error::Resource(reason) => {
            return crate::ast::types::unit_type::resource::reject(config, span, reason);
        }
        Error::ExpectedReference(found) => {
            CompileError::IllegalUse(IllegalUseError::TypeMismatched {
                expected: "reference after res".into(),
                found,
            })
        }
        Error::UnresolvedLength => CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
            reason: "Array length must be resolved to a compile-time integer before type checking"
                .into(),
        }),
    };
    config.submit_error(error, span);
}
