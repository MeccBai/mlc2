use super::Statement;
use crate::ast::ops::*;
use crate::ast::symbols::StatementView;
use crate::ast::symbols::SymbolLookup;
use mlc_syntax::parser::out;

use crate::ast::{self, symbols::Resolution, types};
use mlc_diagnostic::{error, error::IllegalUseError};
use std::sync::Arc;

use crate::ast::{
    TypeIndex,
    config::Config,
    linear::{ConstantData, ElirError, ExprResult, OperandSource, build},
    statement::{Binding, BindingConstant},
    types::{ValueType, resolve_type},
};
use mlc_expression::{Input, Kind, Node, syntax};
use mlc_syntax::parser::out::TempVar;

/// Local and global declarations share initializer inference. Visibility and
/// attributes belong to the declaration owner and do not affect this step.
pub struct Variable<'a> {
    pub name: String,
    pub name_span: out::Span,
    pub ty: Option<out::Spanned<out::TempType>>,
    pub value_type: ValueType,
    pub initializer: Input<'a>,
}

impl<'a> From<TempVar> for Variable<'a> {
    fn from(v: TempVar) -> Self {
        Self {
            name: v.name,
            name_span: v.name_span,
            ty: v.ty,
            value_type: v.value_type,
            initializer: syntax(v.initializer),
        }
    }
}

pub struct VariableDeclaration {
    pub global_recipe: Option<crate::constant_eval::ConstantValue>,
    pub binding: Arc<Binding>,
    pub initializer: Result<crate::ast::linear::OperandInput, crate::ast::linear::ElirError>,
}

