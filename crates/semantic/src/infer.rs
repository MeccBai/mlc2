//! Compiler bindings for type inference.
mod calls;
pub(crate) mod generics;
pub(crate) mod numeric;

use crate::ast::{
    TypeIndex,
    generic::UnitIndex,
    symbols::{InferenceContext, Resolution, SymbolLookup},
    types::{CompilerTypes, UnitType, base_type::DataType},
};
pub(crate) use calls::{
    Bindings, aggregate_bindings, associated_bindings, call_bindings, result_bindings,
};
pub use mlc_type::infer::ValueCategory;
pub type Inferred = mlc_type::infer::Inferred<TypeIndex>;
pub(crate) use mlc_type::infer::{UnionTemplate, application, binary_result, union_template};

macro_rules! inference_facts {
    ($context:ident) => {
        impl mlc_type::infer::Facts<CompilerTypes> for dyn $context + '_ {
            fn template_of(unit: &UnitType) -> Option<UnitIndex> {
                unit.application.as_ref().map(|app| app.template)
            }
            fn base_type(&self, data: DataType, bits: usize, signed: bool) -> TypeIndex {
                self.get_base(data, bits, signed)
            }
            fn dispatch_pointer(&self, ty: TypeIndex) -> bool {
                crate::ast::dispatch::pointer(ty, self).is_some()
            }
        }
    };
}
inference_facts!(SymbolLookup);
inference_facts!(Resolution);
inference_facts!(InferenceContext);
pub(crate) fn operator_type(
    op: &mlc_syntax::operators::Operator,
    operand: TypeIndex,
    symbols: &mut dyn InferenceContext,
) -> Inferred {
    mlc_type::infer::operator_type(op, operand, symbols)
}
impl mlc_type::infer::Context<CompilerTypes> for dyn InferenceContext + '_ {
    fn mutable_type(&mut self, ty: TypeIndex) -> TypeIndex {
        ty.with_immutability(false, self)
    }
    fn reference(&mut self, ty: TypeIndex, mutable: bool) -> TypeIndex {
        ty.make_ref(self, mutable)
    }
    fn dereferenced(&mut self, ty: TypeIndex) -> TypeIndex {
        ty.deref(self).expect("checked reference base")
    }
}
