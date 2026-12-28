//! Expand lexical type names once, before both symbolic and concrete solving.
//! Keep the declarations themselves: even an unused RHS must resolve.
use mlc_syntax::parser::{
    out::{
        CapabilityExpr as Expr, Span, Spanned, TempConstraints as Rule, TempGeneric, TempPath,
        TempType as Type,
    },
    visit::{Visit, Visitor},
};
use std::collections::{HashMap, HashSet};

type Result = std::result::Result<(), (Span, String)>;
type Ty = Spanned<Type>;

pub fn expand(def: &mut TempGeneric) -> Result {
    let mut reserved = HashSet::new();
    def.visit_interfaces(|_, _, rules| {
        for (rule, _) in rules {
            if let Rule::Alias(name, _) = rule {
                reserved.insert(name.clone());
            }
        }
    });
    if reserved.is_empty() {
        return Ok(());
    }
    let mut params: HashSet<_> = def.parameters.iter().map(|p| p.name.clone()).collect();
    params.insert("Self".into());
    let mut scope = Scope {
        reserved: &reserved,
        params: &params,
        names: HashMap::new(),
    };
    if let Some((expr, _)) = &mut def.expression {
        scope.expression(expr)?;
    }
    Ok(())
}

#[derive(Clone)]
struct Scope<'a> {
    reserved: &'a HashSet<String>,
    params: &'a HashSet<String>,
    names: HashMap<String, Type>,
}

