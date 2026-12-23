//! Emit the private MML adapter for a host Driver. Only compiler-encoded
//! payloads enter this function. No address crosses the worker boundary.
use mlc_builder::driver::immediate::Type;
use mlc_syntax::{
    lexer,
    parser::{self, out::TempGlobalStmt},
};
use std::{collections::HashMap, fmt::Write, sync::OnceLock};

type Schema = HashMap<String, Vec<String>>;

fn schema() -> &'static Schema {
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        let text = include_str!(concat!(
            "../../../packages/std/",
            env!("CARGO_PKG_VERSION"),
            "/source/std/reflection.mml"
        ));
        let tokens = lexer::tokenize(text).unwrap();
        let (module, errors) = parser::parse(&tokens.tokens, text.len());
        assert!(errors.is_empty(), "{errors:?}");
        module
            .unwrap()
            .into_iter()
            .filter_map(|(item, _)| {
                let TempGlobalStmt::Unit(unit) = item else {
                    return None;
                };
                Some((
                    unit.name,
                    unit.members.into_iter().map(|m| m.ty.0.dump()).collect(),
                ))
            })
            .collect()
    })
}

struct Adapter {
    code: String,
    next: usize,
}

impl Adapter {
    fn argument(&mut self, ty: &Type) -> Result<String, String> {
        self.next += 1;
        let n = self.next;
        let v = format!("driver_arg{n}");
        match ty {
            Type::Atom(name) | Type::Reflection(name) => return self.read(name),
            Type::Array(element, len) => {
                // Use one decoder loop even for very large static arrays.
                writeln!(
                    self.code,
                    "var {v}:{}=[]; var i{n}:u64=0; while (i{n} < {len}) {{",
                    ty.name()
                )
                .unwrap();
                let value = self.argument(element)?;
                writeln!(self.code, "{v}[i{n}] = {value}; i{n} += 1; }}").unwrap();
            }
            Type::Unit(name, fields) => {
                let args = fields
                    .iter()
                    .map(|f| self.argument(f))
                    .collect::<Result<Vec<_>, _>>()?;
                writeln!(self.code, "var {v} = {name} {{ {} }};", args.join(", ")).unwrap();
            }
            Type::Enum(name, variants) => {
                // The wire value is a declaration ordinal, not the discriminant.
                let ordinal = self.read("u64")?;
                let first = variants
                    .first()
                    .ok_or_else(|| format!("Driver input enum {name} has no variants"))?;
                writeln!(self.code, "var {v} = {name}::{first};").unwrap();
                for (index, variant) in variants.iter().enumerate().skip(1) {
                    writeln!(
                        self.code,
                        "if ({ordinal} == {index}) {{ {v} = {name}::{variant}; }}"
                    )
                    .unwrap();
                }
            }
        }
        Ok(v)
    }

