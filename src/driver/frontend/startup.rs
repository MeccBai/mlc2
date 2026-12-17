//! Serial, dependency-recursive startup. BuildPlan rejects cycles before generation.
use mlc_builder::project::TargetKind;
use mlc_codegen::instruction::{IrValue, LlvmType};
use std::fmt::Write;

pub(super) fn append_initializer(
    ir: &mut String,
    name: &str,
    dependencies: &[String],
    own: &[String],
    dll_export: bool,
) {
    for dependency in dependencies {
        writeln!(ir, "declare void {}()", IrValue::Global(dependency.clone())).unwrap();
    }
    let guard = IrValue::Global(format!("{name}.done"));
    writeln!(ir, "{guard} = internal global i1 false").unwrap();
    let export = if dll_export { "dllexport " } else { "" };
    writeln!(ir, "define {export}void {}() {{\nentry:\n  %initialized = load i1, ptr {guard}\n  br i1 %initialized, label %done, label %initialize\ninitialize:", IrValue::Global(name.into())).unwrap();
    for init in dependencies.iter().chain(own) {
        writeln!(ir, "  call void {}()", IrValue::Global(init.clone())).unwrap();
    }
    writeln!(
        ir,
        "  store i1 true, ptr {guard}\n  br label %done\ndone:\n  ret void\n}}"
    )
    .unwrap();
}

pub(super) fn append_startup(ir: &mut String, initializers: &[String]) {
    for name in initializers {
        ir.push_str(&format!(
            "declare void {}()\n",
            IrValue::Global(name.clone())
        ));
    }
    ir.push_str("@llvm.global_ctors = appending global [1 x { i32, ptr, ptr }] [{ i32, ptr, ptr } { i32 65535, ptr @\".mlc.startup\", ptr null }]\ndefine internal void @\".mlc.startup\"() {\nentry:\n");
    for name in initializers {
        ir.push_str(&format!(
            "  call void {}()\n",
            IrValue::Global(name.clone())
        ));
    }
    ir.push_str("  ret void\n}\n");
}

pub(super) fn export_definitions(ir: &str) -> String {
    ir.lines()
        .map(|line| {
            if line.starts_with("define ")
                && !line.starts_with("define internal ")
                && !line.starts_with("define private ")
                && !line.starts_with("define dllexport ")
            {
                line.replacen("define ", "define dllexport ", 1)
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

pub(super) fn finish_supplement(
    mut ir: String,
    kind: TargetKind,
    entry: Option<(String, LlvmType)>,
    initializers: &[String],
    has_instances: bool,
) -> Result<(Option<String>, Option<LlvmType>), String> {
    let mut extra = has_instances;
    let mut entry_return = None;
    if kind == TargetKind::Bin {
        let (name, result) = entry.ok_or("Executable entry file must define main")?;
        entry_return = Some(if name == "main" {
            result.clone()
        } else {
            LlvmType::Int(32)
        });
        if name != "main" {
            for init in initializers {
                ir.push_str(&format!(
                    "declare void {}()\n",
                    IrValue::Global(init.clone())
                ));
            }
            ir.push_str(&format!(
                "declare {result} {}()\ndefine i32 @main() {{\nentry:\n",
                IrValue::Global(name.clone())
            ));
            for init in initializers {
                ir.push_str(&format!(
                    "  call void {}()\n",
                    IrValue::Global(init.clone())
                ));
            }
            if result == LlvmType::Void {
                ir.push_str(&format!(
                    "  call void {}()\n  ret i32 0\n}}\n",
                    IrValue::Global(name)
                ));
            } else {
                ir.push_str(&format!(
                    "  %result = call i32 {}()\n  ret i32 %result\n}}\n",
                    IrValue::Global(name)
                ));
            }
            extra = true;
        } else if !initializers.is_empty() {
            append_startup(&mut ir, initializers);
            extra = true;
        }
    } else if !initializers.is_empty() && kind == TargetKind::Shared {
        append_startup(&mut ir, initializers);
        extra = true;
    }

    Ok((extra.then_some(ir), entry_return))
}