impl Scope<'_> {
    fn expression(&mut self, expr: &mut Expr) -> Result {
        match expr {
            Expr::MacroUnit { unit, .. } => {
                return Err((
                    unit.1,
                    format!(
                        "Unresolved macro unit requirement {}",
                        unit.0.segments.join("::")
                    ),
                ));
            }
            Expr::And(a, b) => {
                self.expression(&mut a.0)?;
                self.expression(&mut b.0)?;
            }
            Expr::Or(a, b) => {
                let mut right = self.clone();
                self.expression(&mut a.0)?;
                right.expression(&mut b.0)?;
                self.names.retain(|key, ty| {
                    right
                        .names
                        .get(key)
                        .is_some_and(|other| same_binding(ty, other))
                });
            }
            Expr::Equal(a, b) => {
                self.ty(a)?;
                self.ty(b)?;
            }
            Expr::Call(_, args) => {
                for arg in args {
                    self.ty(arg)?;
                }
            }
            Expr::All {
                source, predicate, ..
            } => {
                self.ty(source)?;
                self.ty(predicate)?;
            }
            Expr::Interface {
                target,
                parameters,
                requirements,
            } => {
                self.ty(target)?;
                let mut local = self.clone();
                local.names.insert("Self".into(), target.0.clone());
                for p in parameters.iter_mut() {
                    if local.names.contains_key(&p.name) {
                        return Err((p.name_span, format!("duplicate local type `{}`", p.name)));
                    }
                    for ty in &mut p.constraint_args {
                        local.ty(ty)?;
                    }
                }
                for (rule, span) in requirements {
                    match rule {
                        Rule::Alias(name, rhs) => {
                            if self.params.contains(name)
                                || local.names.contains_key(name)
                                || parameters.iter().any(|p| p.name == *name)
                            {
                                return Err((*span, format!("duplicate local type `{name}`")));
                            }
                            local.ty(rhs)?;
                            local.names.insert(name.clone(), rhs.0.clone());
                            self.names.insert(name.clone(), rhs.0.clone());
                        }
                        Rule::Using(name) => {
                            if local.names.contains_key(name) {
                                return Err((*span, format!("duplicate local type `{name}`")));
                            }
                            // A later alias may refer to the short name even
                            // when its expansion is used outside this interface.
                            local
                                .names
                                .insert(name.clone(), project(target.0.clone(), name, *span));
                        }
                        Rule::Interface(m) => {
                            for p in &mut m.params {
                                if let Some(t) = &mut p.ty {
                                    local.ty(t)?;
                                }
                            }
                            if let Some(t) = &mut m.return_type {
                                local.ty(t)?;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }

    fn ty(&self, (ty, span): &mut Ty) -> Result {
        match ty {
            Type::Path(p) => {
                if let Some((root, tail)) = p.segments.split_first() {
                    if let Some(value) = self.names.get(root) {
                        let mut value = value.clone();
                        for name in tail {
                            value = project(value, name, *span);
                        }
                        *ty = value;
                    } else if self.reserved.contains(root) && !self.params.contains(root) {
                        return Err((
                            *span,
                            format!("type alias `{root}` is not available in this branch"),
                        ));
                    }
                }
            }
            Type::Generic { args, .. } => {
                for t in args {
                    self.ty(t)?;
                }
            }
            Type::Function {
                params, returns, ..
            } => {
                for t in params {
                    self.ty(t)?;
                }
                if let Some(t) = returns {
                    self.ty(t)?;
                }
            }
            Type::Projection(t, _)
            | Type::Associated(_, t)
            | Type::Reference { inner: t, .. }
            | Type::Resource { inner: t }
            | Type::Array { element: t, .. }
            | Type::MetaArray { element: t, .. } => self.ty(t)?,
            Type::ConstArgument(_) | Type::InferredResource | Type::MutableStr | Type::ConstStr => {
            }
        }
        Ok(())
    }
}

// Compare expanded signature syntax without source positions. In particular,
// projecting a reference and referencing a projection can print identically.
fn same_binding(a: &Type, b: &Type) -> bool {
    fn sequence(a: &[Ty], b: &[Ty]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_binding(&x.0, &y.0))
    }
    use Type::*;
    match (a, b) {
        (Generic { base: x, args: lhs }, Generic { base: y, args: rhs }) => {
            x == y && sequence(lhs, rhs)
        }
        (
            Function {
                params: x,
                returns: lhs,
                variadic: v,
                writes: left_writes,
            },
            Function {
                params: y,
                returns: rhs,
                variadic: w,
                writes: right_writes,
            },
        ) => {
            left_writes == right_writes
                && v == w
                && sequence(x, y)
                && match (lhs, rhs) {
                    (Some(l), Some(r)) => same_binding(&l.0, &r.0),
                    (None, None) => true,
                    _ => false,
                }
        }
        (
            Reference {
                inner: x,
                mutable: l,
            },
            Reference {
                inner: y,
                mutable: r,
            },
        ) => l == r && same_binding(&x.0, &y.0),
        (
            Array {
                element: x,
                length: l,
            },
            Array {
                element: y,
                length: r,
            },
        ) => l == r && same_binding(&x.0, &y.0),
        (
            MetaArray {
                element: x,
                length: l,
            },
            MetaArray {
                element: y,
                length: r,
            },
        ) => l.0 == r.0 && same_binding(&x.0, &y.0),
        (Resource { inner: x }, Resource { inner: y }) => same_binding(&x.0, &y.0),
        (Projection(x, l), Projection(y, r)) => l == r && same_binding(&x.0, &y.0),
        (Associated(l, x), Associated(r, y)) => l == r && same_binding(&x.0, &y.0),
        // Paths, string types, inferred resources and literal constant arguments
        // in signature syntax have no nested spans.
        _ => a == b,
    }
}

fn project(mut base: Type, name: &str, span: Span) -> Type {
    if let Type::Path(path) = &mut base {
        path.segments.push(name.to_owned());
        base
    } else {
        Type::Projection(Box::new((base, span)), name.to_owned())
    }
}

// Extract the same projection paths for summary facts and public lookup.
pub(crate) fn projections(ty: &Type) -> Vec<TempPath> {
    #[derive(Default)]
    struct Paths(Vec<TempPath>);
    impl Visitor for Paths {
        fn path(&mut self, path: &TempPath) {
            if path.segments.len() > 1 {
                self.0.push(path.clone());
            }
        }
    }
    let mut paths = Paths::default();
    ty.visit(&mut paths);
    paths.0
}
