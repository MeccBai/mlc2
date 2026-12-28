//! Compare type-bound signatures without rewriting either module's syntax.
use super::*;

pub(super) struct Signature<'a, 'p> {
    pub expander: &'a Expander<'p>,
    pub owner: usize,
    pub generics: &'a [TempGenericParam],
    // The receiver is syntax supplied by the binding module.
    pub receiver: Option<(&'a str, &'a TempType)>,
}

impl Signature<'_, '_> {
    pub(super) fn name(&self, path: &TempPath) -> Result<String, String> {
        let [short] = path.segments.as_slice() else {
            return self.expander.binding_name(path, self.owner);
        };
        if self.generics.iter().any(|g| &g.name == short) {
            return Ok(short.clone());
        }
        let module = self.expander.plan.targets[self.owner].module_name;
        let qualified = format!("{module}::{short}");
        if let Some(terminal) = self.expander.plan.targets[self.owner]
            .usings
            .get(&qualified)
        {
            return Ok(terminal.clone());
        }
        if self.expander.meta_units.contains_key(&qualified)
            || self.expander.meta_enums.contains_key(&qualified)
            || self.expander.generic_names.contains(&qualified)
        {
            return Ok(qualified);
        }
        Ok(short.clone())
    }

    pub fn check_generics(&self, other: &Self) -> Result<(), String> {
        if self.generics.len() != other.generics.len() {
            return Err(format!(
                "expected {} generic parameter(s), found {}",
                self.generics.len(),
                other.generics.len()
            ));
        }
        for (index, (a, b)) in self.generics.iter().zip(other.generics).enumerate() {
            if a.name != b.name {
                return Err(format!(
                    "parameter {} expected `{}`, found `{}`",
                    index + 1,
                    a.name,
                    b.name
                ));
            }
            if a.argument_owner.is_some() != b.argument_owner.is_some() {
                return Err(format!(
                    "parameter `{}` has a different argument binding",
                    a.name
                ));
            }
            if !self.same_optional(a.const_type.as_ref(), other, b.const_type.as_ref())? {
                return Err(format!("constant parameter type differs for `{}`", a.name));
            }
            if a.constraint.as_ref().map(|p| self.name(&p.0)).transpose()?
                != b.constraint
                    .as_ref()
                    .map(|p| other.name(&p.0))
                    .transpose()?
                || !self.same_types(&a.constraint_args, other, &b.constraint_args)?
            {
                return Err(format!("constraint differs for parameter `{}`", a.name));
            }
        }
        Ok(())
    }

    pub fn same_types(
        &self,
        left: &[Spanned<TempType>],
        other: &Self,
        right: &[Spanned<TempType>],
    ) -> Result<bool, String> {
        if left.len() != right.len() {
            return Ok(false);
        }
        for (a, b) in left.iter().zip(right) {
            if !self.same(&a.0, other, &b.0)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn same_optional(
        &self,
        left: Option<&Spanned<TempType>>,
        other: &Self,
        right: Option<&Spanned<TempType>>,
    ) -> Result<bool, String> {
        match (left, right) {
            (Some(a), Some(b)) => self.same(&a.0, other, &b.0),
            _ => Ok(left.is_none() && right.is_none()),
        }
    }

    fn same(&self, left: &TempType, other: &Self, right: &TempType) -> Result<bool, String> {
        use TempType::*;
        if let (Some((param, actual)), Path(path)) = (self.receiver, left)
            && path.segments == [param]
        {
            return other.same(actual, other, right);
        }
        Ok(match (left, right) {
            (Path(a), Path(b)) => self.name(a)? == other.name(b)?,
            (Generic { base: a, args: x }, Generic { base: b, args: y }) => {
                self.name(a)? == other.name(b)? && self.same_types(x, other, y)?
            }
            (
                Reference {
                    inner: a,
                    mutable: x,
                },
                Reference {
                    inner: b,
                    mutable: y,
                },
            ) => x == y && self.same(&a.0, other, &b.0)?,
            (
                Array {
                    element: a,
                    length: x,
                },
                Array {
                    element: b,
                    length: y,
                },
            ) => x == y && self.same(&a.0, other, &b.0)?,
            (
                MetaArray {
                    element: a,
                    length: x,
                },
                MetaArray {
                    element: b,
                    length: y,
                },
            ) => x.0 == y.0 && self.same(&a.0, other, &b.0)?,
            (Resource { inner: a }, Resource { inner: b }) => self.same(&a.0, other, &b.0)?,
            (
                Function {
                    params: a,
                    returns: x,
                    variadic: v,
                    writes: wa,
                },
                Function {
                    params: b,
                    returns: y,
                    variadic: w,
                    writes: wb,
                },
            ) => {
                wa == wb
                    && v == w
                    && self.same_types(a, other, b)?
                    && self.same_optional(x.as_deref(), other, y.as_deref())?
            }
            // Constant expressions aren't evaluated during macro expansion.
            (ConstArgument(a), ConstArgument(b)) => a.dump() == b.dump(),
            (InferredResource, InferredResource)
            | (MutableStr, MutableStr)
            | (ConstStr, ConstStr) => true,
            _ => false,
        })
    }
}
