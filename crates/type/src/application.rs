//! Apply source type expressions in a caller-provided lexical environment.
//! The resolver owns storage and diagnostics; type rules do not instantiate symbols.
use crate::{CompileType, ListType, Lookup, MacroType, Model, RefType, Storage};
use mlc_syntax::parser::out::{Span, Spanned, TempArrayLength, TempPath, TempType};
use std::collections::HashMap;

type TypeExpr = Spanned<TempType>;

#[derive(Debug)]
pub enum Error {
    UnknownType,
    UnknownGeneric,
    MissingInitializer,
    InvalidArgument(String),
    Resource(String),
    ExpectedReference(String),
    UnresolvedLength,
}

/// Services supplied by the module currently resolving a type.
pub trait Context<M: Model> {
    type Arena: Storage<M> + ?Sized;
    fn arena(&mut self) -> &mut Self::Arena;
    fn report(&mut self, error: Error, span: Span);
    /// Record distinct source occurrences, skipping synthetic nodes and projection owners.
    fn resolve(&mut self, ty: TypeExpr, record: bool) -> Option<M::TypeIndex>;
    fn binding(&mut self, path: &str) -> Option<M::TypeIndex>;
    fn named(&self, path: &str) -> Option<M::TypeIndex>;
    fn string(&mut self) -> Option<M::TypeIndex>;
    fn qualify(&mut self, ty: M::TypeIndex, immutable: bool) -> M::TypeIndex;
    fn is_pack(&self, ty: M::TypeIndex) -> bool;
    fn project(&mut self, owner: M::TypeIndex, name: String, span: Span) -> Option<M::TypeIndex>;
    fn function(
        &mut self,
        writes:Vec<(usize,usize)>,
        params: Vec<TypeExpr>,
        returns: Option<Box<TypeExpr>>,
        variadic: bool,
    ) -> Option<M::TypeIndex>;
    fn const_length(&self, name: &str) -> Option<Result<usize, ()>>;
    fn instantiate(
        &mut self,
        base: TempPath,
        args: Vec<TypeExpr>,
        policy: bool,
        span: Span,
    ) -> Option<M::TypeIndex>;
}

pub fn resolve<M: Model>(cx: &mut impl Context<M>, (temp, span): TypeExpr) -> Option<M::TypeIndex> {
    let (temp, policy) = match temp {
        TempType::Resource { inner } => match *inner {
            (TempType::Generic { base, mut args }, _)
                if base.segments == ["Mem"] && !args.is_empty() =>
            {
                (
                    TempType::Resource {
                        inner: Box::new(args.remove(0)),
                    },
                    false,
                )
            }
            (named @ (TempType::Generic { .. } | TempType::Path(_)), _) => (named, true),
            inner => (
                TempType::Resource {
                    inner: Box::new(inner),
                },
                false,
            ),
        },
        other => (other, false),
    };
    if let TempType::Path(path) | TempType::Generic { base: path, .. } = &temp
        && let Some(ty) = MacroType::from_path(&path.segments, None)
    {
        cx.report(
            Error::InvalidArgument(format!(
                "Macro metadata type {ty} cannot be used as a runtime type"
            )),
            span,
        );
        return None;
    }
    match temp {
        TempType::Projection(owner, name) => {
            let owner = cx.resolve(*owner, false)?;
            cx.project(owner, name, span)
        }
        TempType::Associated(_, inner) => cx.resolve(*inner, true),
        TempType::MutableStr => Some(CompileType::mutable_str(cx.arena())),
        TempType::ConstStr => cx.string(),
        TempType::Function {
            writes,params,
            returns,
            variadic,
        } => cx.function(writes,params, returns, variadic),
        TempType::InferredResource => {
            cx.report(Error::MissingInitializer, span);
            None
        }
        TempType::ConstArgument(_) => {
            cx.report(
                Error::InvalidArgument("Expected a type argument".into()),
                span,
            );
            None
        }
        TempType::MetaArray {
            element,
            length: (length, _),
        } => {
            if let TempArrayLength::Path(path) = length
                && let [name] = path.segments.as_slice()
                && let Some(length) = cx.const_length(name)
            {
                let Ok(length) = length else {
                    cx.report(
                        Error::InvalidArgument(
                            "Array length must be a nonnegative integer representable as usize"
                                .into(),
                        ),
                        span,
                    );
                    return None;
                };
                return cx.resolve((TempType::Array { element, length }, span), false);
            }
            cx.report(Error::UnresolvedLength, span);
            None
        }
        TempType::Array { element, length } => {
            let plain_str = matches!(&element.0, TempType::Path(path) if path.segments == ["str"]);
            let mut element = cx.resolve(*element, true)?;
            // Arrays of plain str allow replacing views but not mutating bytes.
            if plain_str {
                element = cx.qualify(element, false);
            }
            let array = ListType::<M>::new(element, length);
            let types = cx.arena();
            Some(types.insert_type(array.format(types), CompileType::List(array)))
        }
        TempType::Path(path) => path_type(cx, &path.segments, policy, span),
        TempType::Generic { base, mut args } => {
            if policy
                && let Some(id) = cx.named(&base.segments.join("::"))
                && let Some(handle) = resource::<M>(cx.arena(), id)
                    .and_then(|view| view.members.first().map(|field| field.member_type))
            {
                if args.is_empty() {
                    cx.report(Error::Resource("expected a resource handle".into()), span);
                    return None;
                }
                let actual = cx.resolve(args.remove(0), true)?;
                if crate::type_check::<M>(handle, false, actual, cx.arena()) {
                    return Some(id);
                }
                cx.report(
                    Error::Resource("handle does not match the resource policy".into()),
                    span,
                );
                return None;
            }
            cx.instantiate(base, args, policy, span)
        }
        TempType::Resource { inner } => {
            let index = cx.resolve(*inner, true)?;
            let types = cx.arena();
            let ty = types.get_type(index);
            let CompileType::Ref(reference) = ty.unqualified(types) else {
                let found = ty.format(types);
                cx.report(Error::ExpectedReference(found), span);
                return None;
            };
            let reference = reference.clone().owned();
            Some(types.insert_type(reference.format(types), CompileType::Ref(reference)))
        }
        TempType::Reference { inner, mutable } => {
            let base = cx.resolve(*inner, true)?;
            let types = cx.arena();
            let reference = match types.get_type(base).unqualified(types) {
                CompileType::Ref(reference) if !reference.ownership => {
                    RefType::<M>::new(reference.base, reference.level + 1, mutable)
                }
                _ => RefType::<M>::new(base, 1, mutable),
            };
            Some(types.insert_type(reference.format(types), CompileType::Ref(reference)))
        }
    }
}

