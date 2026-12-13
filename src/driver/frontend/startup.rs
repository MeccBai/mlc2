//! Serial, dependency-recursive startup. BuildPlan rejects cycles before generation.
use mlc_codegen::instruction::IrValue;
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
