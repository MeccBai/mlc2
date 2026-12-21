use super::*;

pub fn reflection_bindings(scope: &TempScope, result: &mut Vec<(Span, Spanned<String>)>) {
    for (statement, span) in &scope.statements {
        match statement {
            TempStmt::MacroFor {
                binding,
                sequence,
                scope,
            } => {
                if matches!(&sequence.0, TempExpr::Call { callee: TempCallee::GenericPath { path, .. }, .. } if path.segments == ["std", "meta", "members_of"])
                {
                    result.push((*span, binding.clone()));
                }
                reflection_bindings(scope, result);
            }
            TempStmt::Anonymous(scope)
            | TempStmt::Environment { scope, .. }
            | TempStmt::While { scope, .. }
            | TempStmt::For { scope, .. } => reflection_bindings(scope, result),
            TempStmt::If {
                then_scope,
                else_scope,
                ..
            } => {
                reflection_bindings(then_scope, result);
                if let Some(scope) = else_scope {
                    reflection_bindings(scope, result);
                }
            }
            TempStmt::Match { branches, .. } => {
                for (_, scope) in branches {
                    reflection_bindings(scope, result);
                }
            }
            TempStmt::VariantMatch { branches, .. } => {
                for (_, scope) in branches {
                    reflection_bindings(scope, result);
                }
            }
            _ => {}
        }
    }
}

pub fn reflection_signature(path: &str) -> Option<&'static str> {
    match path {
        "std::meta::is_enum" => Some("is_enum<T>() / is_enum(type: std::meta::Type) -> bool"),
        "std::meta::is_unit" => Some("is_unit<T>() / is_unit(type: std::meta::Type) -> bool"),
        "std::meta::is_union" => Some("is_union<T>() / is_union(type: std::meta::Type) -> bool"),
        "std::meta::is_base" => Some("is_base<T>() / is_base(type: std::meta::Type) -> bool"),
        "std::meta::is_ref" => Some("is_ref<T>() / is_ref(type: std::meta::Type) -> bool"),
        "std::meta::is_func" => Some("is_func<T>() / is_func(type: std::meta::Type) -> bool"),
        "std::meta::return_of" => Some("return_of<F, ...>() -> std::meta::Type"),
        "std::meta::args_of" => Some("args_of<F, ...>() -> std::meta::Types"),
        "std::meta::members_of" => {
            Some("members_of<T>() / members_of(type: std::meta::Type) -> std::meta::Args")
        }
        "std::meta::type_name" => {
            Some("type_name<T>() / type_name(type: std::meta::Type) -> const str")
        }
        "std::meta::options_of" => {
            Some("options_of<T>() / options_of(type: std::meta::Type) -> std::meta::Values")
        }
        "std::meta::variants_of" => {
            Some("variants_of<T>() / variants_of(type: std::meta::Type) -> std::meta::Types")
        }
        "std::meta::insert" => {
            Some("insert<T>(literal) / insert(type: std::meta::Type, literal) -> T")
        }
        "std::meta::value_check" => {
            Some("value_check<T>(literal) / value_check(type: std::meta::Type, literal) -> bool")
        }
        "std::meta::contain" => {
            Some("func contain(left: std::meta::Generic, right: std::meta::Generic) -> bool")
        }
        "std::meta::require_check" => Some(
            "func require_check(type: std::meta::Type, requirement: std::meta::Generic) -> bool",
        ),
        "std::meta::require_ref_check" => Some(
            "func require_ref_check(type: std::meta::Type, requirement: std::meta::Generic) -> bool",
        ),
        "std::meta::auto_call" => Some("auto_call(arg: std::meta::Arg, method)"),
        "std::meta::assert" => Some("func assert(condition: bool)"),
        "std::meta::str" => Some("func str(name: std::meta::Name) -> const str"),
        "std::meta::name" => Some("func name(text: const str) -> std::meta::Name"),
        "std::meta::replace" => Some("replace(name) or replace(value.literal)"),
        _ => None,
    }
}
