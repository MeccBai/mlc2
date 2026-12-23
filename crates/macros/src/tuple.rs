use super::*;
use reflection::MacroArgs;

impl Expander<'_> {
    pub(super) fn meta_path(&self, owner: usize, p: &TempPath, name: &str) -> bool {
        self.imports_meta(owner)
            && self
                .aliases
                .resolve(self.plan.targets[owner].module_name, p)
                .is_ok_and(|(terminal, _)| terminal == format!("std::meta::{name}"))
    }

    pub(super) fn materialize_tuple(&self, node: &mut Spanned<TempExpr>, owner: usize) {
        let Some((
            name,
            MacroArgs::Variadic {
                arguments, types, ..
            },
        )) = &self.pack
        else {
            return;
        };
        let TempExpr::Call {
            callee: TempCallee::Expr(callee),
            args,
        } = &node.0
        else {
            return;
        };
        let TempExpr::Path(base) = &callee.0 else {
            return;
        };
        let [(TempExpr::Path(pack), _)] = args.as_slice() else {
            return;
        };
        if pack.segments.as_slice() != [name.as_str()] || !self.meta_path(owner, base, "Tuple") {
            return;
        }
        node.0 = TempExpr::Init {
            target: Some((
                TempType::Generic {
                    base: base.clone(),
                    args: types.to_vec(),
                },
                node.1,
            )),
            values: arguments.iter().map(|arg| expr(arg, node.1)).collect(),
        };
    }

    pub(super) fn mark_spread(
        &self,
        node: &mut Spanned<TempExpr>,
        owner: usize,
    ) -> Result<(), String> {
        if let TempExpr::Call {
            callee: TempCallee::Expr(callee),
            args,
        } = &mut node.0
            && let TempExpr::Path(p) = &mut callee.0
            && self.meta_path(owner, p, "Args")
        {
            if args.len() != 1 {
                return Err("std::meta::Args expects one Tuple".into());
            }
            *p = path("$tuple_args");
        }
        Ok(())
    }

    pub(super) fn tuple_len(&self, ty: &Spanned<TempType>, owner: usize) -> Option<usize> {
        match &ty.0 {
            TempType::Generic { base, args } if self.meta_path(owner, base, "Tuple") => {
                Some(args.len())
            }
            _ => None,
        }
    }
    pub(super) fn tuple_shape(&self, node: &TempExpr, owner: usize) -> Option<usize> {
        match node {
            TempExpr::Group(v) => self.tuple_shape(&v.0, owner),
            TempExpr::Init {
                target: Some((TempType::Path(base) | TempType::Generic { base, .. }, _)),
                values,
            } if self.meta_path(owner, base, "Tuple") => Some(values.len()),
            TempExpr::Path(p) => self.tuple_locals.get(&p.segments.join("::")).copied(),
            TempExpr::Call { callee, .. } => {
                let p = match callee {
                    TempCallee::Expr(v) => {
                        let TempExpr::Path(p) = &v.0 else { return None };
                        p
                    }
                    TempCallee::GenericPath { path, .. } | TempCallee::PartialPath { path, .. } => {
                        path
                    }
                    _ => return None,
                };
                let (name, _) = self
                    .aliases
                    .resolve(self.plan.targets[owner].module_name, p)
                    .ok()?;
                self.tuple_returns.get(&name).copied()
            }
            _ => None,
        }
    }
    pub(super) fn tuple_params(&mut self, params: &[TempParam], owner: usize) {
        self.tuple_locals = params
            .iter()
            .filter_map(|p| Some((p.name.clone(), self.tuple_len(p.ty.as_ref()?, owner)?)))
            .collect();
    }

    // The macro needs its arity before type checking. Keep the original
    // expressions for the emitted call, where ELIR projects the receiver once.
    pub(super) fn spread_macro_args(
        &self,
        args: &mut Vec<Spanned<TempExpr>>,
        owner: usize,
    ) -> Result<Option<Vec<Spanned<TempExpr>>>, String> {
        let spread = |arg: &Spanned<TempExpr>| matches!(&arg.0,TempExpr::Call{callee:TempCallee::Expr(c),..} if matches!(&c.0,TempExpr::Path(p) if p.segments==["$tuple_args"]));
        if !args.iter().any(spread) {
            return Ok(None);
        }
        let original = std::mem::take(args);
        for arg in &original {
            if spread(arg)
                && let TempExpr::Call { args: inner, .. } = &arg.0
            {
                let receiver = &inner[0];
                let n=self.tuple_shape(&receiver.0,owner).ok_or("Cannot determine Tuple arity before macro expansion. Annotate the binding with its Tuple type")?;
                for i in 0..n {
                    args.push((
                        TempExpr::Member {
                            base: Box::new(receiver.clone()),
                            indirect: false,
                            name: format!("_{i}"),
                            name_span: arg.1,
                            generics: vec![],
                        },
                        arg.1,
                    ));
                }
            } else {
                args.push(arg.clone());
            }
        }
        Ok(Some(original))
    }
}