pub fn declare<'a>(
    config: &mut Config,
    temp_var: impl Into<Variable<'a>>,
    symbols: &mut dyn Resolution,
    ctxt: Option<&dyn StatementView>,
) -> Option<VariableDeclaration> {
    let temp_var = temp_var.into();
    let var_span = temp_var.initializer.1;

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
    // Only explicit list and aggregate initializers have array-specific rules.
    // Leave other expressions unopened for the ordinary expected-type path.
    let array = declared.filter(|ty| {
        (temp_var.initializer.0.is_array() || temp_var.initializer.0.is_init())
            && matches!(
                symbols.get_type(*ty).unqualified(symbols),
                types::CompileType::List(_)
            )
    });
    let previous_pointer_warning = config.suppress_pointer_warning();
    if temp_var.name.starts_with('$') {
        config.set_suppress_pointer_warning(true);
    }
    let value = if let Some(ty) = array {
        match temp_var.initializer.0.into_kind() {
            Kind::Init {
                ref target,
                ref values,
            } if !values.is_empty()
                || !matches!(target, Some((out::TempType::Array { .. }, _))) =>
            {
                config.submit_error(
                    error::CompileError::IllegalUse(
                        IllegalUseError::ArrayInitializerRequiresBrackets,
                    ),
                    var_span,
                );
                Err(ElirError { span: var_span })
            }
            Kind::Array(values) => {
                build::declared_array(config, ty, values, var_span, symbols, ctxt)
            }
            kind => build::resolve_as(config, (Node::from_kind(kind), var_span), ty, symbols, ctxt),
        }
    } else if let Some(ty) = declared {
        build::resolve_as(config, temp_var.initializer, ty, symbols, ctxt)
    } else {
        build::resolve(config, temp_var.initializer, symbols, ctxt)
    };
    config.set_suppress_pointer_warning(previous_pointer_warning);
    let value = value.ok()?;
    let inferred = value.ty;
    if constant && (inferred.has_res(symbols) || declared.is_some_and(|ty| ty.has_res(symbols))) {
        config.submit_error(
            error::CompileError::IllegalUse(IllegalUseError::UnsupportedResourceOperation),
            var_span,
        );
        return None;
    }
    let ty = match (temp_var.ty.as_ref(), declared) {
        (_, Some(ty)) => ty,
        (Some((out::TempType::InferredResource, _)), None) => {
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
        (_, None) if inferred.is_empty() => {
            config.submit_error(
                error::CompileError::Resolve(error::ResolveError::MissingType),
                var_span,
            );
            return None;
        }
        (None, None) if inferred.is_resource(symbols) => {
            if !value.is_binding_reference() {
                config.submit_error(
                    error::CompileError::IllegalUse(IllegalUseError::ResourceRequiresOwner),
                    var_span,
                );
                return None;
            }
            let types::CompileType::Ref(reference) =
                symbols.get_type(inferred).unqualified(symbols)
            else {
                unreachable!()
            };
            let reference = reference.clone().borrowed(false);
            let name = reference.format(symbols);
            symbols.insert_type(name, types::CompileType::Ref(reference))
        }
        (_, None) => inferred,
    };
    let mutable_str = symbols.get_type(ty).is_mutable_str(symbols);
    let immutable_str = !mutable_str
        && matches!(
            symbols.get_type(ty).unqualified(symbols),
            types::CompileType::Str
        );
    let ty = ty.with_immutability(
        constant || immutable_str || temp_var.value_type != ValueType::Flex,
        symbols,
    );

    let initializer_type = ty.with_immutability(false, symbols);
    let (mut initializer, recipe) =
        build::prepare_binding(config, value, initializer_type, var_span, symbols).ok()?;
    initializer.target = Some(ty);
    let mut recipe = recipe;
    let constant_value = if constant {
        let can_defer = recipe.as_ref().is_some_and(|recipe| {
            (config.ctfe_worker() && ctxt.is_some())
                || (config.semantic_index().is_some() && !recipe.is_inline())
        });
        let data = recipe
            .take()
            .and_then(|recipe| recipe.evaluate(config, symbols, Some(var_span)));
        if config.is_poisoned() {
            return None;
        }
        if data.is_none() && !can_defer {
            config.submit_error(
                error::CompileError::IllegalUse(IllegalUseError::NonConstantInitializer),
                var_span,
            );
            return None;
        }
        if let Some(data) = &data {
            let value = match data {
                ConstantData::Scalar(literal) => {
                    let mut literal = literal.clone();
                    if matches!(
                        symbols.get_type(ty).unqualified(symbols),
                        types::CompileType::Enum(_)
                    ) {
                        literal.ty = initializer_type;
                    }
                    ExprResult::Const {
                        literal,
                        span: var_span,
                    }
                }
                value => ExprResult::ConstantData {
                    value: value.clone(),
                    span: var_span,
                },
            };
            initializer.source = OperandSource::Result {
                value,
                span: var_span,
            };
            initializer.transfer = None;
        }
        data
    } else {
        None
    };
    record_binding(
        config,
        &temp_var.name_span,
        ty,
        constant,
        mutable_str,
        symbols,
    );
    Some(VariableDeclaration {
        global_recipe: if ctxt.is_none() { recipe } else { None },
        binding: Arc::new(Binding {
            constant: BindingConstant::new(constant, constant_value),
            usage: super::BindingUsage::local(
                ctxt.is_some()
                    && temp_var.value_type == ValueType::Flex
                    && !temp_var.name.starts_with('$'),
            ),
            declaration_span: temp_var.name_span,
            name: temp_var.name,
            var_type: ty,
        }),
        initializer: Ok(initializer),
    })
}

fn record_binding(
    config: &Config,
    name_span: &out::Span,
    ty: TypeIndex,
    constant: bool,
    mutable_str: bool,
    symbols: &dyn SymbolLookup,
) {
    if let Some(index) = config.semantic_index() {
        index.push(ast::semantic::Occurrence {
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

impl super::StatementBuilder {
    pub(super) fn declare_operand(
        variable: Arc<Binding>,
        initializer: Result<crate::ast::linear::OperandInput, crate::ast::linear::ElirError>,
    ) -> Statement {
        match initializer {
            Ok(initializer) => Statement::VariableDecl(variable, initializer),
            Err(error) => Statement::LoweringError(error),
        }
    }
}
