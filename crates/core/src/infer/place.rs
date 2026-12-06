use super::TypeInfer;
use crate::ast::{
    expression::{Access, CompAtom, Expression, InitialList, UnaryExpr, operators::Operator},
    symbols::Resolution,
    types::CompileType,
};
impl TypeInfer<'_> {
    pub(crate) fn atom_assignable(&mut self, expression: &CompAtom) -> bool {
        let ty = self.atom_type(expression);
        if self.is_read_only_str(ty) {
            return false;
        }
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        match expression {
            CompAtom::VarValueA(var, ..) => !var.var_type.is_immutable(symbols),
            CompAtom::UnaryExprA(unary, ..) => unary.is_left_value(config, symbols),
            _ => false,
        }
    }
    pub fn assignable(&mut self, expression: &Expression) -> bool {
        let ty = self.type_of(expression);
        self.assignable_with_type(expression, ty)
    }

    pub(crate) fn assignable_with_type(
        &mut self,
        expression: &Expression,
        ty: crate::ast::TypeIndex,
    ) -> bool {
        if self.is_read_only_str(ty) {
            return false;
        }
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        match expression {
            Expression::VarValueE(var, ..) => !var.var_type.is_immutable(symbols),
            Expression::UnaryExprE(unary, ..) => unary.is_left_value(config, symbols),
            _ => false,
        }
    }
    fn is_read_only_str(&self, ty: crate::ast::TypeIndex) -> bool {
        !ty.is_empty()
            && ty.is_immutable(self.symbols)
            && matches!(self.symbols.get_type(ty).unqualified(), CompileType::Str)
    }

    pub(crate) fn unary_assignable(&self, expression: &UnaryExpr) -> bool {
        match expression {
            UnaryExpr::Operator { inferred, .. } => matches!(
                inferred.category,
                super::ValueCategory::Place { mutable: true }
            ),
            UnaryExpr::Access(access) => access.projection().writable,
            UnaryExpr::Function { .. } => false,
        }
    }
    pub(crate) fn access_assignable(&self, expression: &Access) -> bool {
        expression.projection().writable
    }
}
