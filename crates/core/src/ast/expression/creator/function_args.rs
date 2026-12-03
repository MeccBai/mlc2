use crate::ast::{
    EnumBool,
    arena::{FuncIndex, InterfaceIndex},
    config::Config,
    expression::Expression,
    symbols::Resolution,
};
use crate::parser::out::Span;
impl Expression {
    pub(super) fn check_call_args(
        config: &mut Config,
        callable: &EnumBool<InterfaceIndex, FuncIndex>,
        args: &[Expression],
        symbols: &mut dyn Resolution,
        span: Span,
    ) -> bool {
        match callable {
            EnumBool::False(index) => Self::check_function_args(config, *index, args, symbols, span),
            EnumBool::True(index) => {
                let symbol = symbols.get_interface_regular(*index);
                let params = symbol
                    .receiver_type
                    .into_iter()
                    .map(|ty| (ty, "self".into()))
                    .chain(symbol.params.iter().cloned())
                    .collect::<Vec<_>>();
                crate::TypeInfer::new(config, symbols).check_arguments(&params, args, span)
            }
        }
    }

    /// Validate the fixed prefix of a concrete function signature. The final
    /// `...` marker is not a parameter type and permits any number of extra args.
    pub(super) fn check_function_args(
        config: &mut Config,
        function: FuncIndex,
        args: &[Expression],
        symbols: &mut dyn Resolution,
        span: Span,
    ) -> bool {
        let params = symbols.get_function_regular(function).params.clone();
        crate::TypeInfer::new(config, symbols).check_arguments(&params, args, span)
    }
}