    fn read(&mut self, ty: &str) -> Result<String, String> {
        self.next += 1;
        let n = self.next;
        let v = format!("driver_arg{n}");
        if let Some(inner) = ty.strip_prefix("Vec<").and_then(|s| s.strip_suffix('>')) {
            let count = self.read("u64")?;
            let item = if inner == "String" {
                "std::base::String".into()
            } else {
                format!("std::reflection::{inner}")
            };
            writeln!(
                self.code,
                "var {v} = std::collection::vec::Vec<{item}>::new();
var i{n}:u64=0;
while (i{n} < {count}) {{"
            )
            .unwrap();
            let value = self.read(inner)?;
            writeln!(self.code, "{v}.push({value}); i{n} += 1; }}").unwrap();
        } else if ty == "String" || ty == "str" {
            let count = self.read("u64")?;
            let parts = format!("str::from_parts(@input[pos], {count})");
            let value = if ty == "String" {
                format!("std::base::String::from({parts})")
            } else {
                parts
            };
            writeln!(self.code, "var {v} = {value}; pos += {count};").unwrap();
        } else if let Some(fields) = schema()
            .get(ty)
            .filter(|_| !matches!(ty, "Code" | "Module"))
        {
            let values = fields
                .iter()
                .map(|field| self.read(field))
                .collect::<Result<Vec<_>, _>>()?;
            writeln!(
                self.code,
                "var {v} = std::reflection::{ty} {{ {} }};",
                values.join(", ")
            )
            .unwrap();
        } else if ty == "bool" {
            writeln!(self.code, "var {v} = input[pos] != 0; pos += 1;").unwrap();
        } else {
            // Copy into aligned storage before interpreting packed scalars.
            let size = match ty {
                "i8" | "u8" => 1,
                "i16" | "u16" => 2,
                "i32" | "u32" | "f32" => 4,
                "i64" | "u64" | "f64" => 8,
                _ => return Err(format!("Unsupported Driver input type {ty}")),
            };
            let zero = if ty.starts_with('f') { "0.0" } else { "0" };
            writeln!(
                self.code,
                "var {v}:{ty}={zero};
var dest{n}=std::mem::address<i8>(std::mem::get_addr(@mut {v}));"
            )
            .unwrap();
            for i in 0..size {
                writeln!(self.code, "dest{n}[{i}] = input[pos + {i}];").unwrap();
            }
            writeln!(self.code, "pos += {size};").unwrap();
        }
        Ok(v)
    }
}

pub fn source(entry: &str, params: &[Type]) -> Result<String, String> {
    let mut a = Adapter {
        code: "#[unsafe]# export func mlc_driver_bridge(input:$i8, context:$mut i8, sink:func($mut i8,$i8,u64)) {\nvar pos:u64=0;\n".into(),
        next: 0,
    };
    let args = params
        .iter()
        .map(|p| a.argument(p))
        .collect::<Result<Vec<_>, _>>()?;
    writeln!(
        a.code,
        "var output = {entry}({});
function_call(sink,context,output.source.as_ptr(),output.source.len());
}}",
        args.join(", ")
    )
    .unwrap();
    Ok(a.code)
}

/// Match the shared worker ABI. The callback arguments exist only while the
/// worker owns the input buffer and the generated adapter owns the Code value.
pub(super) fn emit(
    id: mlc_semantic::ast::arena::FuncIndex,
    package: &super::PackageSymbolTable,
    ir: &mut String,
) -> Result<(), String> {
    use super::{IrValue, SymbolIr};
    let func = package.get_function(id, false);
    let abi = func.llvm_func(package).map_err(|e| e.to_string())?;
    let callee = IrValue::Global(abi.name().to_owned());
    let export = super::platform::HostOs::current()?.export_attribute();
    writeln!(ir,"define {export}void @__mlc_driver_binary(ptr %out, ptr %callback, ptr %args, i64 %len, ptr %write, ptr %context) {{
  store ptr %callback, ptr @__mlc_ctfe_output_callback
  call void {callee}(ptr %args, ptr %context, ptr %write)
  ret void
}}").unwrap();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_adapters_parse_for_the_full_reflection_schema() {
        for ty in schema()
            .keys()
            .filter(|k| !matches!(k.as_str(), "Code" | "Module"))
        {
            let code = source(
                "generate",
                &[
                    Type::Reflection(ty.clone()),
                    Type::Atom("i32".into()),
                    Type::Atom("str".into()),
                ],
            )
            .unwrap();
            let tokens = lexer::tokenize(&code).unwrap();
            let (module, errors) = parser::parse(&tokens.tokens, code.len());
            assert!(errors.is_empty(), "{ty}: {errors:?}");
            assert_eq!(module.unwrap().len(), 1);
        }
    }

    #[test]
    fn ordinary_aggregate_adapter_uses_one_loop_and_named_variants() {
        let row = Type::Unit(
            "Row".into(),
            vec![
                Type::Atom("i32".into()),
                Type::Enum("Tag".into(), vec!["A".into(), "B".into()]),
            ],
        );
        let code = source("generate", &[Type::Array(Box::new(row), 2)]).unwrap();
        assert_eq!(code.matches("while (").count(), 1);
        assert!(code.contains("Tag::A"));
        assert!(code.contains("Tag::B"));
        let tokens = lexer::tokenize(&code).unwrap();
        let (_, errors) = parser::parse(&tokens.tokens, code.len());
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn output_markers_and_macro_are_not_input_types() {
        for name in ["Code", "Module", "Macro"] {
            assert!(source("generate", &[Type::Reflection(name.to_owned())]).is_err());
        }
    }
}
