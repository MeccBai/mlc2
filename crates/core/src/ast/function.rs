use crate::ast::symbols::Resolution;
use crate::visibility::TempVisibilityExt;
use std::collections::{HashMap, HashSet};

use crate::ast::arena::{FuncIndex, InterfaceIndex, get_ident};
use crate::ast::attribute::{self, validate, Attribute, FuncAttribute};
use crate::ast::symbol_name::SymbolName;
use crate::ast::types::{self, resolve_type};
use crate::ast::{Config, GenericIndex, TypeIndex, builtins};
use crate::ast::{
    statement::Statement,
    symbols::{EnumBool, SymbolTable},
};
use crate::diagnostic::error::{CompileError, ResolveError};
use crate::lexer::Span;
use crate::parser::Scope;
use crate::parser::out::{TempFuncSymbol, TempInterfaceSymbol, TempType, TempVisibility};

pub(crate) mod bindings;
pub(crate) mod constant;
pub(crate) mod instantiate;
pub use instantiate::InstantiationActives;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncBody {
    pub span: Span,
    pub symbol: FuncIndex,
    pub body: Vec<Statement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncSymbol {
    pub constant: bool,
    pub span: Span,
    pub name: String,
    pub params: Vec<(TypeIndex, String)>,
    pub ret_type: Option<TypeIndex>,
    pub generics: Vec<String>,
    pub generic_map: HashMap<String, GenericIndex>,
    pub attributes: HashSet<FuncAttribute>,
    pub exported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    pub span: Span,
    pub symbol: InterfaceIndex,
    pub body: Vec<Statement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceSymbol {
    pub span: Span,
    pub public: bool,
    pub has_self: bool,
    pub mutable: bool,
    pub exported: bool,
    pub owner: TypeIndex,
    /// Implicit, non-owning first parameter. The owner remains the lookup key.
    pub receiver_type: Option<TypeIndex>,
    pub attributes: HashSet<FuncAttribute>,
    pub generics: Vec<String>,
    pub generic_map: HashMap<String, GenericIndex>,
    pub name: String,
    pub params: Vec<(TypeIndex, String)>,
    pub ret_type: Option<TypeIndex>,
}

impl FuncSymbol {
    pub fn has_generics(&self) -> bool {
        !self.generics.is_empty()
    }

    pub fn new(
        config: &mut Config,
        prototype: TempFuncSymbol,
        symbols: &mut dyn Resolution,
    ) -> (Self, Span) {
        let name_span = prototype.name_span;
        let mut attributes = FuncAttribute::parse(config, prototype.attributes, name_span);
        if prototype.visibility == TempVisibility::Export
            && attributes
                .iter()
                .any(|attribute| matches!(attribute, FuncAttribute::Interrupt(_)))
        {
            config.submit_error(
                CompileError::IllegalUse(
                    crate::diagnostic::error::IllegalUseError::InterruptExport,
                ),
                name_span,
            );
        }
        if let Some(kind) = config
            .builtin_module
            .and_then(|module| builtins::module_builtin(module.name(), &prototype.name))
        {
            attributes.insert(FuncAttribute::Builtin(kind));
        }
        validate::callable(
            config,
            &attributes,
            !prototype.generics.is_empty(),
            name_span,
        );
        let name = SymbolName::callable(None, &prototype.name);
        let (generics, generic_map, types) =
            bindings::generics(config, "func", &name, prototype.generics, symbols);
        let (params, ret_type) = bindings::signature(
            config,
            prototype.params,
            prototype.return_type,
            &types,
            symbols,
        );

        validate::parameters(config, &attributes, &params, symbols, name_span);
        (
            Self {
                span: name_span,
                name,
                params,
                ret_type,
                generics,
                generic_map,
                attributes,
                constant: prototype.constant,
                exported: prototype.visibility.normal_export(config, &name_span),
            },
            name_span,
        )
    }
}

impl FuncBody {
    pub fn new(
        config: &mut Config,
        index: FuncIndex,
        prototype: Option<Scope>,
        symbols: &mut dyn Resolution,
    ) -> Self {
        let body = if let Some(prototype) = prototype {
            let symbol = symbols.get_function_regular(index).clone();
            let mut context = bindings::context(
                config,
                EnumBool::False(index),
                &symbol.params,
                &symbol.generic_map,
                &HashMap::new(),
                None,
                (0..0).into(),
            );
            Statement::parse_scope(config, prototype, symbols, &mut context)
        } else {
            Vec::new()
        };

        Statement::warn_unused(&body, config);
        let result = Self {
            span: symbols.get_function_regular(index).span,
            symbol: index,
            body,
        };
        result.constant_check(symbols, config);
        result
    }
}

impl InterfaceSymbol {
    pub fn has_generics(&self) -> bool {
        !self.generics.is_empty()
    }

    pub fn new(
        config: &mut Config,
        mut prototype: TempInterfaceSymbol,
        symbols: &mut dyn Resolution,
    ) -> (Self, Span) {
        let name_span = prototype.name_span;
        let attributes = FuncAttribute::parse(config, prototype.attributes, name_span);
        attribute::validate::callable(
            config,
            &attributes,
            !prototype.generics.is_empty(),
            name_span,
        );
        for (argument, span) in &prototype.owner_args {
            if let TempType::Path(path) = argument
                && let [name] = path.segments.as_slice()
                && !prototype.generics.iter().any(|param| param.name == *name)
                && symbols.named_type(config, name).is_none()
            {
                prototype
                    .generics
                    .push(crate::parser::out::TempGenericParam {
                        name: name.clone(),
                        name_span: *span,
                        constraint: None,
                        allow_reference: false,
                        constraint_args: vec![],
                    });
            }
        }
        let owner_name = prototype
            .owner
            .as_ref()
            .map(|(path, _)| config.symbol_name(&SymbolName::path(&path.segments)));
        let name = SymbolName::callable(owner_name.as_deref(), &prototype.name);
        let (generics, generic_map, types) =
            bindings::generics(config, "interface", &name, prototype.generics, symbols);
        let (params, ret_type) = bindings::signature(
            config,
            prototype.params,
            prototype.return_type,
            &types,
            symbols,
        );

        let (public, exported) = match prototype.visibility {
            TempVisibility::Public => (true, false),
            TempVisibility::Private => (false, false),
            TempVisibility::Export => (false, true),
            TempVisibility::Api => (true, true),
        };
        if exported
            && attributes
                .iter()
                .any(|attribute| matches!(attribute, FuncAttribute::Interrupt(_)))
        {
            config.submit_error(
                CompileError::IllegalUse(
                    crate::diagnostic::error::IllegalUseError::InterruptExport,
                ),
                name_span,
            );
        }

        let owner = prototype
            .owner
            .and_then(|(path, span)| {
                crate::ast::types::resolve_type_with_bindings(
                    config,
                    (
                        if prototype.owner_args.is_empty() {
                            TempType::Path(path)
                        } else {
                            TempType::Generic {
                                base: path,
                                args: prototype.owner_args,
                            }
                        },
                        span,
                    ),
                    symbols,
                    &types,
                )
            })
            .unwrap_or(TypeIndex::empty());
        let name = if owner.is_empty() {
            name
        } else {
            let ty = symbols.get_type(owner).unqualified();
            let owner = match ty {
                types::CompileType::Unit(unit) => unit
                    .application
                    .as_ref()
                    .filter(|app| !app.concrete)
                    .map(|app| app.template_name.clone())
                    .unwrap_or_else(|| ty.format(symbols)),
                _ => ty.format(symbols),
            };
            SymbolName::callable(Some(&owner), &prototype.name)
        };

        if !owner.is_empty()
            && matches!(symbols.get_type(owner).unqualified(), types::CompileType::Unit(unit)
            if unit.attributes.contains(&crate::ast::attribute::UnitAttribute::Cabi))
        {
            attribute::validate::reject(
                config,
                crate::diagnostic::error::CAbiError::UnitHasInterface,
                name_span,
            );
        }
        attribute::validate::parameters(config, &attributes, &params, symbols, name_span);
        let receiver_type = (prototype.has_self && !owner.is_empty())
            .then(|| owner.make_ref(symbols, prototype.mutable));
        (
            Self {
                span: name_span,
                name,
                params,
                ret_type,
                generics: generics,
                generic_map: generic_map,
                attributes,
                public,
                exported,
                mutable: prototype.mutable,
                has_self: prototype.has_self,
                owner: owner,
                receiver_type,
            },
            name_span,
        )
    }
}

impl Interface {
    pub fn new(
        config: &mut Config,
        index: InterfaceIndex,
        prototype: Option<Scope>,
        symbols: &mut dyn Resolution,
    ) -> Self {
        let body = if let Some(prototype) = prototype {
            let symbol = symbols.get_interface_regular(index).clone();
            let receiver = symbol.receiver_type;
            let mut context = bindings::context(
                config,
                EnumBool::True(index),
                &symbol.params,
                &symbol.generic_map,
                &HashMap::new(),
                receiver,
                (0..0).into(),
            );
            Statement::parse_scope(config, prototype, symbols, &mut context)
        } else {
            Vec::new()
        };

        Statement::warn_unused(&body, config);
        Self {
            span: symbols.get_interface_regular(index).span,
            symbol: index,
            body,
        }
    }
}

#[cfg(test)]
mod tests;
