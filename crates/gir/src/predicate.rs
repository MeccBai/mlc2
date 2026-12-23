//! Concrete capability predicates. Name resolution belongs to the defining
//! scope, but evaluating a bound predicate only reads its type.
use mlc_core::{CompileType, DataType, Lookup, Model};
use mlc_syntax::parser::out::{Spanned, TempType};

pub fn arity(name: &str) -> usize {
    match name {
        "min_bits" | "max_bits" => 2,
        _ => 1,
    }
}

pub struct Predicate<'a, T> {
    name: &'a str,
    subject: T,
    width: Option<&'a TempType>,
}

impl<'a, T: Copy> Predicate<'a, T> {
    /// A bound can supply the subject implicitly. Reject bad arity before
    /// attempting to resolve a type or instantiate a template.
    pub fn bind(
        name: &'a str,
        subject: Option<T>,
        raw: &'a [Spanned<TempType>],
        resolve: impl FnOnce(&Spanned<TempType>) -> Result<T, String>,
    ) -> Result<Self, String> {
        if raw.len() + usize::from(subject.is_some()) != arity(name) {
            return Err(format!("invalid arity for `{name}`"));
        }
        let (subject, rest) = match subject {
            Some(ty) => (ty, raw),
            None => (resolve(&raw[0])?, &raw[1..]),
        };
        Ok(Self {
            name,
            subject,
            width: rest.first().map(|arg| &arg.0),
        })
    }

    fn accepts_width(&self, bits: Option<usize>) -> Result<bool, String> {
        let name = self.name;
        let limit = self
            .width
            .expect("checked binary predicate")
            .dump()
            .parse::<usize>()
            .map_err(|_| format!("`{name}` requires an integer bit width"))?;
        Ok(bits.is_some_and(|bits| match name {
            "min_bits" => bits >= limit,
            "max_bits" => bits <= limit,
            _ => unreachable!(),
        }))
    }

    pub fn check<M: Model<TypeIndex = T>>(
        self,
        types: &(impl Lookup<M> + ?Sized),
        has_res: impl FnOnce(T) -> bool,
        can_send: impl FnOnce(T) -> bool,
    ) -> Result<(), String> {
        let (name, ty) = (self.name, self.subject);
        if M::is_empty(ty) || types.get_type(ty).is_generic(types) {
            return Err(format!("`{name}` requires a concrete type"));
        }
        let shape = types.get_type(ty).unqualified(types);
        if matches!(shape, CompileType::TypePack(_) | CompileType::MacroType(_)) {
            return Err(format!("`{name}` requires a concrete runtime type"));
        }
        let ok = match name {
            "copy_able" => !has_res(ty),
            // Place-specific move restrictions are checked separately.
            "move_able" => true,
            "send_able" => can_send(ty),
            "is_ref" => matches!(shape, CompileType::Ref(_)),
            "is_res" => has_res(ty),
            "is_unit" => matches!(shape, CompileType::Unit(u) if M::unit(u).variant.is_none()),
            "is_union" => matches!(shape, CompileType::Unit(u) if M::unit(u).variant.is_some()),
            "is_enum" => matches!(shape, CompileType::Enum(_)),
            "is_array" => matches!(shape, CompileType::List(_)),
            "is_integer" => {
                matches!(shape, CompileType::Base(b) if b.data_type() == DataType::Integer)
            }
            "is_float" => matches!(shape, CompileType::Base(b) if b.data_type() == DataType::Float),
            "is_signed" => matches!(shape, CompileType::Base(b) if b.signed()),
            "min_bits" | "max_bits" => self.accepts_width(match shape {
                CompileType::Base(b) => Some(b.bits()),
                _ => None,
            })?,
            _ => return Err(format!("unknown capability predicate `{name}`")),
        };
        if ok {
            return Ok(());
        }
        let ty = types.get_type(ty).format(types);
        if name == "send_able" {
            Err(format!(
                "A thread-local type or a value containing one cannot satisfy `send_able`: `{ty}`"
            ))
        } else {
            Err(format!("`{ty}` does not satisfy `{name}`"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlc_syntax::parser::out::TempPath;

    fn arg(text: &str) -> Spanned<TempType> {
        (
            TempType::Path(TempPath {
                segments: vec![text.into()],
            }),
            (0..1).into(),
        )
    }

    #[test]
    fn binding_checks_arity_before_resolution() {
        assert_eq!(
            Predicate::<usize>::bind("min_bits", None, &[arg("T")], |_| panic!())
                .err()
                .unwrap(),
            "invalid arity for `min_bits`"
        );
        assert!(Predicate::bind("is_ref", Some(1), &[arg("T")], |_| panic!()).is_err());
    }

    #[test]
    fn explicit_and_implicit_subjects_have_inclusive_limits() {
        let args = [arg("T"), arg("32")];
        let min = Predicate::bind("min_bits", None, &args, |t| {
            assert_eq!(t.0.dump(), "T");
            Ok(1)
        })
        .unwrap();
        let max = Predicate::bind("max_bits", Some(1), &args[1..], |_| panic!()).unwrap();
        for bits in [16, 32, 64] {
            assert_eq!(min.accepts_width(Some(bits)), Ok(bits >= 32));
            assert_eq!(max.accepts_width(Some(bits)), Ok(bits <= 32));
        }
        assert_eq!(min.accepts_width(None), Ok(false));
        let invalid = Predicate::bind("min_bits", Some(1), &args[..1], |_| panic!()).unwrap();
        assert!(invalid.accepts_width(None).is_err());
    }
}
