//! Driver arguments run before declaration resolution. Evaluate only literal
//! expressions with no calls, symbols, memory accesses or implicit execution.
use mlc_core::{
    ast::types::{BaseType, CompileType, base_type::DataType},
    constant_eval::{checked_integer, float_operation, scalar::wrap},
};
use mlc_syntax::{
    operators::Operator,
    parser::out::{TempExpr, TempLiteralKind},
    string_literal,
};

use crate::plan::{BuildPlan, Target, TargetInput};
use mlc_syntax::parser::out::{TempGlobalStmt as Item, TempType};
use std::collections::{HashMap, HashSet};

/// Arrays and units have no padding or length prefix. Enums carry a
/// variant index, never the native storage of their discriminant.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Type {
    Atom(String),
    Array(Box<Type>, usize),
    Unit(String, Vec<Type>),
    Enum(String, Vec<String>),
    Reflection(String),
}
impl Type {
    pub fn name(&self) -> String {
        match self {
            Self::Atom(s) | Self::Unit(s, _) | Self::Enum(s, _) => s.clone(),
            Self::Reflection(s) => format!("std::reflection::{s}"),
            Self::Array(t, n) => format!("[{}:{n}]", t.name()),
        }
    }
}

pub fn schema(plan: &BuildPlan, ty: &TempType) -> Result<Type, String> {
    Schema {
        plan,
        active: HashSet::new(),
    }
    .resolve(&plan.targets[plan.entry.0], ty, &HashMap::new(), true)
}

struct Schema<'a> {
    plan: &'a BuildPlan,
    active: HashSet<String>,
}
impl Schema<'_> {
    fn resolve(
        &mut self,
        owner: &Target,
        ty: &TempType,
        bindings: &HashMap<String, Type>,
        top: bool,
    ) -> Result<Type, String> {
        let (path, args) = match ty {
            TempType::Associated(_, inner) => return self.resolve(owner, &inner.0, bindings, top),
            TempType::Path(p) => (p, &[][..]),
            TempType::Generic { base, args } => (base, args.as_slice()),
            TempType::Array { element, length } => {
                return Ok(Type::Array(
                    Box::new(self.resolve(owner, &element.0, bindings, false)?),
                    *length,
                ));
            }
            TempType::Reference { .. } | TempType::Function { .. } => {
                return Err("Driver inputs cannot contain pointers".into());
            }
            _ => return Err(format!("Unsupported Driver input type {}", ty.dump())),
        };
        let raw = path.segments.join("::");
        if args.is_empty() {
            if let Some(t) = bindings.get(&raw) {
                return Ok(t.clone());
            }
            if raw == "str" || base(&raw).is_some() {
                return Ok(Type::Atom(raw));
            }
        }
        let key = if path.segments.len() == 1 {
            format!("{}::{raw}", owner.module_name)
        } else {
            raw.clone()
        };
        let declared = owner.usings.get(&key).unwrap_or(&key);
        let resolved = declared
            .rsplit_once("::")
            .and_then(|(ns, _)| self.plan.targets.iter().find(|t| t.module_name == ns))
            .and_then(|t| t.usings.get(declared))
            .unwrap_or(declared);
        if args.is_empty() {
            if resolved == "str" || base(resolved).is_some() {
                return Ok(Type::Atom(resolved.clone()));
            }
            if let Some(short) = resolved.strip_prefix("std::reflection::") {
                if !top
                    || !matches!(
                        short,
                        "Unit"
                            | "Enum"
                            | "Union"
                            | "Function"
                            | "Interface"
                            | "Generic"
                            | "Resource"
                            | "Using"
                            | "Global"
                    )
                {
                    return Err(format!("Invalid Driver reflection input {resolved}"));
                }
                return Ok(Type::Reflection(short.into()));
            }
        }
        let (ns, short) = resolved
            .rsplit_once("::")
            .ok_or_else(|| format!("Unknown Driver input {resolved}"))?;
        let target = self
            .plan
            .targets
            .iter()
            .find(|t| t.module_name == ns)
            .ok_or_else(|| format!("Unknown Driver input module {ns}"))?;
        let items = match &target.input {
            TargetInput::Source { module, .. } => module,
            TargetInput::Declaration(a) => &a.manifest.symbols.inner,
            _ => return Err(format!("Unsupported Driver input {resolved}")),
        };
        let mut name = if owner.id == self.plan.entry {
            raw
        } else {
            resolved.clone()
        };
        for (item, _) in items {
            match item {
                Item::Unit(u) if u.name == short => {
                    if u.resource.is_some() || u.is_union || u.generics.len() != args.len() {
                        return Err(format!(
                            "Expected a concrete, non-resource unit for {resolved}"
                        ));
                    }
                    let parameters = u
                        .generics
                        .iter()
                        .zip(args)
                        .map(|(p, (t, _))| {
                            Ok((p.name.clone(), self.resolve(owner, t, bindings, false)?))
                        })
                        .collect::<Result<HashMap<_, _>, String>>()?;
                    if !self.active.insert(resolved.clone()) {
                        return Err(format!("Recursive Driver input type {resolved}"));
                    }
                    let fields = u
                        .members
                        .iter()
                        .map(|m| self.resolve(target, &m.ty.0, &parameters, false))
                        .collect::<Result<Vec<_>, _>>()?;
                    self.active.remove(resolved);
                    if !parameters.is_empty() {
                        let args = u
                            .generics
                            .iter()
                            .map(|p| parameters[&p.name].name())
                            .collect::<Vec<_>>()
                            .join(", ");
                        name = format!("{name}<{args}>")
                    }
                    return Ok(Type::Unit(name, fields));
                }
                Item::Enum(e) if e.name == short && args.is_empty() => {
                    if let Some((base, _)) = &e.underlying {
                        if !self.active.insert(resolved.clone()) {
                            return Err(format!("Recursive Driver input type {resolved}"));
                        }
                        self.resolve(target, base, bindings, false)?;
                        self.active.remove(resolved);
                    }
                    return Ok(Type::Enum(
                        name,
                        e.variants.iter().map(|v| v.0.clone()).collect(),
                    ));
                }
                _ => {}
            }
        }
        Err(format!("Unsupported Driver input type {resolved}"))
    }
}

