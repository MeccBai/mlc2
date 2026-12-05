use super::*;

pub(super) fn source(
    value: &Expression,
    symbols: &dyn Resolution,
    bindings: &mut Bindings,
) -> Result<String, String> {
    Ok(match value {
        Expression::ConstValueE(value, ..) => {
            if value.ty.is_empty() {
                "null".into()
            } else {
                match symbols.get_type(value.ty).unqualified() {
                    CompileType::Base(base) if base.data_type() == DataType::Boolean => {
                        value.value.clone()
                    }
                    CompileType::Base(base) => {
                        let mut literal = value.value.clone();
                        if base.data_type() == DataType::Float && !literal.contains(['.', 'e', 'E'])
                        {
                            literal.push_str(".0");
                        }
                        format!("cast<{}>({literal})", base.name())
                    }
                    CompileType::Enum(enumeration) => {
                        let i: usize = value.value.parse().map_err(|_| "Invalid constant enum")?;
                        format!(
                            "{}::{}",
                            enumeration.name,
                            enumeration.variants.get(i).ok_or("Invalid enum ordinal")?
                        )
                    }
                    _ => return Err(
                        "Pointer constant arguments must be constructed inside the const function"
                            .into(),
                    ),
                }
            }
        }
        Expression::VarValueE(variable, ..) if variable.constant => {
            source(&variable.init_val, symbols, bindings)?
        }
        Expression::InitListE(InitialList::String { value }, ..) => quote(value),
        Expression::InitListE(InitialList::Array { ty, values }, ..) if values.is_empty() => {
            format!("{}{{}}", type_source(*ty, symbols))
        }
        Expression::InitListE(InitialList::Array { values, .. }, ..) => format!(
            "[{}]",
            values
                .iter()
                .map(|v| source(v, symbols, bindings))
                .collect::<Result<Vec<_>, _>>()?
                .join(",")
        ),
        Expression::InitListE(
            InitialList::List {
                onwer: Some(owner),
                values,
            },
            ..,
        ) => format!(
            "{}{{{}}}",
            type_source(*owner, symbols),
            values
                .iter()
                .map(|v| source(v, symbols, bindings))
                .collect::<Result<Vec<_>, _>>()?
                .join(",")
        ),
        Expression::FuncCallE(call, ..) if call.callee.is_none() => {
            let EnumBool::False(i) = call.func else {
                return Err("Cannot serialize an interface call".into());
            };
            let function = symbols.get_function_regular(i);
            let name = match function.builtin() {
                Some(ast::builtins::Builtin::Cast) => {
                    format!("cast<{}>", type_source(function.ret_type.unwrap(), symbols))
                }
                Some(ast::builtins::Builtin::ConstCStr) => "const_c_str".into(),
                Some(ast::builtins::Builtin::StrLen) => "str::len".into(),
                Some(ast::builtins::Builtin::StrFirstByte) => "str::first_byte".into(),
                Some(ast::builtins::Builtin::StrAsPtr) => "str::as_ptr".into(),
                _ => function.name.clone(),
            };
            format!(
                "{name}({})",
                call.args
                    .iter()
                    .map(|v| source(v, symbols, bindings))
                    .collect::<Result<Vec<_>, _>>()?
                    .join(",")
            )
        }
        Expression::CompositeE(value, ..) => {
            let mut values = value
                .members
                .iter()
                .map(|v| source(&v.clone().to_expression(), symbols, bindings));
            let mut text = values.next().ok_or("Empty constant expression")??;
            for (operator, value) in value.operators.iter().zip(values) {
                text.push_str(binary_operator(operator)?);
                text.push_str(&value?);
            }
            format!("({text})")
        }
        Expression::UnaryExprE(
            ast::expression::UnaryExpr::Access(ast::expression::Access::Member {
                base,
                indirect,
                name,
            }),
            ..,
        ) => {
            format!(
                "({}){}{name}",
                source(&base.clone().to_expression(), symbols, bindings)?,
                if *indirect { "->" } else { "." }
            )
        }
        Expression::UnaryExprE(
            ast::expression::UnaryExpr::Access(ast::expression::Access::Index { base, index }),
            ..,
        ) => {
            let base = source(base, symbols, bindings)?;
            format!("({base})[{}]", source(index, symbols, bindings)?)
        }
        Expression::UnaryExprE(ast::expression::UnaryExpr::Operator { op, value }, ..) => {
            use mlc_syntax::operators::Operator;
            let operator = match op {
                Operator::AddressOf => "@",
                Operator::MutOf => "@mut ",
                Operator::Dereference => "$",
                Operator::Negate => "-",
                Operator::LogicalNot => "!",
                Operator::BitNot => "~",
                _ => return Err("Unsupported constant argument operator".into()),
            };
            if matches!(op, Operator::AddressOf | Operator::MutOf) {
                format!(
                    "{operator}{}",
                    source_place(&value.clone().to_expression(), symbols, bindings)?
                )
            } else {
                format!(
                    "{operator}({})",
                    source(&value.clone().to_expression(), symbols, bindings)?
                )
            }
        }
        _ => return Err("The compile-time argument did not reduce to a serializable value".into()),
    })
}
pub(super) fn expression(
    ty: TypeIndex,
    value: &Value,
    symbols: &dyn Resolution,
) -> Result<Expression, String> {
    let span = (0..0).into();
    Ok(match symbols.get_type(ty).unqualified() {
        CompileType::Str => Expression::InitListE(
            InitialList::String {
                value: value.as_str().ok_or("Invalid string result")?.into(),
            },
            span,
        ),
        CompileType::List(list) => Expression::InitListE(
            InitialList::Array {
                ty,
                values: value
                    .as_array()
                    .ok_or("Invalid array result")?
                    .iter()
                    .map(|v| expression(list.element_type, v, symbols))
                    .collect::<Result<_, _>>()?,
            },
            span,
        ),
        CompileType::Unit(unit) => Expression::InitListE(
            InitialList::List {
                onwer: Some(ty),
                values: unit
                    .members
                    .iter()
                    .zip(value.as_array().ok_or("Invalid unit result")?)
                    .map(|(m, v)| expression(m.member_type, v, symbols))
                    .collect::<Result<_, _>>()?,
            },
            span,
        ),
        _ => Expression::ConstValueE(
            ConstValue {
                ty,
                value: value.as_str().ok_or("Invalid scalar result")?.into(),
            },
            span,
        ),
    })
}

