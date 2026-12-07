use crate::ast::arena::{FuncIndex, InterfaceIndex};
use crate::ast::config::Config;
use crate::ast::expression::Expression;
use crate::ast::symbol_name::SymbolName;
use crate::ast::symbols::{self, Resolution};
use crate::ast::types;
use crate::ast::{EnumBool, SymbolTable};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
use crate::diagnostic::ice::ice;
use crate::parser::out::{
    Spanned, TempExpr,
    TempExpr::{Member, Path},
};

impl Expression {
    pub(crate) fn interface_accessible(
        config: &Config,
        symbols: &dyn Resolution,
        index: InterfaceIndex,
        generic: bool,
        receiver: bool,
    ) -> bool {
        let method = symbols.get_interface(index, generic);
        (index.file_id() == config.file_id()
            || (method.exported && symbols.imports_file(index.file_id())))
            && (!method.has_self || receiver || method.public)
    }

    // A checked generic constraint supplies its method even when the concrete
    // type's module is known only to the caller of the template.
    pub(in crate::ast) fn bound_method_accessible(
        context: Option<&symbols::StatementContext>,
        symbols: &dyn Resolution,
        owner: crate::ast::TypeIndex,
        name: &str,
        index: InterfaceIndex,
        generic: bool,
    ) -> bool {
        let method = symbols.get_interface(index, generic);
        method.public && method.exported && context.is_some_and(|context| {
            context.type_bindings().iter().any(|(parameter, ty)| {
                owner.type_check(false, ty, symbols)
                    && context.generic_parameter(parameter).is_some_and(|index| {
                        symbols.get_generic(index).requires.iter().any(|requirement| {
                            matches!(requirement, crate::ast::generic::Constraints::Interface(interface) if interface.name == name)
                        })
                    })
            })
        })
    }

    pub(super) fn is_receiver(&self, context: Option<&symbols::StatementContext>) -> bool {
        matches!(self, Self::VarValueE(variable, ..) if context
            .and_then(|context| context.lookup("self"))
            .is_some_and(|receiver| std::rc::Rc::ptr_eq(variable, receiver)))
    }

    pub(crate) fn associated_candidate(
        owner_type: crate::ast::TypeIndex,
        name: &str,
        symbols: &dyn Resolution,
    ) -> Option<(InterfaceIndex, bool)> {
        let interface_name = SymbolName::callable(Some(&owner_type.format(symbols)), name);
        symbols
            .associated_interface(owner_type, &interface_name)
            .map(|index| (index, false))
            .or_else(|| {
                let types::CompileType::Unit(unit) = symbols.get_type(owner_type).unqualified()
                else {
                    return None;
                };
                let app = unit.application.as_ref()?;
                let name = SymbolName::callable(Some(&app.template_name), name);
                symbols
                    .table(app.template.file_id())
                    .generics
                    .interfaces
                    .get_by_name(&name)
                    .map(|index| (index, true))
            })
            .or_else(|| {
                symbols
                    .local()
                    .generics
                    .interfaces
                    .get_by_name(&interface_name)
                    .map(|index| (index, true))
            })
            .or_else(|| {
                symbols
                    .table(owner_type.file_id())
                    .generics
                    .interfaces
                    .get_by_name(&interface_name)
                    .map(|index| (index, true))
            })
            .or_else(|| match symbols.lookup_export(&interface_name) {
                Some(crate::ast::symbols::ExportSymbol::Interface {
                    index,
                    generic: true,
                }) => Some((index, true)),
                _ => None,
            })
    }

