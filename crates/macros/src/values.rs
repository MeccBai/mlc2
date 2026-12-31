//! Compile-time values used by reflection macros.
use super::*;
use mlc_semantic::ast::types::MacroType;
use std::rc::Rc;

#[derive(Clone)]
pub(crate) enum MacroValue {
    Args(MacroArgs),
    Count(u64),
    Bool(bool),
    Arg(Rc<TempUnitMember>),
    Name(String),
    Generic(Option<TempPath>),
    Type(Rc<TempUnitMember>),
    ConcreteType(Spanned<TempType>),
    Types(Vec<Spanned<TempType>>),
    Values(Vec<MetaLiteral>),
    Value(MetaLiteral),
    Literal(Spanned<TempExpr>),
    Str(String),
    Runtime,
}

#[derive(Clone)]
pub(crate) struct MetaLiteral {
    pub ty: Spanned<TempType>,
    pub literal: Spanned<TempExpr>,
}

#[derive(Clone)]
pub(crate) enum MacroArgs {
    Reflected(Vec<Rc<TempUnitMember>>),
    Variadic {
        caller: usize,
        arguments: Rc<[String]>,
        types: Rc<[Spanned<TempType>]>,
        ty: MacroType,
    },
}

impl MacroArgs {
    fn len(&self) -> usize {
        match self {
            Self::Reflected(fields) => fields.len(),
            Self::Variadic { arguments, .. } => arguments.len(),
        }
    }
}

impl MacroValue {
    fn member(self, name: &str, reflection: Option<&Reflection>) -> Result<Self, String> {
        match (self, name) {
            (Self::Types(types), "count") => Ok(Self::Count(types.len() as u64)),
            (Self::Values(values), "count") => Ok(Self::Count(values.len() as u64)),
            (Self::Values(values), "types") => Ok(Self::Types(
                values.into_iter().map(|value| value.ty).collect(),
            )),
            (Self::Value(value), "literal") => Ok(Self::Literal(value.literal)),
            (Self::Value(value), "type") => Ok(Self::ConcreteType(value.ty)),
            (Self::Args(args), "count") => Ok(Self::Count(args.len() as u64)),
            (Self::Args(MacroArgs::Variadic { types, .. }), "types") => {
                Ok(Self::Types(types.to_vec()))
            }
            (Self::Args(MacroArgs::Reflected(fields)), "types") => Ok(Self::Types(
                fields.iter().map(|field| field.ty.clone()).collect(),
            )),
            (Self::Arg(field), "type") => Ok(Self::Type(field)),
            (Self::Arg(field), "require") => Ok(Self::Generic(
                reflection.and_then(|r| r.requirement(&field)),
            )),
            (Self::Generic(path), "name") => Ok(Self::Name(
                path.and_then(|p| p.segments.last().cloned())
                    .unwrap_or_default(),
            )),
            (Self::Arg(field), "name") => Ok(Self::Name(field.name.clone())),
            (value, _) if value.meta_type().is_some() => {
                Err(format!("{} has no member {name}", value.type_name()))
            }
            _ => Ok(Self::Runtime),
        }
    }

    fn meta_type(&self) -> Option<MacroType> {
        Some(match self {
            Self::Args(MacroArgs::Variadic { ty, .. }) => ty.clone(),
            Self::Args(MacroArgs::Reflected(_)) => MacroType::Args(None),
            Self::Arg(_) => MacroType::Arg(None),
            Self::Type(_) | Self::ConcreteType(_) => MacroType::Type,
            Self::Types(_) => MacroType::Types,
            Self::Values(_) => MacroType::Values,
            Self::Value(_) => MacroType::Value,
            Self::Generic(_) => MacroType::Generic,
            Self::Name(_) => MacroType::Name,
            Self::Str(_) | Self::Bool(_) | Self::Count(_) | Self::Runtime | Self::Literal(_) => {
                return None;
            }
        })
    }

    pub(crate) fn expected(&self, ty: &str, operation: &str) -> String {
        format!("{operation}: expected {ty}, found {}", self.type_name())
    }