pub fn encode(expr: &TempExpr, expected: &Type) -> Result<Vec<u8>, String> {
    match (expr, expected) {
        (TempExpr::Group(inner), _) => encode(&inner.0, expected),
        (_, Type::Atom(name)) => scalar(expr, name),
        (TempExpr::Array(elements), Type::Array(item, n)) => {
            if elements.len() != *n {
                return Err(format!(
                    "Expected {n} Driver array elements, found {}",
                    elements.len()
                ));
            }
            let mut out = Vec::new();
            for (value, _) in elements {
                out.extend(encode(value, item)?)
            }
            Ok(out)
        }
        (TempExpr::Init { target, values }, Type::Unit(name, fields)) => {
            if let Some((ty, _)) = target
                && ty.dump() != *name
            {
                return Err(format!("Expected {name}, found {}", ty.dump()));
            }
            if fields.len() != values.len() {
                return Err(format!(
                    "Expected {} fields for {name}, found {}",
                    fields.len(),
                    values.len()
                ));
            }
            let mut out = Vec::new();
            for ((value, _), field) in values.iter().zip(fields) {
                out.extend(encode(value, field)?)
            }
            Ok(out)
        }
        (TempExpr::Path(path), Type::Enum(name, variants)) => {
            if let Some((variant, prefix)) = path.segments.split_last()
                && prefix.join("::") == *name
                && let Some(index) = variants.iter().position(|v| v == variant)
            {
                return Ok((index as u64).to_le_bytes().to_vec());
            }
            Err(format!("Expected a variant of Driver enum {name}"))
        }
        (_, Type::Reflection(_)) => {
            Err("Expected std::meta::code_of for Driver reflection input".into())
        }
        _ => Err(format!(
            "Expected immediate Driver argument of type {}",
            expected.name()
        )),
    }
}

enum Value {
    Int(i128),
    Float(f64),
    Bool(bool),
    Str(String),
}

fn base(name: &str) -> Option<BaseType> {
    BaseType::base_types()
        .into_iter()
        .find_map(|(_, ty)| match ty {
            CompileType::Base(b) if b.name() == name => Some(b),
            _ => None,
        })
}

