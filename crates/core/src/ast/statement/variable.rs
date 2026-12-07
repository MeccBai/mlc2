use mlc_syntax::parser::out;

use crate::ast::{
    self,
    symbols::{Resolution, StatementContext},
    types,
};
use crate::diagnostic::{error, error::IllegalUseError};
use std::{collections::HashMap, rc::Rc};

use crate::ast::{
    arena::TypeIndex,
    config::Config,
    expression::Expression,
    statement::Variable,
    symbols::{EnumBool, SymbolTable},
    types::{ValueType, resolve_type},
};
use crate::parser::out::TempVar;

pub(crate) struct VariableDeclaration {
    pub binding: Rc<Variable>,
    pub initializer: Result<crate::ast::linear::OperandInput, crate::ast::linear::EirError>,
}

impl Variable {
    pub fn is_poisoned(&self) -> bool {
        self.invalid
    }

    pub fn poison() -> Rc<Self> {
        Rc::new(Self {
            constant: false,
            read_count: Default::default(),
            declaration_span: (0..0).into(),
            name: String::new(),
            var_type: TypeIndex::empty(),
            invalid: true,
            constant_source: None,
            #[cfg(test)]
            init_val: Some(Box::new(Expression::Poison((0..0).into()))),
        })
    }
    pub(crate) fn declare(
        config: &mut Config,
        temp_var: TempVar,
        symbols: &mut dyn Resolution,
        context: Option<&mut StatementContext>,
    ) -> Option<VariableDeclaration> {
        let var_span = temp_var.initializer.1;

        let ctxt = context.map(|ctxt| &*ctxt);
        let declared = match temp_var.ty.clone() {
            Some((out::TempType::InferredResource, _)) => None,
            Some(ty) => resolve_type(
                config,
                ty,
                symbols,
                ctxt.map(|context| context as &dyn types::TypeContext),
            ),
            None => None,
        };
        if config.is_poisoned() {
            return None;
        }
        let constant = temp_var.value_type == ValueType::Constant
            || matches!(temp_var.ty, Some((out::TempType::ConstStr, _)));
        let array = declared.filter(|ty| {
            matches!(
                symbols.get_type(*ty).unqualified(),
                types::CompileType::List(_)
            )
        });
        let previous_pointer_warning = config.suppress_pointer_warning();
        if temp_var.name.starts_with('$') {
            config.set_suppress_pointer_warning(true);
        }
        let init_val = match (array, temp_var.initializer.0) {
            (
                Some(_),
                out::TempExpr::Init {
                    ref target,
                    ref values,
                },
            ) if !values.is_empty()
                || !matches!(target, Some((out::TempType::Array { .. }, _))) =>
            {
                config.set_suppress_pointer_warning(previous_pointer_warning);
                config.submit_error(
                    error::CompileError::IllegalUse(
                        IllegalUseError::ArrayInitializerRequiresBrackets,
                    ),
                    var_span,
                );
                return None;
            }
            (array, out::TempExpr::Array(values)) if array.is_some() || temp_var.ty.is_none() => {
                use crate::ast::linear::build;
                let outcome = if let Some(ty) = array {
                    build::declared_array(config, ty, values, var_span, symbols, ctxt)
                } else {
                    build::resolve(
                        config,
                        (out::TempExpr::Array(values), var_span),
                        symbols,
                        ctxt,
                    )
                };
                config.set_suppress_pointer_warning(previous_pointer_warning);
                let mut value = outcome.ok()?;
                let ty = value.ty;
                if ctxt.is_none() && ty.has_res(symbols) {
                    config.submit_error(
                        error::CompileError::IllegalUse(
                            IllegalUseError::UnsupportedResourceOperation,
                        ),
                        var_span,
                    );
                    return None;
                }
                let ty = ty.with_immutability(temp_var.value_type != ValueType::Flex, symbols);
                let constant_source = if constant {
                    let can_defer =
                        value.has_constant_recipe() && config.ctfe_worker && ctxt.is_some();
                    let data = value.take_constant(config, symbols);
                    if data.is_none() && !can_defer {
                        config.submit_error(
                            error::CompileError::IllegalUse(
                                IllegalUseError::NonConstantInitializer,
                            ),
                            var_span,
                        );
                        return None;
                    }
                    data
                } else {
                    None
                };
                let initializer = if let Some(data) = &constant_source {
                    use crate::ast::linear::{ExprResult, OperandInput, OperandSource};
                    Ok(OperandInput {
                        source: OperandSource::Result {
                            value: ExprResult::ConstantData {
                                value: data.clone(),
                                span: var_span,
                            },
                            span: var_span,
                        },
                        target: Some(ty),
                        transfer: None,
                    })
                } else {
                    value.into_input(var_span)
                };
                record_binding(config, &temp_var.name_span, ty, constant, false, symbols);
                return Some(VariableDeclaration {
                    binding: Rc::new(Self {
                        constant,
                        read_count: Default::default(),
                        declaration_span: temp_var.name_span,
                        name: temp_var.name,
                        var_type: ty,
                        invalid: false,
                        constant_source,
                        #[cfg(test)]
                        init_val: None,
                    }),
                    initializer,
                });
            }
            (_, expr) => Expression::new(config, (expr, var_span), symbols, ctxt),
        };
        config.set_suppress_pointer_warning(previous_pointer_warning);
        if init_val.is_poisoned() {
            return None;
        }
        let mutable_str = matches!(temp_var.ty, Some((out::TempType::MutableStr, _)));
        let original_init = (!constant).then(|| init_val.clone());
        let init_val = init_val.const_fold(config, symbols);
        if let Some(ty) = declared {
            init_val.check_constant_range(ty, config, symbols, var_span);
            if config.is_poisoned() {
                return None;
            }
        }
        let inferred = init_val.type_inference(config, symbols);
        if ctxt.is_none()
            && (inferred.has_res(symbols) || declared.is_some_and(|ty| ty.has_res(symbols)))
        {
            config.submit_error(
                error::CompileError::IllegalUse(IllegalUseError::UnsupportedResourceOperation),
                var_span,
            );
            return None;
        }

        let ty = match temp_var.ty {
            Some((out::TempType::InferredResource, _)) => {
                if !inferred.has_res(symbols) {
                    config.submit_error(
                        error::CompileError::IllegalUse(IllegalUseError::TypeMismatched {
                            expected: "resource initializer for res".into(),
                            found: if inferred.is_empty() {
                                "void".into()
                            } else {
                                inferred.format(symbols)
                            },
                        }),
                        var_span,
                    );
                    return None;
                }
                inferred
            }
            Some(_) => match declared {
                Some(ty) => {
                    if init_val.type_check(&ty, config, symbols) == false {
                        config.submit_error(
                            error::CompileError::IllegalUse(IllegalUseError::TypeMismatched {
                                expected: symbols.get_type(ty).format(symbols),
                                found: if inferred.is_empty() {
                                    "untyped initializer".into()
                                } else {
                                    symbols.get_type(inferred).format(symbols)
                                },
                            }),
                            var_span,
                        );
                    }
                    ty
                }
                None => TypeIndex::empty(),
            },
            None => {
                if inferred.is_empty() {
                    config.submit_error(
                        error::CompileError::Resolve(error::ResolveError::MissingType),
                        var_span,
                    );
                }
                if inferred.is_resource(symbols) {
                    if !matches!(&init_val, Expression::VarValueE(_, ..)) {
                        config.submit_error(
                            error::CompileError::IllegalUse(IllegalUseError::ResourceRequiresOwner),
                            var_span,
                        );
                        return None;
                    }
                    let types::CompileType::Ref(reference) =
                        symbols.get_type(inferred).unqualified()
                    else {
                        unreachable!()
                    };
                    let reference = reference.clone().borrowed(false);
                    let name = reference.format(symbols);
                    symbols
                        .local_mut()
                        .types
                        .insert(name, types::CompileType::Ref(reference))
                } else {
                    inferred
                }
            }
        };
        let immutable_str = !mutable_str
            && !ty.is_empty()
            && matches!(symbols.get_type(ty).unqualified(), types::CompileType::Str);
        let ty = ty.with_immutability(
            constant || immutable_str || temp_var.value_type != ValueType::Flex,
            symbols,
        );
        if constant && !init_val.is_const(symbols) {
            config.submit_error(
                error::CompileError::IllegalUse(IllegalUseError::NonConstantInitializer),
                var_span,
            );
        }

        if config.is_poisoned() {
            return None;
        }
        init_val.check_constant_range(ty, config, symbols, var_span);
        if config.is_poisoned() {
            return None;
        }
        record_binding(
            config,
            &temp_var.name_span,
            ty,
            constant,
            mutable_str,
            symbols,
        );
        let init_val = original_init
            .unwrap_or(init_val)
            .normalize_initializer(ty, symbols);
        let constant_source = constant
            .then(|| crate::infer::constant_value::immediate(&init_val))
            .flatten();
        // A worker compiles source while the host is evaluating an enclosing call.
        // Local bindings can execute in the worker's own function body.
        if constant && constant_source.is_none() && !(config.ctfe_worker && ctxt.is_some()) {
            config.submit_error(
                error::CompileError::IllegalUse(IllegalUseError::NonConstantInitializer),
                var_span,
            );
            return None;
        }
        let initializer = crate::ast::linear::build::checked(&init_val, symbols, Some(ty));
        let variable = Rc::new(Self {
            constant,
            read_count: Default::default(),
            declaration_span: temp_var.name_span,
            name: temp_var.name,
            var_type: ty,
            invalid: false,
            constant_source,
            #[cfg(test)]
            init_val: Some(Box::new(init_val)),
        });
        Some(VariableDeclaration {
            binding: variable,
            initializer,
        })
    }