fn resource<M: Model>(
    types: &(impl Lookup<M> + ?Sized),
    id: M::TypeIndex,
) -> Option<crate::UnitView<'_, M>> {
    let CompileType::Unit(unit) = types.get_type(id).unqualified(types) else {
        return None;
    };
    let view = M::unit(unit);
    view.resource_policy.then_some(view)
}

fn path_type<M: Model>(
    cx: &mut impl Context<M>,
    segments: &[String],
    policy: bool,
    span: Span,
) -> Option<M::TypeIndex> {
    if let [prefix @ .., name] = segments
        && !prefix.is_empty()
    {
        let base = prefix.join("::");
        if let Some(owner) = cx.binding(&base).or_else(|| cx.named(&base)) {
            if cx.is_pack(owner) {
                cx.report(
                    Error::InvalidArgument(
                        "A projected Types pack must be expanded in a type list".into(),
                    ),
                    span,
                );
                return None;
            }
            return cx.project(owner, name.clone(), span);
        }
    }
    let path = segments.join("::");
    if policy {
        if let Some(id) = cx.named(&path)
            && resource::<M>(cx.arena(), id).is_some()
        {
            return Some(id);
        }
        cx.report(
            Error::Resource(format!("expected a resource policy, found `{path}`")),
            span,
        );
        return None;
    }
    if path == "str" {
        return cx.string();
    }
    if let Some(ty) = cx.binding(&path) {
        if cx.is_pack(ty) {
            cx.report(
                Error::InvalidArgument(
                    "A Types pack must be expanded in a type argument or function pointer parameter list"
                        .into(),
                ),
                span,
            );
            return None;
        }
        return Some(ty);
    }
    let Some(id) = cx.named(&path) else {
        cx.report(Error::UnknownType, span);
        return None;
    };
    let types = cx.arena();
    match types.get_type(id).unqualified(types) {
        CompileType::Str => Some(cx.qualify(id, true)),
        CompileType::Unit(unit) if M::unit(unit).resource_policy => {
            cx.report(
                Error::Resource(format!("use res<{path}> to own this resource")),
                span,
            );
            None
        }
        _ => Some(id),
    }
}

/// Check the selected template before resolving any arguments. A resource policy
/// takes a handle at the call site, then binds its pointee inside the template.
pub fn check_policy<M: Model>(unit: &M::UnitType, path: &str, policy: bool) -> Result<(), Error> {
    match (M::unit(unit).resource_policy, policy) {
        (true, false) => Err(Error::Resource(format!(
            "use res<{path}, HandleType> to own this resource"
        ))),
        (false, true) => Err(Error::Resource("expected a resource policy".into())),
        _ => Ok(()),
    }
}

/// Bind already expanded argument slots in declaration order. An unresolved
/// pack can intentionally leave a partial binding for const argument evaluation.
pub fn bind<M: Model>(
    unit: &M::UnitType,
    names: &[String],
    indices: &HashMap<String, M::GenericIndex>,
    mut args: Vec<M::TypeIndex>,
    types: &mut (impl Storage<M> + ?Sized),
) -> Result<HashMap<M::GenericIndex, M::TypeIndex>, Error>
where
    M::GenericIndex: std::hash::Hash,
{
    let view = M::unit(unit);
    if view.resource_policy
        && let Some(field) = view.members.first()
        && let CompileType::Ref(pattern) = types.get_type(field.member_type).unqualified(types)
    {
        let Some(CompileType::Ref(handle)) = args
            .first()
            .map(|id| types.get_type(*id).unqualified(types))
        else {
            return Err(Error::Resource("expected a reference handle".into()));
        };
        if handle.ownership || handle.mut_base != pattern.mut_base {
            return Err(Error::Resource(
                "handle does not match the resource reference pattern".into(),
            ));
        }
        args[0] = handle
            .clone()
            .deref(types)
            .ok_or_else(|| Error::Resource("expected a reference handle".into()))?;
    }
    let mut params = HashMap::new();
    for (name, mut ty) in names.iter().zip(args) {
        let index = *indices.get(name).ok_or(Error::UnknownGeneric)?;
        // Strip the outer value qualifier without discarding mut str.
        let value = types.get_type(ty);
        if let CompileType::Qualified { base, immut: true } = value
            && matches!(value.unqualified(types), CompileType::Str)
        {
            ty = *base;
        }
        params.insert(index, ty);
    }
    Ok(params)
}
