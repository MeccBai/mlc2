//! Declaration-site checking for explicit dispatch tables.
use super::{
    Config, ExportSymbol, GenericIndex, TypeIndex,
    arena::InterfaceIndex,
    builtins::Builtin,
    symbol_name::SymbolName,
    symbols::Resolution,
    types::{
        CompileType, TypeContext, TypeLookup, UnitType,
        base_type::DataType,
        unit_type::{Deconstruct, UnitMember},
    },
};
use crate::{
    diagnostic::error::{CompileError, IllegalUseError},
    parser::out::{Span, TempCallee, TempExpr, TempPath, TempType, TempVar},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contract {
    pub template: GenericIndex,
    pub args: Vec<TypeIndex>,
    pub name: String,
    pub slots: Vec<UnitMember>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pointer {
    pub contract: Contract,
    pub mutable: bool,
    pub policy: Option<String>,
    pub row: TypeIndex,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub concrete: TypeIndex,
    pub methods: Vec<InterfaceIndex>,
    pub resource: Option<TypeIndex>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    pub exported: bool,
    pub contract: Contract,
    pub rows: Vec<Row>,
    pub policy: Option<String>,
}

fn reject<T>(config: &mut Config, span: Span, name: impl Into<String>) -> Option<T> {
    config.submit_error(
        CompileError::IllegalUse(IllegalUseError::InvalidDispatch {
            reason: name.into(),
        }),
        span,
    );
    None
}
pub(crate) fn builtin(config: &Config, path: &TempPath, s: &dyn Resolution) -> Option<Builtin> {
    let path = path.segments.join("::");
    let path = s.using_target(config, &path).unwrap_or(path);
    let ExportSymbol::Function { index, generic } = s.named_export(config, &path)? else {
        return None;
    };
    s.get_function(index, generic).builtin()
}
fn field(name: &str, member_type: TypeIndex) -> UnitMember {
    UnitMember {
        name: name.into(),
        member_type,
        public: false,
    }
}
pub fn pointer(ty: TypeIndex, s: &(impl TypeLookup + ?Sized)) -> Option<&Pointer> {
    if ty.is_empty() {
        return None;
    }
    match s.get_type(ty).unqualified(s) {
        CompileType::Unit(u) => u.dispatch.as_ref(),
        _ => None,
    }
}
impl Pointer {
    pub fn accepts(&self, src: &Self) -> bool {
        self.contract.template == src.contract.template
            && self.contract.name == src.contract.name
            && (!self.mutable || src.mutable)
            && (self.policy.is_none()
                || (self.policy == src.policy
                    && (self.mutable == src.mutable || self.policy.as_deref() == Some("Mem"))))
    }
}
pub(crate) fn pointer_type(
    contract: Contract,
    mutable: bool,
    policy: Option<String>,
    s: &mut dyn Resolution,
) -> TypeIndex {
    let mut name = format!(
        "std::meta::{}<{}>",
        if mutable { "VMutPtr" } else { "VPtr" },
        contract.name
    );
    if let Some(p) = &policy {
        name = format!("res<{p},{name}>");
    }
    if let Some(id) = s.local_type(&name) {
        return id;
    }
    let byte = s.get_base(DataType::Integer, 8, false);
    let data = byte.make_ref(s, mutable);
    let row_name = format!("$slots<{}>", contract.name);
    let row = if let Some(id) = s.local_type(&row_name) {
        id
    } else {
        let mut row = UnitType::empty();
        row.name = row_name.clone();
        row.exported = true;
        row.members = contract.slots.clone();
        s.insert_type(row_name, CompileType::Unit(row))
    };
    let mut u = UnitType::empty();
    u.name = name.clone();
    u.exported = true;
    u.members = vec![
        field("$data", data),
        field("$slots", row.make_ref(s, false)),
    ];
    if policy.as_deref() == Some("Mem") {
        u.members.push(field(
            "$count",
            s.get_base(DataType::Integer, s.target_layout().ptr_size * 8, false),
        ));
    }
    if policy.is_some() {
        let CompileType::Unit(layout) = s.get_type(row) else {
            unreachable!()
        };
        u.deconstruct = Some(Deconstruct {
            indirect: Some((1, layout.members.len())),
            name: SymbolName::deconstruct(&name),
            members: vec![],
        });
    }
    u.dispatch = Some(Pointer {
        contract,
        mutable,
        policy,
        row,
    });
    s.insert_type(name, CompileType::Unit(u))
}
pub(crate) fn resolve_pointer(
    config: &mut Config,
    ty: &TempType,
    s: &mut dyn Resolution,
    _cx: &dyn TypeContext,
    span: Span,
) -> Option<Option<TypeIndex>> {
    let ty = match ty {
        TempType::Resource { inner } => match &inner.0 {
            TempType::Generic { base, args }
                if args.len() == 1
                    && !matches!(
                        builtin(config, base, s),
                        Some(Builtin::VPtr | Builtin::VMutPtr)
                    ) =>
            {
                &args[0].0
            }
            other => other,
        },
        other => other,
    };
    let TempType::Generic { base, .. } = ty else {
        return None;
    };
    match builtin(config, base, s)? {
        Builtin::VPtr | Builtin::VMutPtr => Some(reject(
            config,
            span,
            "virtual pointers require a verified generic contract",
        )),
        _ => None,
    }
}
pub(crate) fn tables(
    config: &mut Config,
    s: &mut dyn Resolution,
    globals: Vec<TempVar>,
) -> Vec<TempVar> {
    let mut ordinary = vec![];
    for g in globals {
        let path = match &g.initializer.0 {
            TempExpr::Call {
                callee: TempCallee::GenericPath { path, .. },
                ..
            } => Some(path),
            TempExpr::Call {
                callee: TempCallee::Expr(expr),
                ..
            } => match &expr.0 {
                TempExpr::Path(path) => Some(path),
                _ => None,
            },
            _ => None,
        };
        if matches!(
            path.and_then(|p| builtin(config, p, s)),
            Some(Builtin::VTable | Builtin::ResVTable)
        ) {
            reject::<()>(
                config,
                g.initializer.1,
                "virtual tables require a verified generic contract",
            );
        } else {
            ordinary.push(g);
        }
    }
    ordinary
}