    #[cfg(test)]
    pub(crate) fn legacy_initializer(&self) -> &Expression {
        self.init_val
            .as_deref()
            .expect("initializer has a legacy expression")
    }

    pub(crate) fn constant_expression(&self, span: crate::parser::out::Span) -> Option<Expression> {
        self.constant_source
            .as_ref()
            .map(|value| Expression::from_constant_data(value.clone(), span))
    }
}

fn record_binding(
    config: &Config,
    name_span: &out::Span,
    ty: TypeIndex,
    constant: bool,
    mutable_str: bool,
    symbols: &dyn Resolution,
) {
    if let Some(index) = &config.semantic {
        index.borrow_mut().push(ast::semantic::Occurrence {
            symbol: None,
            span: *name_span,
            ty: format!(
                "{}{}",
                if constant { "const " } else { "" },
                if mutable_str && !ty.is_immutable(symbols) {
                    "mut str".into()
                } else {
                    ast::semantic::display_type(ty, symbols)
                }
            ),
            kind: "variable",
            definition: Some((config.file_id(), *name_span)),
            parameters: vec![],
        });
    }
}

#[cfg(test)]
mod tests;

impl super::Statement {
    pub(super) fn declare_operand(
        variable: Rc<Variable>,
        initializer: Result<crate::ast::linear::OperandInput, crate::ast::linear::EirError>,
    ) -> Self {
        match initializer {
            Ok(initializer) => Self::VariableDecl(variable, initializer),
            Err(error) => Self::LoweringError(error),
        }
    }
}