fn quote(value: &str) -> String {
    let mut text = String::from("\"");
    for c in value.chars() {
        match c {
            '\0' => text.push_str("\\0"),
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            '\\' => text.push_str("\\\\"),
            '"' => text.push_str("\\\""),
            _ => text.push(c),
        }
    }
    text.push('"');
    text
}

pub(super) fn type_source(ty: TypeIndex, symbols: &dyn Resolution) -> String {
    syntax_name(&symbols.get_type(ty).unqualified().format(symbols))
}
pub(super) fn syntax_name(name: &str) -> String {
    let mut out = String::new();
    let chars: Vec<_> = name.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let mut j = i + 1;
        while j < chars.len() && chars[j].is_ascii_digit() {
            j += 1;
        }
        out.push(if *c == ',' && j > i + 1 && chars.get(j) == Some(&']') {
            ':'
        } else {
            *c
        });
    }
    out
}

#[derive(Default)]
pub(super) struct Bindings {
    pub(super) statements: Vec<String>,
    places: HashMap<usize, String>,
}
fn source_place(
    value: &Expression,
    symbols: &dyn Resolution,
    bindings: &mut Bindings,
) -> Result<String, String> {
    use ast::expression::{Access, UnaryExpr};
    match value {
        Expression::UnaryExprE(
            UnaryExpr::Access(Access::Member {
                base,
                indirect,
                name,
            }),
            ..,
        ) => {
            let base = source_place(&base.clone().to_expression(), symbols, bindings)?;
            return Ok(format!(
                "{base}{}{name}",
                if *indirect { "->" } else { "." }
            ));
        }
        Expression::UnaryExprE(UnaryExpr::Access(Access::Index { base, index }), ..) => {
            let base = source_place(base, symbols, bindings)?;
            return Ok(format!("{base}[{}]", source(index, symbols, bindings)?));
        }
        Expression::UnaryExprE(
            UnaryExpr::Operator {
                op: mlc_syntax::operators::Operator::Dereference,
                value,
            },
            ..,
        ) => {
            return Ok(format!(
                "$({})",
                source(&value.clone().to_expression(), symbols, bindings)?
            ));
        }
        _ => (),
    }
    let identity = match value {
        Expression::VarValueE(variable, ..) => Some(std::rc::Rc::as_ptr(variable) as usize),
        _ => None,
    };
    if let Some(name) = identity.and_then(|key| bindings.places.get(&key)) {
        return Ok(name.clone());
    }
    let value = source(value, symbols, bindings)?;
    let name = format!("__mlc_ctfe_arg{}", bindings.statements.len());
    bindings.statements.push(format!("var {name}={value};"));
    if let Some(key) = identity {
        bindings.places.insert(key, name.clone());
    }
    Ok(name)
}

fn binary_operator(operator: &mlc_syntax::operators::Operator) -> Result<&'static str, String> {
    use mlc_syntax::operators::Operator::*;
    Ok(match operator {
        Add => " + ",
        Subtract => " - ",
        Multiply => " * ",
        Divide => " / ",
        Remainder => " % ",
        ShiftLeft => " << ",
        ShiftRight => " >> ",
        Equal => " == ",
        NotEqual => " != ",
        Less => " < ",
        LessOrEqual => " <= ",
        Greater => " > ",
        GreaterOrEqual => " >= ",
        BitAnd => " & ",
        BitOr => " | ",
        BitXor => " ^ ",
        LogicalAnd => " && ",
        LogicalOr => " || ",
        _ => return Err("Unsupported constant binary operator".into()),
    })
}
