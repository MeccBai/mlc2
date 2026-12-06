use super::TypeInfer;
use crate::ast::{
    TypeIndex,
    arena::get_ident,
    config::Config,
    expression::{
        Access, CompAtom, Composite, Expression, FuncCall, InitialList, UnaryExpr,
        operators::Operator,
    },
    symbols::{EnumBool, Resolution},
    types::{CompileType, ListType, base_type::DataType},
};
impl TypeInfer<'_> {
    pub(crate) fn atom_type(&mut self, expression: &CompAtom) -> TypeIndex {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        if config.is_poisoned() {
            return TypeIndex::empty();
        }
        match expression {
            CompAtom::Poison(..) => TypeIndex::empty(),
            CompAtom::VarValueA(var, ..) => var.var_type,
            CompAtom::CompositeA(composite, ..) => composite.type_inference(config, symbols),
            CompAtom::FuncCallA(func_call, ..) => func_call.type_inference(symbols),
            CompAtom::ConstValueA(const_value, ..) => {
                const_value.ty.with_immutability(true, symbols)
            }
            CompAtom::UnaryExprA(unary, ..) => unary.type_inference(config, symbols),
        }
    }
    pub fn type_of(&mut self, expression: &Expression) -> TypeIndex {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        if config.is_poisoned() {
            return TypeIndex::empty();
        }
        match expression {
            Expression::Poison(..) => TypeIndex::empty(),
            Expression::VarValueE(var, ..) => var.var_type,
            Expression::ConstValueE(const_value, ..) => {
                const_value.ty.with_immutability(true, symbols)
            }
            Expression::UnaryExprE(unary, ..) => unary.type_inference(config, symbols),
            Expression::InitListE(init_list, ..) => match init_list {
                InitialList::List { onwer, values } => match onwer {
                    Some(ty) => *ty,
                    None => TypeIndex::empty(),
                },
                InitialList::Array { ty, values } => (*ty).with_immutability(true, symbols),
                InitialList::String { .. } => symbols.local_type("str").expect("native str type"),
            },
            Expression::CompositeE(composite, ..) => composite.type_inference(config, symbols),
            Expression::FuncCallE(func_call, ..) => func_call.type_inference(symbols),
        }
    }
    pub(crate) fn composite_type(&mut self, expression: &Composite) -> TypeIndex {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        if expression
            .root_operator()
            .is_some_and(|op| op.changes_binary_result_type())
        {
            symbols.get_base(DataType::Boolean, 8, true)
        } else {
            expression
                .members
                .first()
                .map_or(TypeIndex::empty(), |member| {
                    member.type_inference(config, symbols)
                })
        }
    }
    pub(crate) fn unary_type(&self, expression: &UnaryExpr) -> TypeIndex {
        match expression {
            UnaryExpr::Function { ty, .. } => *ty,
            UnaryExpr::Operator { inferred, .. } => inferred.ty,
            UnaryExpr::Access(access) => access.projection().ty,
        }
    }
    pub(crate) fn access_type(&self, expression: &Access) -> TypeIndex {
        expression.projection().ty
    }
    pub(crate) fn call_result(expression: &FuncCall, symbols: &dyn Resolution) -> TypeIndex {
        match expression.func {
            EnumBool::True(index) => symbols.get_interface_regular(index).ret_type,
            EnumBool::False(index) => symbols.get_function_regular(index).ret_type,
        }
        .unwrap_or(TypeIndex::empty())
    }
}