fn scalar(expr: &TempExpr, expected: &str) -> Result<Vec<u8>, String> {
    let ty = base(expected);
    let int = ty
        .as_ref()
        .filter(|b| b.data_type() == DataType::Integer)
        .cloned()
        .unwrap_or_else(|| base("i64").unwrap());
    let value = fold(expr, &int, expected == "f32")?;
    match (value, ty) {
        (Value::Str(s), None) if expected == "str" => {
            let mut bytes = (s.len() as u64).to_le_bytes().to_vec();
            bytes.extend_from_slice(s.as_bytes());
            Ok(bytes)
        }
        (Value::Bool(v), _) if expected == "bool" => Ok(vec![u8::from(v)]),
        (Value::Int(i), Some(b)) if b.data_type() == DataType::Integer => {
            if wrap(i, &b) != i {
                return Err(format!("Driver argument is out of range for {expected}"));
            }
            Ok(i.to_le_bytes()[..b.bits() / 8].to_vec())
        }
        (Value::Float(f), _) if expected == "f32" => Ok((f as f32).to_le_bytes().to_vec()),
        (Value::Float(f), _) if expected == "f64" => Ok(f.to_le_bytes().to_vec()),
        _ => Err(format!(
            "Expected immediate Driver argument of type {expected}"
        )),
    }
}

fn fold(expr: &TempExpr, int: &BaseType, single: bool) -> Result<Value, String> {
    use TempLiteralKind as Kind;
    use Value::*;
    let invalid = "Driver arguments require immediately foldable literals";
    let recurse = |expr| fold(expr, int, single);
    match expr {
        TempExpr::Group(inner) => recurse(&inner.0),
        TempExpr::Literal { kind, text } => Ok(match kind {
            Kind::Integer => Int(text.parse().map_err(|_| "Integer literal out of range")?),
            Kind::Float if single => Float(text.parse::<f32>().map_err(|_| invalid)?.into()),
            Kind::Float => Float(text.parse().map_err(|_| invalid)?),
            Kind::Boolean => Bool(text.parse().map_err(|_| invalid)?),
            Kind::String => Str(string_literal::decode(text).ok_or("Invalid string literal")?),
            Kind::Null => return Err(invalid.into()),
        }),
        TempExpr::Unary { op, value } => match (op, recurse(&value.0)?) {
            (Operator::Negate, Int(i)) => Ok(Int(checked_integer(&Operator::Subtract, 0, i, int)?)),
            (Operator::Negate, Float(f)) => Ok(Float(-f)),
            (Operator::LogicalNot, Bool(b)) => Ok(Bool(!b)),
            _ => Err(invalid.into()),
        },
        TempExpr::Binary {
            operands,
            operators,
        } => {
            // The syntax stream is flat. Reduce left-associatively within each
            // precedence level, without recursion proportional to its length.
            let mut values = vec![recurse(&operands[0].0)?];
            let mut pending = Vec::<&Operator>::new();
            let reduce = |values: &mut Vec<Value>, op: &Operator| -> Result<(), String> {
                let rhs = values.pop().unwrap();
                let lhs = values.pop().unwrap();
                values.push(binary(op, lhs, rhs, int, single)?);
                Ok(())
            };
            for (op, (operand, _)) in operators.iter().zip(&operands[1..]) {
                while pending
                    .last()
                    .is_some_and(|p| p.precedence() >= op.precedence())
                {
                    reduce(&mut values, pending.pop().unwrap())?
                }
                pending.push(op);
                values.push(recurse(operand)?)
            }
            for op in pending.into_iter().rev() {
                reduce(&mut values, op)?
            }
            Ok(values.pop().unwrap())
        }
        _ => Err(invalid.into()),
    }
}

