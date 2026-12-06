use super::*;
use crate::ast::{expression::FuncCall, symbols::EnumBool};

impl EirPlanner<'_> {
    pub fn expression_type(&self, expr: &Expression) -> Option<TypeIndex> {
        match expr {
            Expression::ConstValueE(value, ..) => Some(value.ty),
            Expression::VarValueE(value, ..) => Some(value.var_type),
            Expression::CompositeE(value, ..) => self.composite_type(value),
            Expression::FuncCallE(call, ..) => self.call_type(call),
            Expression::UnaryExprE(unary, ..) => self.unary_type(unary),
            Expression::InitListE(InitialList::Array { ty, .. }, ..) => Some(*ty),
            Expression::InitListE(InitialList::List { onwer, .. }, ..) => *onwer,
            _ => None,
        }
    }

    fn call_type(&self, call: &FuncCall) -> Option<TypeIndex> {
        match call.func {
            EnumBool::True(index) => self.symbols.get_interface_regular(index).ret_type,
            EnumBool::False(index) => self.symbols.get_function_regular(index).ret_type,
        }
    }

    pub(super) fn atom_type(&self, atom: &CompAtom) -> Option<TypeIndex> {
        match atom {
            CompAtom::ConstValueA(value, ..) => Some(value.ty),
            CompAtom::VarValueA(value, ..) => Some(value.var_type),
            CompAtom::CompositeA(value, ..) => self.composite_type(value),
            CompAtom::FuncCallA(call, ..) => self.call_type(call),
            CompAtom::UnaryExprA(unary, ..) => self.unary_type(unary),
            CompAtom::Poison(..) => None,
        }
    }

    fn composite_type(&self, composite: &Composite) -> Option<TypeIndex> {
        let source = self.atom_type(composite.members.first()?)?;
        let operator = composite.root_operator();
        if operator.is_some_and(|op| op.changes_binary_result_type()) {
            Some(
                self.symbols
                    .table(source.file_id())
                    .get_base(DataType::Boolean, 1, false),
            )
        } else {
            Some(source)
        }
    }

    pub(super) fn unary_type(&self, unary: &UnaryExpr) -> Option<TypeIndex> {
        Some(match unary {
            UnaryExpr::Function { ty, .. } => *ty,
            UnaryExpr::Operator { inferred, .. } => inferred.ty,
            UnaryExpr::Access(access) => access.projection().ty,
        })
    }
}
