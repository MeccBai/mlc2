//! Assignment compatibility and exact template argument identity use different rules.
use crate::{CompileType::*, Lookup, Model};

pub fn unqualified_index<M: Model>(
    mut ty: M::TypeIndex,
    types: &(impl Lookup<M> + ?Sized),
) -> M::TypeIndex {
    while let Qualified { base, .. } = types.get_type(ty) {
        ty = *base;
    }
    ty
}
pub fn type_check<M: Model>(
    target: M::TypeIndex,
    tolerance: bool,
    actual: M::TypeIndex,
    types: &(impl Lookup<M> + ?Sized),
) -> bool {
    if target == actual {
        return true;
    }
    if types.get_type(target).is_mutable_str(types) && !types.get_type(actual).is_mutable_str(types)
    {
        return false;
    }
    let target = unqualified_index::<M>(target, types);
    let actual = unqualified_index::<M>(actual, types);
    match (types.get_type(target), types.get_type(actual)) {
        (Str, Str) => true,
        (MacroType(a), MacroType(b)) => a == b,
        (Function(a), Function(b)) => a.accepts(b, types),
        (Base(a), Base(b)) => a.type_check(tolerance, b),
        (Ref(a), Ref(b)) => a.type_check(b, types),
        (List(a), List(b)) => a.type_check(b, types),
        (Unit(a), Unit(b)) => M::same_unit(a, b, target == actual, tolerance, |x, y| {
            same_argument::<M>(x, y, types)
        }),
        (Enum(_), Enum(_)) => target == actual,
        (Generic(a), Generic(b)) => a == b,
        _ => false,
    }
}
pub fn same_argument<M: Model>(
    a: M::TypeIndex,
    b: M::TypeIndex,
    types: &(impl Lookup<M> + ?Sized),
) -> bool {
    if a == b {
        return true;
    }
    match (types.get_type(a), types.get_type(b)) {
        (Qualified { base: a, immut: x }, Qualified { base: b, immut: y }) => {
            x == y && same_argument::<M>(*a, *b, types)
        }
        (Function(a), Function(b)) => a == b,
        (Ref(a), Ref(b)) => {
            a.mut_base == b.mut_base
                && a.level == b.level
                && a.ownership == b.ownership
                && same_argument::<M>(a.base, b.base, types)
        }
        (List(a), List(b)) => {
            a.length == b.length && same_argument::<M>(a.element_type, b.element_type, types)
        }
        (Unit(_), Unit(_)) => type_check::<M>(a, false, b, types),
        _ => false,
    }
}

pub trait TypeCheck<M: Model> {
    fn type_check(&self, actual: &Self, types: &(impl Lookup<M> + ?Sized)) -> bool;
}
impl<M: Model> TypeCheck<M> for crate::RefType<M> {
    fn type_check(&self, actual: &Self, types: &(impl Lookup<M> + ?Sized)) -> bool {
        (!self.ownership || actual.ownership)
        && self.level==actual.level
        && (!self.mut_base||actual.mut_base)
        && type_check::<M>(self.base,false,actual.base,types)
        // A writable reference can replace its pointee, so it requires both directions.
        && (!self.mut_base || type_check::<M>(actual.base,false,self.base,types))
    }
}
impl<M: Model> TypeCheck<M> for crate::ListType<M> {
    fn type_check(&self, other: &Self, types: &(impl Lookup<M> + ?Sized)) -> bool {
        self.length == other.length
            && type_check::<M>(self.element_type, true, other.element_type, types)
    }
}
