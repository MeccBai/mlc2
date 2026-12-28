use super::*;
use crate::ast::{config::FileId, symbol_name::SymbolName};

impl<'a> FunctionGenerator<'a> {
    /// Global initialization is not a language-level assignment: val/const
    /// storage may be initialized here, but cannot be reassigned by user code.
    pub(crate) fn globals(
        file: FileId,
        package: &'a PackageSymbolTable,
        strings: &super::super::memory::StringPool,
    ) -> GeneratedFunction {
        let name = SymbolName::global_initializer(file);
        let symbols = package
            .file(file)
            .unwrap_or_else(|| fail("Missing global initialization arena"));
        let initializers = symbols
            .global_initializers
            .as_ref()
            .unwrap_or_else(|error| fail(&error.to_string()));
        let mut generator =
            FunctionGenerator::new(LlvmFunc::initializer(name), package, &initializers.body);
        generator.strings = strings.clone();
        for stmt in initializers.body.statements() {
            let Stmt::Assign {
                left: target,
                right: value,
                ..
            } = *stmt
            else {
                generator.statements(std::slice::from_ref(stmt));
                continue;
            };
            let target = generator.expression(target);
            generator.store_range(value, &target, false);
            generator.finish_temporaries();
        }
        generator.exit(
            ExitKind::Return,
            StackPosition::default(),
            "function.return".into(),
        );
        let mut generated = generator.finish(false).render();
        generated.ir = generated.ir.replacen("define ", "define internal ", 1);
        generated
    }
}