fn binary(
    op: &Operator,
    lhs: Value,
    rhs: Value,
    int: &BaseType,
    single: bool,
) -> Result<Value, String> {
    use Operator::*;
    use Value::*;
    fn compare<T: PartialOrd>(op: &Operator, a: T, b: T) -> Value {
        Bool(match op {
            Equal => a == b,
            NotEqual => a != b,
            Less => a < b,
            LessOrEqual => a <= b,
            Greater => a > b,
            GreaterOrEqual => a >= b,
            _ => unreachable!(),
        })
    }
    Ok(match (op, lhs, rhs) {
        (_, Int(a), Int(b)) if op.is_comparison() => compare(op, a, b),
        (_, Float(a), Float(b)) if op.is_comparison() => compare(op, a, b),
        (Equal | NotEqual, Bool(a), Bool(b)) => compare(op, a, b),
        (LogicalAnd, Bool(a), Bool(b)) => Bool(a && b),
        (LogicalOr, Bool(a), Bool(b)) => Bool(a || b),
        (Add | Subtract | Multiply | Divide | Remainder, Int(a), Int(b)) => {
            if wrap(a, int) != a || wrap(b, int) != b {
                return Err("Driver integer operand out of range".into());
            }
            Int(checked_integer(op, a, b, int)?)
        }
        (_, Float(a), Float(b)) if single => Float(float_operation(op, a as f32, b as f32)?.into()),
        (_, Float(a), Float(b)) => Float(float_operation(op, a, b)?),
        _ => return Err("Invalid immediate Driver expression".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlc_syntax::{
        lexer,
        parser::{
            self,
            out::{TempGlobalStmt, TempInjectArg},
        },
    };
    fn arg(src: &str, ty: &str) -> Result<Vec<u8>, String> {
        typed(src, &Type::Atom(ty.into()))
    }
    fn typed(src: &str, ty: &Type) -> Result<Vec<u8>, String> {
        let src = format!("inject test::generate#({src});");
        let lexed = lexer::tokenize(&src).unwrap();
        let (items, errors) = parser::parse(&lexed.tokens, src.len());
        assert!(errors.is_empty(), "{errors:?}");
        let TempGlobalStmt::Inject(call) = &items.unwrap()[0].0 else {
            panic!()
        };
        let TempInjectArg::Value(expr) = &call.args[0].0 else {
            panic!()
        };
        encode(expr, ty)
    }
    #[test]
    fn nested_immediates_preserve_order_and_reject_pointer_fields() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("entry.mml");
        std::fs::write(
            &path,
            r#"
            using Byte = u8;
            enum Tag(i32) { A(20), B(10) };
            unit<T> Row { id: T; tag: Tag; };
            unit Bad { ptr: $i32; };
            export driver func generate(a: [Row<Byte>:2], b: Bad) -> Code<Module> {return x;}
        "#,
        )
        .unwrap();
        let plan =
            BuildPlan::discover(&path, &crate::plan::ImportResolver { lib_dirs: vec![] }).unwrap();
        let TargetInput::Source { module, .. } = &plan.targets[plan.entry.0].input else {
            panic!()
        };
        let Item::Driver(f) = &module.last().unwrap().0 else {
            panic!()
        };
        let param = |index: usize| schema(&plan, &f.symbol.params[index].ty.as_ref().unwrap().0);
        let ty = param(0).unwrap();
        let bytes = typed("[{1+2,Tag::B},{4,Tag::A}]", &ty).unwrap();
        assert_eq!(
            bytes,
            [&[3][..], &1u64.to_le_bytes(), &[4], &0u64.to_le_bytes()].concat()
        );
        for invalid in [
            "[]",
            "[{1,Tag::A},{2,Tag::Missing}]",
            "[{1,Tag::A},{2}]",
            "[{1,Tag::A},{x(),Tag::A}]",
        ] {
            assert!(typed(invalid, &ty).is_err());
        }
        assert!(param(1).unwrap_err().contains("pointers"));
    }
    #[test]
    fn folds_before_encoding_with_the_requested_width() {
        assert_eq!(arg("2 + 3 * 4", "i32").unwrap(), 14i32.to_le_bytes());
        assert_eq!(arg("(-128)", "i8").unwrap(), [128]);
        assert_eq!(arg("1 < 2 && !false", "bool").unwrap(), [1]);
        assert_eq!(arg("1.5 * 2.0", "f32").unwrap(), 3f32.to_le_bytes());
        assert_eq!(
            arg(r#""中\n""#, "str").unwrap(),
            [&4u64.to_le_bytes()[..], "中\n".as_bytes()].concat()
        );
        for s in ["value()", "value", "1 / 0", "255 + 1", "-1", "1.5", "true"] {
            assert!(arg(s, "u8").is_err(), "{s}");
        }
    }
}