    pub fn search_interface(
        config: &mut Config,
        temp_expr: Spanned<TempExpr>,
        symbols: &mut dyn Resolution,
        context: Option<&symbols::StatementContext>,
    ) -> Option<(Expression, InterfaceIndex, bool)> {
        if config.is_poisoned() {
            return None;
        }
        let (expr, span) = temp_expr;
        match expr {
            Member {
                base,
                indirect,
                name,
                ..
            } => {
                let owner = Expression::new(config, *base, symbols, context);
                if owner.is_poisoned() {
                    return None;
                }
                let receiver = owner.is_receiver(context);
                let owner_type = owner.type_inference(config, symbols);
                let owner_type = if indirect && !owner_type.is_empty() {
                    if !owner_type.is_ref(symbols) {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::MemberAccessViolation),
                            span,
                        );
                        return None;
                    }
                    owner_type.deref(symbols).unwrap()
                } else {
                    owner_type
                };
                if owner_type.is_empty() {
                    return None;
                }
                let owner_type = owner_type.with_immutability(false, symbols);
                let candidate = Self::associated_candidate(owner_type, &name, symbols);
                let Some((index, generic)) = candidate else {
                    config
                        .submit_error(CompileError::Resolve(ResolveError::UnknownInterface), span);
                    return None;
                };
                if !Self::interface_accessible(config, symbols, index, generic, receiver)
                    && !Self::bound_method_accessible(
                        context, symbols, owner_type, &name, index, generic,
                    )
                {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::MemberAccessViolation),
                        span,
                    );
                    return None;
                }
                Some((owner, index, generic))
            }
            _ => ice("Interface search cannot be performed on non-member expressions."),
        }
    }

    pub fn search_function(
        config: &mut Config,
        temp_expr: Spanned<TempExpr>,
        symbols: &mut dyn Resolution,
        context: Option<&crate::ast::symbols::StatementContext>,
    ) -> Option<EnumBool<InterfaceIndex, FuncIndex>> {
        Self::search_path_callable(config, temp_expr, symbols, context, false)
    }

    pub fn search_generic_function(
        config: &mut Config,
        temp_expr: Spanned<TempExpr>,
        symbols: &mut dyn Resolution,
        context: Option<&crate::ast::symbols::StatementContext>,
    ) -> Option<EnumBool<InterfaceIndex, FuncIndex>> {
        Self::search_path_callable(config, temp_expr, symbols, context, true)
    }

    fn search_path_callable(
        config: &mut Config,
        temp_expr: Spanned<TempExpr>,
        symbols: &dyn Resolution,
        context: Option<&crate::ast::symbols::StatementContext>,
        requires_generic: bool,
    ) -> Option<EnumBool<InterfaceIndex, FuncIndex>> {
        if config.is_poisoned() {
            return None;
        }
        let (Path(path), span) = temp_expr else {
            ice("Callable path search requires a path.")
        };
        use crate::ast::symbols::PathSymbol;
        let error = match symbols.resolve_path(config, &path, context) {
            Some(PathSymbol::Interface { index, generic }) if generic == requires_generic => {
                if !Self::interface_accessible(config, symbols, index, generic, false) {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::MemberAccessViolation),
                        span,
                    );
                    return None;
                }
                return Some(EnumBool::True(index));
            }
            Some(PathSymbol::Function { index, generic }) if generic == requires_generic => {
                return Some(EnumBool::False(index));
            }
            Some(PathSymbol::Interface { .. } | PathSymbol::Function { .. }) => {
                CompileError::IllegalUse(IllegalUseError::UnsupportedGenericCall)
            }
            Some(PathSymbol::GenericParameter(_)) => {
                CompileError::IllegalUse(IllegalUseError::TypeUsedAsValue)
            }
            Some(PathSymbol::Variable(variable)) if variable.is_poisoned() => {
                config.propagate_poison();
                return None;
            }
            Some(PathSymbol::Variable(_) | PathSymbol::EnumValue(_)) => {
                CompileError::IllegalUse(IllegalUseError::SymbolNotCallable)
            }
            None => CompileError::Resolve(ResolveError::UnknownFunction),
        };
        config.submit_error(error, span);
        None
    }
}

pub(in crate::ast) fn variable(
    config: &mut Config,
    path: &crate::parser::out::TempPath,
    symbols: &dyn Resolution,
    context: Option<&crate::ast::symbols::StatementContext>,
    span: crate::parser::out::Span,
) -> Result<std::rc::Rc<crate::ast::statement::Variable>, ()> {
    use crate::ast::symbols::PathSymbol;
    let error = match symbols.resolve_path(config, path, context) {
        Some(PathSymbol::Variable(variable)) => {
            if variable.is_poisoned() {
                config.propagate_poison();
                return Err(());
            }
            variable.read_count.set(variable.read_count.get() + 1);
            return Ok(variable);
        }
        Some(PathSymbol::EnumValue(_)) => {
            CompileError::IllegalUse(IllegalUseError::EnumValueRequiresPrefix)
        }
        Some(PathSymbol::GenericParameter(_)) => {
            CompileError::IllegalUse(IllegalUseError::TypeUsedAsValue)
        }
        Some(PathSymbol::Interface { .. } | PathSymbol::Function { .. }) => {
            CompileError::IllegalUse(IllegalUseError::UnsupportedSymbolValue)
        }
        None => CompileError::Resolve(ResolveError::UnknownVariable),
    };
    config.submit_error(error, span);
    Err(())
}

pub(in crate::ast) fn enum_constant(
    config: &mut Config,
    path: &crate::parser::out::TempPath,
    symbols: &dyn Resolution,
    span: crate::parser::out::Span,
) -> Option<(crate::ast::TypeIndex, crate::ast::linear::ConstantData)> {
    let value = match symbols.enum_value(config, path) {
        Ok(value) => value,
        Err(error) => {
            config.submit_error(CompileError::Resolve(error), span);
            return None;
        }
    };
    let types::CompileType::Enum(enumeration) = symbols.get_type(value.enum_type).unqualified()
    else {
        unreachable!("enum lookup returned a non-enum type");
    };
    match enumeration.values.get(value.value) {
        Some(initializer) => Some((value.enum_type, initializer.clone())),
        None => {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidBuiltinArgument {
                    name: "enum value is not initialized".into(),
                }),
                span,
            );
            None
        }
    }
}
