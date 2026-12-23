use super::*;

pub(super) fn arity(name: &str) -> usize {
    if matches!(name, "min_bits" | "max_bits") {
        2
    } else {
        1
    }
}

pub(super) fn test(
    env: &Env,
    c: &mut Config,
    s: &mut dyn Resolution,
    name: &str,
    subject: Option<TypeIndex>,
    raw: &[Spanned<TempType>],
) -> Checked<()> {
    if raw.len() + usize::from(subject.is_some()) != arity(name) {
        return Err(format!("invalid arity for `{name}`"));
    }
    let ty = match subject {
        Some(t) => t,
        None => env.resolve(c, s, &raw[0])?,
    };
    if ty.is_empty() || ty.is_generic(s) {
        return Err(format!("`{name}` requires a concrete type"));
    }
    let shape = s.get_type(ty).unqualified(s);
    if matches!(shape, CompileType::TypePack(_) | CompileType::MacroType(_)) {
        return Err(format!("`{name}` requires a concrete runtime type"));
    }
    let ok = match name {
        "copy_able" => !ty.has_res(s),
        // All concrete runtime types can be moved. Place restrictions are
        // separately enforced by the move checker.
        "move_able" => true,
        "send_able" => ty.non_send_resource(s).is_none(),
        "is_ref" => ty.is_ref(s),
        "is_res" => ty.has_res(s),
        "is_unit" => matches!(shape,CompileType::Unit(u) if u.variant.is_none()),
        "is_union" => matches!(shape,CompileType::Unit(u) if u.variant.is_some()),
        "is_enum" => matches!(shape, CompileType::Enum(_)),
        "is_array" => matches!(shape, CompileType::List(_)),
        "is_integer" => ty.is_integer(s),
        "is_float" => ty.is_float(s),
        "is_signed" => ty.is_signed(s),
        "min_bits" | "max_bits" => {
            let value = raw
                .last()
                .unwrap()
                .0
                .dump()
                .parse::<usize>()
                .map_err(|_| format!("`{name}` requires an integer bit width"))?;
            matches!(shape,CompileType::Base(base) if if name=="min_bits" {base.bits()>=value}else{base.bits()<=value})
        }
        _ => return Err(format!("unknown capability predicate `{name}`")),
    };
    if ok {
        Ok(())
    } else if name == "send_able" {
        Err(format!(
            "A thread-local type or a value containing one cannot satisfy `send_able`: `{}`",
            ty.format(s)
        ))
    } else {
        Err(format!("`{}` does not satisfy `{name}`", ty.format(s)))
    }
}
