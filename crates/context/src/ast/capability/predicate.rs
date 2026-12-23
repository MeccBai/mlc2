use super::*;
use crate::ast::types::CompilerTypes;
use mlc_gsir::predicate::Predicate;

pub(super) fn test(
    env: &Env,
    c: &mut Config,
    s: &mut dyn Resolution,
    name: &str,
    subject: Option<TypeIndex>,
    raw: &[Spanned<TempType>],
) -> Checked<()> {
    let bound = Predicate::bind(name, subject, raw, |ty| resolve(env, c, s, ty))?;
    bound.check::<CompilerTypes>(
        s,
        |ty| ty.has_res(s),
        |ty| ty.non_send_resource(s).is_none(),
    )
}
