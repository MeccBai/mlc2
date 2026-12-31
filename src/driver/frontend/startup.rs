//! Serial, dependency-recursive startup. BuildPlan rejects cycles before generation.
use mlc_builder::project::TargetKind;
use mlc_codegen::instruction::{IrValue, LlvmType};
use std::fmt::Write;

pub(super) fn append_initializer(
    ir: &mut String,
    name: &str,
    dependencies: &[String],
    own: &[String],
) {
    for dependency in dependencies {
        writeln!(ir, "declare void {}()", IrValue::Global(dependency.clone())).unwrap();
    }
    let guard = IrValue::Global(format!("{name}.done"));
    writeln!(ir, "{guard} = internal global i1 false").unwrap();
    writeln!(ir, "define void {}() {{\nentry:\n  %initialized = load i1, ptr {guard}\n  br i1 %initialized, label %done, label %initialize\ninitialize:", IrValue::Global(name.into())).unwrap();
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

pub(super) fn finish_supplement(
    mut ir: String,
    kind: TargetKind,
    entry: Option<(String, LlvmType)>,
    initializers: &[String],
    has_instances: bool,
    env_target: Option<&str>,
) -> Result<(Option<String>, Option<LlvmType>), String> {
    let mut extra = has_instances;
    let mut entry_return = None;
    if kind == TargetKind::Bin {
        let (name, result) = entry.ok_or("Executable entry file must define main")?;
        if env_target.is_some() && name == "main" {
            return Err(
                "std::env requires an MML main so the runtime can initialize process arguments"
                    .into(),
            );
        }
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
            let parameters = if let Some(target) = env_target {
                ir.push_str(include_str!("args.ll"));
                if target.contains("windows") {
                    ir.push_str(include_str!("args_windows.ll"));
                }
                "i32 %argc, ptr %argv"
            } else {
                ""
            };
            ir.push_str(&format!(
                "declare {result} {}()\ndefine i32 @main({parameters}) {{\nentry:\n",
                IrValue::Global(name.clone())
            ));
            if let Some(target) = env_target {
                if target.contains("windows") {
                    ir.push_str("  call void @__mlc_windows_args()\n");
                } else {
                    ir.push_str(
                        "  store i32 %argc, ptr @__mlc_argc\n  store ptr %argv, ptr @__mlc_argv\n",
                    );
                }
            }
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
