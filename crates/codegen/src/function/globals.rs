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
        for &(target, value) in &initializers.assignments {
            let target = generator.expression(target);
            let (value, signed) = generator.range_value(value);
            generator.store(&target, value, signed);
        }
        generator.exit(
            ExitKind::Return,
            StackPosition::default(),
            "function.return".into(),
        );
        let mut generated = generator.finish(false);
        generated.ir = generated.ir.replacen("define ", "define internal ", 1);
        generated
    }
}
