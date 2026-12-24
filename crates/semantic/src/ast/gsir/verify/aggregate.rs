//! Resolve only the aggregate facts available at definition time. Ordinary
//! aggregate inference supplies the parameter map even for symbolic children.
use super::*;
use crate::ast::{
    generic::UnitIndex,
    symbols::resolver,
    types::{ListType, unit_type::tuple},
};
use crate::infer;
use mlc_expression::aggregate::{self as rules, ArrayFill};
use mlc_gsir::verify::Aggregates;

impl Context<'_> {
    pub(super) fn projected_members(
        &mut self,
        owner: TypeIndex,
        mut members: Vec<TypeIndex>,
        span: Span,
    ) -> Option<Vec<TypeIndex>> {
        if let Some(map) = self.application_bindings(owner) {
            for ty in &mut members {
                if ty.is_generic(self.s) {
                    *ty = super::substitute(self.c, *ty, &map, self.s, &Default::default(), span)?;
                }
            }
        }
        Some(members)
    }
    pub(super) fn initializer_unit(
        &self,
        owner: TypeIndex,
    ) -> Option<&crate::ast::types::UnitType> {
        let CompileType::Unit(unit) = self.s.get_type(owner).unqualified(self.s) else {
            return None;
        };
        Some(
            unit.application
                .as_ref()
                .filter(|a| !a.concrete)
                .map_or(unit, |a| self.s.get_generic_unit(a.template)),
        )
    }
}

impl Aggregates for Context<'_> {
    type Unit = UnitIndex;
    fn list_type(&mut self, t: TypeIndex, n: usize) -> TypeIndex {
        let list = ListType::new(t.with_immutability(false, self.s), n);
        self.s
            .insert_type(list.format(self.s), CompileType::List(list))
    }

    fn check_list(&mut self, owner: TypeIndex, supplied: usize, exact: bool, span: Span) {
        let CompileType::List(list) = self.s.get_type(owner).unqualified(self.s) else {
            return;
        };
        let n = list.length;
        match rules::array_fill(n, supplied, || {
            exact && list.element_type.contains_function_pointer(self.s)
        }) {
            ArrayFill::TooMany => self.error(
                span,
                format!("Expected at most {n} array elements, found {supplied}"),
            ),
            ArrayFill::MissingPointer => {
                self.error(span, "Function pointers require an initializer")
            }
            ArrayFill::Complete | ArrayFill::ZeroFill => {}
        }
    }

    fn initializer_owner(
        &mut self,
        target: Option<&Spanned<TempType>>,
        expected: Ty,
        count: usize,
    ) -> (Ty, Option<UnitIndex>) {
        let Some(raw) = target else {
            return (expected, None);
        };
        let TempType::Path(path) = &raw.0 else {
            let owner = match raw.0 {
                TempType::Array { .. } => self.variable_type(raw),
                _ => self.resolve(&raw.0),
            };
            return (owner, None);
        };
        let template = if tuple::is_tuple(self.c, path, self.s) {
            if count == 0 {
                return (Some(tuple::empty(self.s)), None);
            }
            Some(tuple::template(self.s, count))
        } else {
            resolver::generic_unit(self.c, &path.segments.join("::"), self.s)
        };
        let Some(template) = template else {
            return (self.resolve(&raw.0), None);
        };
        if expected.and_then(|t| infer::application(t, self.s)) == Some(template) {
            return (expected, None);
        }
        (None, Some(template))
    }

    fn infer_initializer(
        &mut self,
        template: UnitIndex,
        actual: &[(Span, TypeIndex)],
        span: Span,
    ) -> Ty {
        let unit = self.s.get_generic_unit(template).clone();
        if unit.variant.is_some() || unit.resource.is_some() || !unit.const_generics.is_empty() {
            return None;
        }
        if actual.len() != unit.members.len() {
            self.error(
                span,
                format!(
                    "Expected {} initializer values, found {}",
                    unit.members.len(),
                    actual.len()
                ),
            );
            return None;
        }
        let bindings =
            infer::aggregate_bindings(self.c, &unit, actual.iter().copied(), span, self.s).ok()?;
        unit.instantiation(self.c, &bindings, self.s, None, span)
    }

    fn field_targets(&mut self, owner: TypeIndex, span: Span) -> Option<Vec<TypeIndex>> {
        match self.s.get_type(owner).unqualified(self.s) {
            CompileType::List(_) => return Some(Vec::new()),
            CompileType::Enum(e) => return Some(vec![e.underlying]),
            // A pending application has no concrete specialization to check its
            // parameter bounds yet. Use the same evidence as a forwarded call.
            CompileType::Unit(u) if u.application.as_ref().is_some_and(|app| !app.concrete) => {
                // A pack is one symbolic slot. Keep the fixed fields on
                // either side for the same positional checks as calls.
                if let Some(app) = &u.application
                    && u.is_tuple()
                    && self.unresolved(&app.arguments)
                {
                    return Some(app.arguments.clone());
                }
                let bindings = self.application_bindings(owner)?;
                for (&id, &given) in &bindings {
                    self.require_bound(id, given, &bindings, span);
                }
            }
            _ => {}
        }
        let unit = self.initializer_unit(owner)?;
        if unit.variant.is_some() || unit.dispatch.is_some() {
            return None;
        }
        let fields = rules::fields(&unit.members, || {
            self.owner.is_some_and(|t| {
                t.type_check(false, &owner, self.s)
                    || infer::application(t, self.s)
                        .is_some_and(|template| Some(template) == infer::application(owner, self.s))
            })
        });
        match fields {
            Ok(fields) => self.projected_members(owner, fields, span),
            Err(name) => {
                self.error(span, format!("Cannot initialize private member `{name}`"));
                None
            }
        }
    }

    fn union_child(&mut self, owner: TypeIndex, path: &[String], span: Span) -> Ty {
        let candidates = self
            .initializer_unit(owner)?
            .variant
            .as_ref()?
            .candidates
            .clone();
        let template = resolver::generic_unit(self.c, &path.join("::"), self.s)?;
        let candidates = self.projected_members(owner, candidates, span)?;
        match infer::union_template(Some(template), &candidates, self.s) {
            infer::UnionTemplate::Unique(i) => Some(candidates[i]),
            _ => None,
        }
    }

    fn check_union(&mut self, owner: TypeIndex, actual: Vec<Ty>, span: Span) {
        let child = match rules::union_child(actual, |t| t.is_some_and(|t| t.is_empty())) {
            Err(reason) => return self.error(span, reason),
            Ok(None) => return self.defer(DeferredReason::OperandType, span),
            Ok(Some(t)) => t,
        };
        let proof = self.union_payload_proof(owner, child, span);
        if self.rejected(proof, span) {
            self.error(
                span,
                "Initializer type is not a union candidate; use an explicit cast if necessary",
            );
        }
    }
}