    fn type_name(&self) -> String {
        self.meta_type().map_or_else(
            || match self {
                Self::Str(_) => "const str".into(),
                Self::Count(_) => "u64".into(),
                Self::Bool(_) => "bool".into(),
                _ => "a non-macro expression".into(),
            },
            |ty| ty.to_string(),
        )
    }
}

pub(crate) struct Evaluator<'a> {
    pub loop_values: &'a HashMap<String, MacroValue>,
    pub aliases: &'a Aliases<'a>,
    pub generic_names: &'a HashSet<String>,
    pub module: &'a str,
    pub calls: &'a HashMap<String, Vec<TempInterfaceSymbol>>,
    pub units: &'a HashMap<String, TempUnit>,
    pub enums: &'a HashMap<String, TempEnum>,
    pub reflection: Option<&'a Reflection>,
    pub pack: Option<(&'a str, &'a MacroArgs)>,
    pub constants: &'a HashMap<String, Spanned<TempExpr>>,
}

impl Evaluator<'_> {
    fn test_type(&self, operation: &str, ty: &TempType) -> Result<bool, String> {
        let kind = match ty {
            TempType::Projection(..) => {
                return Err(format!(
                    "Associated type {} requires type resolution before std::meta::{operation}",
                    ty.dump()
                ));
            }
            TempType::Associated(_, inner) => return self.test_type(operation, &inner.0),
            TempType::Resource { inner }
                if !matches!(inner.0, TempType::Reference { .. })
                    && !matches!(&inner.0, TempType::Generic {base,..} if base.segments == ["Mem"]) =>
            {
                ""
            }
            TempType::Reference { .. } | TempType::Resource { .. } => "is_ref",
            TempType::Function { .. } => "is_func",
            TempType::Path(path) | TempType::Generic { base: path, .. } => {
                let (key, _) = self.aliases.resolve(self.module, path)?;
                if self.enums.contains_key(&key) {
                    "is_enum"
                } else if let Some(unit) = self.units.get(&key) {
                    if unit.is_union { "is_union" } else { "is_unit" }
                } else if let Some(name) = key
                    .strip_prefix(&format!("{}::", self.module))
                    .or_else(|| (!key.contains("::")).then_some(key.as_str()))
                {
                    match name {
                        "bool" | "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64"
                        | "f32" | "f64" => "is_base",
                        "str" => "",
                        _ => return Err(format!("Unknown type in std::meta::{operation}: {key}")),
                    }
                } else {
                    return Err(format!("Unknown type in std::meta::{operation}: {key}"));
                }
            }
            TempType::InferredResource => {
                return Err("Type predicate requires an explicit resource type".into());
            }
            TempType::Array { .. }
            | TempType::MetaArray { .. }
            | TempType::ConstArgument(_)
            | TempType::ConstStr
            | TempType::MutableStr => "",
        };
        Ok(kind == operation)
    }

    pub(crate) fn array_length(&self, expression: &Spanned<TempExpr>) -> Result<usize, String> {
        let value = immediate(expression, self.constants, true)?;
        if let TempExpr::Literal {
            kind: TempLiteralKind::Integer,
            text,
        } = &value.0
        {
            return text
                .parse()
                .map_err(|_| "Array length exceeds usize".into());
        }
        match self.evaluate(value, 0)? {
            MacroValue::Count(length) => {
                usize::try_from(length).map_err(|_| "Array length exceeds usize".into())
            }
            _ => Err("Array length must be a compile-time integer in this macro".into()),
        }
    }

    pub(crate) fn query_type(
        &self,
        callee: &TempCallee,
        args: &[Spanned<TempExpr>],
        depth: usize,
    ) -> Result<Spanned<TempType>, String> {
        let mut ty = match (callee, args) {
            (TempCallee::GenericPath { args, .. }, []) if args.len() == 1 => args[0].clone(),
            (TempCallee::Expr(_), [argument]) => self.type_value(argument, depth)?,
            _ => {
                return Err(
                    "Expected one explicit type argument or one std::meta::Type value".into(),
                );
            }
        };
        if let Some(reflection) = self.reflection {
            reflection.substitute_type(&mut ty);
        }
        Ok(ty)
    }

    pub(crate) fn type_value(
        &self,
        argument: &Spanned<TempExpr>,
        depth: usize,
    ) -> Result<Spanned<TempType>, String> {
        let value = self.evaluate(argument, depth + 1)?;
        match value {
            MacroValue::Type(field) => {
                let mut ty = field.ty.clone();
                if let Some(reflection) = self.reflection {
                    reflection.substitute_type(&mut ty);
                }
                Ok(ty)
            }
            MacroValue::ConcreteType(ty) => Ok(ty),
            value => Err(value.expected("std::meta::Type", "type metadata query")),
        }
    }

    pub(crate) fn requirement(&self, expression: &Spanned<TempExpr>) -> Result<TempPath, String> {
        match self.evaluate(expression, 0)? {
            MacroValue::Generic(Some(path)) => Ok(path),
            MacroValue::Generic(None) => Err("Argument has no declared generic constraint".into()),
            _ => match &expression.0 {
                TempExpr::Path(path) => Ok(path.clone()),
                _ => Err("Expected a generic constraint".into()),
            },
        }
    }

    // Macro evaluation precedes symbol construction. Match the syntax of
    // the supplied arguments, then use the ordinary syntax substitution pass.
    fn bind_input<'a>(
        pattern: &'a TempType,
        actual: &'a TempType,
        parameters: &'a [TempGenericParam],
        bindings: &mut HashMap<&'a str, &'a TempType>,
    ) -> Result<(), String> {
        use TempType::*;
        match (pattern, actual) {
            (Path(p), _)
                if p.segments.len() == 1 && parameters.iter().any(|g| g.name == p.segments[0]) =>
            {
                let entry = bindings.entry(&p.segments[0]).or_insert(actual);
                if entry.dump() == actual.dump() {
                    return Ok(());
                }
            }
            (Generic { base: a, args: xs }, Generic { base: b, args: ys })
                if a == b && xs.len() == ys.len() =>
            {
                for (x, y) in xs.iter().zip(ys) {
                    Self::bind_input(&x.0, &y.0, parameters, bindings)?;
                }
                return Ok(());
            }
            (
                Reference {
                    inner: x,
                    mutable: a,
                },
                Reference {
                    inner: y,
                    mutable: b,
                },
            ) if a == b => return Self::bind_input(&x.0, &y.0, parameters, bindings),
            (
                Array {
                    element: x,
                    length: a,
                },
                Array {
                    element: y,
                    length: b,
                },
            ) if a == b => return Self::bind_input(&x.0, &y.0, parameters, bindings),
            (Resource { inner: x }, Resource { inner: y }) => {
                return Self::bind_input(&x.0, &y.0, parameters, bindings);
            }
            _ if pattern.dump() == actual.dump() => return Ok(()),
            _ => {}
        }
        Err("Call argument type mismatch".into())
    }

    fn callable(
        &self,
        callee: &TempCallee,
        args: &[Spanned<TempExpr>],
        depth: usize,
    ) -> Result<MacroValue, String> {
        let mut types = match (callee, args) {
            (TempCallee::GenericPath { args, .. }, []) => args.clone(),
            _ => vec![self.query_type(callee, args, depth)?],
        };
        if let Some(r) = self.reflection {
            for t in &mut types {
                r.substitute_type(t)
            }
        }
        let Some(((ty, _), extra)) = types.split_first() else {
            return Err("Expected a callable type".into());
        };
        let inputs = intrinsic(callee) == Some("args_of");
        let (params, ret) = match ty {
            TempType::Function {
                params,
                returns,
                variadic: false,
                ..
            } if !inputs || extra.is_empty() => {
                if !inputs {
                    if extra.len() != params.len() {
                        return Err(format!(
                            "Callable argument count mismatch: expected {}, found {}",
                            params.len(),
                            extra.len()
                        ));
                    }
                    for (i, (param, arg)) in params.iter().zip(extra).enumerate() {
                        let expected = param.0.dump();
                        let found = arg.0.dump();
                        if expected != found {
                            return Err(format!(
                                "Callable argument {} type mismatch: expected {expected}, found {found}",
                                i + 1
                            ));
                        }
                    }
                }
                (params.clone(), returns.as_deref().cloned())
            }
            TempType::Path(path) | TempType::Generic { base: path, .. } => {
                let (key, _) = self.aliases.resolve(self.module, path)?;
                let Some([method]) = self.calls.get(&key).map(Vec::as_slice) else {
                    return Err("Expected a unique Call operator".into());
                };
                let owner = match ty {
                    TempType::Generic { args, .. } => args.as_slice(),
                    _ => &[],
                };
                if method.owner_args.len() != owner.len() {
                    return Err("Missing Call owner type arguments".into());
                }
                let mut bindings = HashMap::new();
                for ((formal, _), (actual, _)) in method.owner_args.iter().zip(owner) {
                    if let TempType::Path(p) = formal
                        && let [n] = p.segments.as_slice()
                    {
                        bindings.insert(n.as_str(), actual);
                    } else if formal != actual {
                        return Err("Call owner type mismatch".into());
                    }
                }
                let missing = method
                    .generics
                    .iter()
                    .filter(|p| !bindings.contains_key(p.name.as_str()))
                    .collect::<Vec<_>>();
                if !inputs {
                    if method.params.len() != extra.len() {
                        return Err("Call argument count mismatch".into());
                    }
                    for (param, (actual, _)) in method.params.iter().zip(extra) {
                        let (pattern, _) =
                            param.ty.as_ref().ok_or("Expected a fixed Call signature")?;
                        Self::bind_input(pattern, actual, &method.generics, &mut bindings)?;
                    }
                    if missing
                        .iter()
                        .any(|p| !bindings.contains_key(p.name.as_str()))
                    {
                        return Err("Cannot infer Call method type arguments".into());
                    }
                } else if missing.len() != extra.len() {
                    return Err(
                        "Call requires a unique signature with all method type arguments supplied"
                            .into(),
                    );
                }
                if inputs {
                    for (p, (t, _)) in missing.into_iter().zip(extra) {
                        bindings.insert(p.name.as_str(), t);
                    }
                }
                let subst = |mut t: Spanned<TempType>| {
                    super::substitute_type(&mut t, &|n| bindings.get(n).copied());
                    t
                };
                let params = method
                    .params
                    .iter()
                    .map(|p| p.ty.clone().map(subst))
                    .collect::<Option<Vec<_>>>()
                    .ok_or("Expected a fixed Call signature")?;
                (params, method.return_type.clone().map(subst))
            }
            _ => return Err("Expected a fixed function pointer or Call operator".into()),
        };
        if intrinsic(callee) == Some("args_of") {
            Ok(MacroValue::Types(params))
        } else {
            Ok(ret
                .map(MacroValue::ConcreteType)
                .unwrap_or_else(|| MacroValue::Types(vec![])))
        }
    }

    pub(crate) fn evaluate(
        &self,
        expression: &Spanned<TempExpr>,
        depth: usize,
    ) -> Result<MacroValue, String> {
        if depth >= 64 {
            return Err("Macro value resolution exceeded 64 nested expressions".into());
        }
        match &expression.0 {
            TempExpr::Group(inner) => self.evaluate(inner, depth + 1),
            TempExpr::Binary {
                operands,
                operators,
            } if matches!(
                operators.as_slice(),
                [mlc_syntax::operators::Operator::Equal
                    | mlc_syntax::operators::Operator::NotEqual
                    | mlc_syntax::operators::Operator::Less
                    | mlc_syntax::operators::Operator::LessOrEqual
                    | mlc_syntax::operators::Operator::Greater
                    | mlc_syntax::operators::Operator::GreaterOrEqual]
            ) =>
            {
                use mlc_syntax::operators::Operator::*;
                let [left, right] = operands.as_slice() else {
                    return Ok(MacroValue::Runtime);
                };
                let left_value = self.evaluate(left, depth + 1)?;
                let right_value = self.evaluate(right, depth + 1)?;
                if !matches!(left_value, MacroValue::Count(_))
                    && !matches!(right_value, MacroValue::Count(_))
                {
                    return Ok(MacroValue::Runtime);
                }
                let number = |value, expression: &Spanned<TempExpr>| match (value, &expression.0) {
                    (MacroValue::Count(n), _) => Some(i128::from(n)),
                    (
                        _,
                        TempExpr::Literal {
                            kind: TempLiteralKind::Integer,
                            text,
                        },
                    ) => text.parse().ok(),
                    _ => None,
                };
                let (Some(a), Some(b)) = (number(left_value, left), number(right_value, right))
                else {
                    return Ok(MacroValue::Runtime);
                };
                Ok(MacroValue::Bool(match operators[0] {
                    Equal => a == b,
                    NotEqual => a != b,
                    Less => a < b,
                    LessOrEqual => a <= b,
                    Greater => a > b,
                    GreaterOrEqual => a >= b,
                    _ => unreachable!(),
                }))
            }
            TempExpr::Binary {
                operands,
                operators,
            } if operators.as_slice() == [mlc_syntax::operators::Operator::Index] => {
                let [collection, _] = operands.as_slice() else {
                    return Ok(MacroValue::Runtime);
                };
                let collection = self.evaluate(collection, depth + 1)?;
                if matches!(
                    collection,
                    MacroValue::Args(_) | MacroValue::Types(_) | MacroValue::Values(_)
                ) {
                    return Err("Macro sequences cannot be indexed; use static for".into());
                }
                Ok(MacroValue::Runtime)
            }
            TempExpr::Path(path) => {
                if let [name] = path.segments.as_slice() {
                    if let Some(value) = self.loop_values.get(name) {
                        return Ok(value.clone());
                    }
                    if let Some((_, args)) = self.pack.filter(|(pack, _)| *pack == name) {
                        return Ok(MacroValue::Args(args.clone()));
                    }
                    if let Some(value) = self.constants.get(name) {
                        return self.evaluate(value, depth + 1);
                    }
                }
                let name = path.segments.join("::");
                let qualified = if path.segments.len() == 1 {
                    format!("{}::{name}", self.module)
                } else {
                    name
                };
                if self.generic_names.contains(&qualified) {
                    return Ok(MacroValue::Generic(Some(path.clone())));
                }
                Ok(MacroValue::Runtime)
            }
            TempExpr::Member {
                base,
                name,
                indirect: false,
                ..
            } => {
                let value = self.evaluate(base, depth + 1)?;
                value.member(name, self.reflection)
            }
            TempExpr::Literal {
                kind: TempLiteralKind::String,
                text,
            } => mlc_syntax::string_literal::decode(text)
                .map(MacroValue::Str)
                .ok_or_else(|| "Invalid string literal in macro expression".into()),
            TempExpr::Call { callee, args }
                if matches!(intrinsic(callee), Some("args_of" | "return_of")) =>
            {
                self.callable(callee, args, depth + 1)
            }
            TempExpr::Call { callee, args } if intrinsic(callee).is_some_and(is_type_predicate) => {
                let operation = intrinsic(callee).unwrap();
                let ty = self.query_type(callee, args, depth + 1)?;
                Ok(MacroValue::Bool(self.test_type(operation, &ty.0)?))
            }
            TempExpr::Call { callee, args }
                if matches!(
                    intrinsic(callee),
                    Some("members_of" | "options_of" | "variants_of" | "type_name")
                ) =>
            {
                let ty = self.query_type(callee, args, depth + 1)?;
                let operation = intrinsic(callee).unwrap();
                if operation == "type_name" {
                    return Ok(MacroValue::Str(ty.0.dump()));
                }
                let path = match &ty.0 {
                    TempType::Path(path) | TempType::Generic { base: path, .. } => path,
                    _ => return Err(format!("std::meta::{operation} requires a named type")),
                };
                let (key, _) = self.aliases.resolve(self.module, path)?;
                if operation == "variants_of" {
                    let union = self
                        .units
                        .get(&key)
                        .filter(|unit| unit.is_union)
                        .ok_or_else(|| {
                            format!(
                                "std::meta::variants_of requires a Union, found {}",
                                ty.0.dump()
                            )
                        })?;
                    let args = match &ty.0 {
                        TempType::Generic { args, .. } => args.as_slice(),
                        _ => &[],
                    };
                    if union.generics.len() != args.len() {
                        return Err(format!(
                            "std::meta::variants_of requires a concrete Union, found {}",
                            ty.0.dump()
                        ));
                    }
                    let mut variants = Vec::with_capacity(union.members.len());
                    for member in &union.members {
                        let mut variant = member.ty.clone();
                        super::substitute_type(&mut variant, &|name| {
                            union
                                .generics
                                .iter()
                                .zip(args)
                                .find_map(|(parameter, argument)| {
                                    (parameter.name == name).then_some(&argument.0)
                                })
                        });
                        variants.push(variant);
                    }
                    return Ok(MacroValue::Types(variants));
                }
                if operation == "members_of" {
                    if key == "std::meta::Tuple"
                        && let TempType::Generic { args, .. } = &ty.0
                    {
                        let fields = args
                            .iter()
                            .enumerate()
                            .map(|(i, arg)| {
                                Rc::new(TempUnitMember {
                                    attributes: vec![],
                                    name: format!("_{i}"),
                                    name_span: arg.1,
                                    ty: arg.clone(),
                                    public: true,
                                })
                            })
                            .collect();
                        return Ok(MacroValue::Args(MacroArgs::Reflected(fields)));
                    }
                    if let Some(fields) = self
                        .reflection
                        .filter(|reflection| reflection.receiver_type.0 == ty.0)
                        .and_then(|reflection| reflection.fields.clone())
                    {
                        return Ok(MacroValue::Args(MacroArgs::Reflected(fields)));
                    }
                    let fields = self
                        .units
                        .get(&key)
                        .filter(|unit| !unit.is_union)
                        .map(|unit| unit.members.iter().cloned().map(Rc::new).collect())
                        .ok_or_else(|| {
                            format!(
                                "std::meta::members_of requires a Unit, found {}",
                                ty.0.dump()
                            )
                        })?;
                    return Ok(MacroValue::Args(MacroArgs::Reflected(fields)));
                }
                let enumeration = self.enums.get(&key).ok_or_else(|| {
                    format!(
                        "std::meta::options_of requires an enum, found {}",
                        ty.0.dump()
                    )
                })?;
                let values = enumeration
                    .variants
                    .iter()
                    .map(|(name, _)| {
                        let mut variant = super::path(&key);
                        variant.segments.push(name.clone());
                        MetaLiteral {
                            ty: ty.clone(),
                            literal: (TempExpr::Path(variant), expression.1),
                        }
                    })
                    .collect();
                Ok(MacroValue::Values(values))
            }
            TempExpr::Call {
                callee: TempCallee::Expr(callee),
                args,
            } if matches!(&callee.0, TempExpr::Path(path) if path.segments == ["str", "len"]) => {
                match args.as_slice() {
                    [argument] => match self.evaluate(argument, depth + 1)? {
                        MacroValue::Str(value) => Ok(MacroValue::Count(value.len() as u64)),
                        _ => Ok(MacroValue::Runtime),
                    },
                    _ => Ok(MacroValue::Runtime),
                }
            }
            TempExpr::Call { callee, args }
                if matches!(intrinsic(callee), Some("str" | "name")) =>
            {
                let operation = intrinsic(callee).unwrap();
                let [argument] = args.as_slice() else {
                    return Err(format!("std::meta::{operation} expects one argument"));
                };
                let value = self.evaluate(argument, depth + 1)?;
                match (operation, value) {
                    ("str", MacroValue::Name(name)) => Ok(MacroValue::Str(name)),
                    ("name", MacroValue::Str(name)) => Ok(MacroValue::Name(name)),
                    ("str", value) => Err(value.expected("std::meta::Name", "std::meta::str")),
                    (_, value) => Err(value.expected("const str", "std::meta::name")),
                }
            }
            _ => Ok(MacroValue::Runtime),
        }
    }
}
