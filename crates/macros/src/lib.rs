//! Macro expansion is a syntax-to-syntax phase, before runtime semantic analysis.
use mlc_semantic::ast::builtins::BuiltinModule;
use mlc_semantic::ast::symbols::UsingTable;
use mlc_syntax::{lexer::LineTable, parser::out::*};
use std::collections::{HashMap, HashSet};
use std::path::Path;

mod resolution;
mod signature;
use resolution::{Aliases, immediate};
mod editor;
mod inert;
pub use inert::inert;
mod meta;
mod pack;
mod substitute;
mod tuple;
pub use editor::{reflection_bindings, reflection_signature};
use substitute::substitute_scope;

mod func_call_expand;
mod interface_generate;
mod reflection;
mod static_control;

/// Source and import information required by macro expansion.
pub struct MacroContext<'a> {
    pub targets: Vec<MacroTarget<'a>>,
    pub order: Vec<usize>,
}

pub struct MacroTarget<'a> {
    pub id: usize,
    pub module_name: &'a str,
    pub file: &'a Path,
    pub input: TargetInput<'a>,
    pub usings: &'a UsingTable,
    pub requires: Vec<usize>,
    pub visible_imports: HashSet<usize>,
}

pub enum TargetInput<'a> {
    Source { text: &'a str, lines: &'a LineTable },
    Builtin(BuiltinModule),
    Declaration,
}

#[derive(Clone)]
struct Definition {
    owner: usize,
    pack: Option<pack::Pack>,
    value: TempMacroFunc,
}
struct Expander<'a> {
    plan: &'a MacroContext<'a>,
    definitions: HashMap<String, Definition>,
    tuple_locals: HashMap<String, usize>,
    tuple_returns: HashMap<String, usize>,
    helper_shapes: Vec<(String, usize)>,
    meta_owners: HashSet<usize>,
    generic_names: HashSet<String>,
    meta_calls: HashMap<String, Vec<TempInterfaceSymbol>>,
    meta_units: HashMap<String, TempUnit>,
    meta_enums: HashMap<String, TempEnum>,
    aliases: Aliases<'a>,
    visible: HashMap<usize, HashSet<usize>>,
    generated: Vec<(usize, TempGlobalStmt)>,
    serial: usize,
    signatures_only: bool,
    calls: Vec<MacroCallInfo>,
    issues: Vec<ExpansionIssue>,
    call_site: Option<(usize, Span)>,
    failed_call: Option<Span>,
    reflection: Option<reflection::Reflection>,
    loop_values: HashMap<String, reflection::MacroValue>,
    pack: Option<(String, reflection::MacroArgs)>,
}
fn path(name: &str) -> TempPath {
    TempPath {
        segments: name.split("::").map(str::to_owned).collect(),
    }
}
fn ty(name: &str, span: Span) -> Spanned<TempType> {
    (TempType::Path(path(name)), span)
}
// A source identifier cannot contain '$', including names declared inside
// the macro itself before its checked body gets a per-expansion namespace.
fn argument_name(index: usize) -> String {
    format!("__mlc__macro$arg${index}")
}

fn expr(name: &str, span: Span) -> Spanned<TempExpr> {
    (TempExpr::Path(path(name)), span)
}

#[allow(dead_code)]
#[derive(Clone)]
pub struct MacroCallInfo {
    pub owner: usize,
    pub span: Span,
    pub signature: String,
    pub parameters: Vec<(Span, String)>,
    pub definition: (usize, Span),
}
#[allow(dead_code)]
pub struct ExpansionIssue {
    pub owner: usize,
    pub span: Span,
    pub message: String,
}

pub struct Expansion {
    pub calls: Vec<MacroCallInfo>,
    pub issues: Vec<ExpansionIssue>,
}

pub fn expand(
    plan: &MacroContext<'_>,
    modules: &mut HashMap<usize, TempModule>,
) -> Result<(), String> {
    expand_indexed(plan, modules, false).map(|_| ())
}
pub fn expand_indexed(
    plan: &MacroContext<'_>,
    modules: &mut HashMap<usize, TempModule>,
    signatures_only: bool,
) -> Result<Expansion, String> {
    expand_inner(plan, modules, signatures_only, None)
}

/// A caller owns all helpers produced while expanding its body, including
/// helpers destined for a different module. Replaying only the caller's AST
/// would leave stale helpers on the provider or omit them altogether.
pub struct ExpandedBody {
    pub module: TempModule,
    pub helpers: Vec<(usize, TempGlobalStmt)>,
    pub next_serial: usize,
    pub shapes: Vec<(String, usize)>,
}

pub trait ExpansionCache {
    fn lookup(&self, id: usize, serial: usize, shapes: &[(String, usize)]) -> Option<ExpandedBody>;
    fn save(
        &self,
        id: usize,
        serial: usize,
        module: &TempModule,
        helpers: &[(usize, TempGlobalStmt)],
        next_serial: usize,
        shapes: &[(String, usize)],
        first_shape: usize,
    );
}

/// Compiler-only path. Editor clients need the complete call index, so always
/// execute the expansion in `expand_indexed`.
pub fn expand_cached(
    plan: &MacroContext<'_>,
    modules: &mut HashMap<usize, TempModule>,
    cache: &dyn ExpansionCache,
) -> Result<(), String> {
    expand_inner(plan, modules, false, Some(cache)).map(|_| ())
}

fn expand_inner(
    plan: &MacroContext<'_>,
    modules: &mut HashMap<usize, TempModule>,
    signatures_only: bool,
    cache: Option<&dyn ExpansionCache>,
) -> Result<Expansion, String> {
    let mut ex = Expander {
        plan,
        tuple_locals: HashMap::new(),
        tuple_returns: HashMap::new(),
        helper_shapes: Vec::new(),
        meta_owners: meta::normalize(plan, modules),
        definitions: HashMap::new(),
        generic_names: HashSet::new(),
        meta_calls: HashMap::new(),
        meta_units: HashMap::new(),
        meta_enums: HashMap::new(),
        aliases: Aliases::default(),
        visible: HashMap::new(),
        generated: vec![],
        serial: 0,
        signatures_only,
        calls: vec![],
        issues: vec![],
        call_site: None,
        failed_call: None,
        reflection: None,
        loop_values: HashMap::new(),
        pack: None,
    };
    for target in &plan.targets {
        for (item, span) in &modules[&target.id] {
            match item {
                TempGlobalStmt::MacroFunc(value) => {
                    let name = format!("{}::{}", target.module_name, value.name);
                    let pack = match pack::Pack::parse(&value.params) {
                        Ok(pack) => pack,
                        Err(e) => {
                            ex.issue(target.id, *span, format!("{name}!: {e}"))?;
                            continue;
                        }
                    };
                    if ex
                        .definitions
                        .insert(
                            name.clone(),
                            Definition {
                                pack,
                                owner: target.id,
                                value: value.clone(),
                            },
                        )
                        .is_some()
                    {
                        ex.issue(target.id, *span, format!("Duplicate macro {name}!"))?;
                    }
                }
                TempGlobalStmt::Interface(f)
                    if f.symbol.attributes.iter().any(|a| {
                        matches!(
                            a.as_str(),
                            "operator(Call)" | "operator(CallMut)" | "operator(CallOnce)"
                        )
                    }) =>
                {
                    if let Some((path, _)) = &f.symbol.owner {
                        let (key, _) = ex.aliases.resolve(target.module_name, path)?;
                        ex.meta_calls.entry(key).or_default().push(f.symbol.clone());
                    }
                }
                TempGlobalStmt::Unit(unit) => {
                    ex.meta_units.insert(
                        format!("{}::{}", target.module_name, unit.name),
                        unit.clone(),
                    );
                }
                TempGlobalStmt::Enum(enumeration) => {
                    ex.meta_enums.insert(
                        format!("{}::{}", target.module_name, enumeration.name),
                        enumeration.clone(),
                    );
                }
                TempGlobalStmt::Generic(value) => {
                    ex.generic_names
                        .insert(format!("{}::{}", target.module_name, value.name));
                }
                TempGlobalStmt::Using(value) => ex.aliases.register(target, value),
                _ => {}
            }
        }
        let mut visible = HashSet::from([target.id]);
        visible.extend(target.visible_imports.iter().copied());
        ex.visible.insert(target.id, visible);
    }
    for (&id, module) in modules.iter() {
        for (item, _) in module {
            if let TempGlobalStmt::Func(f) = item
                && let Some(ty) = &f.symbol.return_type
                && let Some(n) = ex.tuple_len(ty, id)
            {
                ex.tuple_returns.insert(
                    format!("{}::{}", plan.targets[id].module_name, f.symbol.name),
                    n,
                );
            }
        }
    }
    // Preserve resolved macro aliases even if a later expansion fails.
    for (&id, module) in modules.iter_mut() {
        for (item, _) in module {
            if let TempGlobalStmt::Using(alias) = item
                && let TempType::Path(path) = &alias.target.0
                && let Ok(name) = ex.binding_name(path, id)
                && let Some(definition) = ex.definitions.get(&name)
            {
                alias.macro_target = definition.owner == id
                    || (definition.value.visibility == TempVisibility::Export
                        && ex.visible[&id].contains(&definition.owner));
            }
        }
    }
    let mut expanded = HashMap::with_capacity(modules.len());
    for &id in &plan.order {
        let serial = ex.serial;
        if let Some(saved) = cache.and_then(|cache| cache.lookup(id, serial, &ex.helper_shapes)) {
            ex.serial = saved.next_serial;
            ex.generated.extend(saved.helpers);
            ex.tuple_returns.extend(saved.shapes.iter().cloned());
            ex.helper_shapes.extend(saved.shapes);
            expanded.insert(id, saved.module);
            continue;
        }
        let first_helper = ex.generated.len();
        let first_shape = ex.helper_shapes.len();
        let module = expanded.entry(id).or_insert_with(|| modules[&id].clone());
        module.retain(|(item, _)| !matches!(item, TempGlobalStmt::MacroFunc(_)));
        let mut constants = HashMap::new();
        for (item, _) in module.iter() {
            if let TempGlobalStmt::Variable(variable) = item {
                if let Some(value) = constant_string(&variable.initializer, &constants) {
                    if variable.ty.is_none() || ex.is_str_type(variable.ty.as_ref(), id) {
                        constants.insert(variable.name.clone(), value);
                    }
                }
            }
        }
        let mut dropped = Vec::new();
        for (i, (item, span)) in module.iter_mut().enumerate() {
            match item {
                TempGlobalStmt::Func(function) => {
                    if let Some(scope) = &mut function.body {
                        ex.tuple_params(&function.symbol.params, id);
                        ex.scope(scope, id, &constants, 0)?;
                        ex.tuple_locals.clear();
                    }
                }
                TempGlobalStmt::Interface(function) => {
                    if let Some(scope) = &mut function.body {
                        ex.tuple_params(&function.symbol.params, id);
                        ex.scope(scope, id, &constants, 0)?;
                        ex.tuple_locals.clear();
                    }
                }
                TempGlobalStmt::Variable(variable) => {
                    let checkpoint = (ex.generated.len(), ex.calls.len());
                    if let Err(message) =
                        ex.expression(&mut variable.initializer, id, &constants, 0)
                    {
                        let site = ex.failed_call.take().unwrap_or(*span);
                        ex.issue(id, site, message)?;
                        ex.generated.truncate(checkpoint.0);
                        ex.calls.truncate(checkpoint.1);
                        dropped.push(i);
                    }
                }
                _ => {}
            }
        }
        for i in dropped.into_iter().rev() {
            module.remove(i);
        }
        if let Some(cache) = cache {
            cache.save(
                id,
                serial,
                module,
                &ex.generated[first_helper..],
                ex.serial,
                &ex.helper_shapes,
                first_shape,
            );
        }
    }
    ex.macro_interface_generate(&mut expanded)?;
    for (id, item) in ex.generated {
        expanded.get_mut(&id).unwrap().push((item, (0..0).into()));
    }
    *modules = expanded;
    Ok(Expansion {
        calls: ex.calls,
        issues: ex.issues,
    })
}
impl Expander<'_> {
    fn origin(&self, definition: usize) -> Box<MacroOrigin> {
        let (owner, span) = self.call_site.expect("macro body has a call site");
        Box::new(MacroOrigin {
            definition: self.plan.targets[definition].module_name.to_owned(),
            caller: self.plan.targets[owner].file.display().to_string(),
            span,
        })
    }

    fn issue(&mut self, owner: usize, span: Span, message: String) -> Result<(), String> {
        if !self.signatures_only {
            return Err(message);
        }
        self.issues.push(ExpansionIssue {
            owner,
            span,
            message,
        });
        Ok(())
    }

    fn macro_evaluator<'a>(
        &'a self,
        constants: &'a HashMap<String, Spanned<TempExpr>>,
        owner: usize,
    ) -> reflection::Evaluator<'a> {
        reflection::Evaluator {
            loop_values: &self.loop_values,
            aliases: &self.aliases,
            reflection: self.reflection.as_ref(),
            generic_names: &self.generic_names,
            calls: &self.meta_calls,
            units: &self.meta_units,
            enums: &self.meta_enums,
            module: self.plan.targets[owner].module_name,
            pack: self.pack.as_ref().map(|(name, args)| (name.as_str(), args)),
            constants,
        }
    }

    fn is_str_type(&self, ty: Option<&Spanned<TempType>>, owner: usize) -> bool {
        let path = match ty {
            Some((TempType::Path(path), _)) => path,
            Some((TempType::ConstStr, _)) => return true,
            _ => return false,
        };
        path.segments == ["str"]
            || self
                .aliases
                .resolve(self.plan.targets[owner].module_name, path)
                .is_ok_and(|(target, _)| target == "str")
    }

    fn scope(
        &mut self,
        scope: &mut TempScope,
        owner: usize,
        constants: &HashMap<String, Spanned<TempExpr>>,
        depth: usize,
    ) -> Result<(), String> {
        let outer_tuples = self.tuple_locals.clone();
        let mut constants = constants.clone();
        for (statement, span) in &mut scope.statements {
            let checkpoint = (self.generated.len(), self.calls.len());
            let result = self.expand_statement(statement, *span, owner, &mut constants, depth);
            if let Err(message) = result {
                if !self.signatures_only || self.call_site.is_some() {
                    return Err(message);
                }
                // Roll back helpers emitted by nested calls in the failed statement.
                self.generated.truncate(checkpoint.0);
                self.calls.truncate(checkpoint.1);
                let site = self.failed_call.take().unwrap_or(*span);
                self.issue(owner, site, message)?;
                *statement = TempStmt::Anonymous(TempScope {
                    origin: None,
                    statements: vec![],
                });
            }
        }
        self.tuple_locals = outer_tuples;
        Ok(())
    }
    fn expand_statement(
        &mut self,
        statement: &mut TempStmt,
        span: Span,
        owner: usize,
        constants: &mut HashMap<String, Spanned<TempExpr>>,
        depth: usize,
    ) -> Result<(), String> {
        if self.static_control(statement, owner, constants, depth)? {
            return Ok(());
        }
        if self.reflect_statement(statement, span, owner, constants, depth)? {
            return Ok(());
        }
        match statement {
            TempStmt::Variable(v) => {
                if let Some(ty) = &mut v.ty {
                    self.expand_type_metadata(ty, constants, owner)?;
                }
                if matches!(
                    self.macro_evaluator(constants, owner)
                        .evaluate(&v.initializer, 0)?,
                    reflection::MacroValue::Arg(_)
                        | reflection::MacroValue::Type(_)
                        | reflection::MacroValue::Generic(_)
                        | reflection::MacroValue::ConcreteType(_)
                        | reflection::MacroValue::Types(_)
                        | reflection::MacroValue::Values(_)
                        | reflection::MacroValue::Value(_)
                        | reflection::MacroValue::Literal(_)
                        | reflection::MacroValue::Name(_)
                        | reflection::MacroValue::Args(_)
                ) {
                    if v.value_type != mlc_syntax::ValueType::Constant {
                        return Err("A macro value must use a const binding".into());
                    }
                    constants.insert(v.name.clone(), v.initializer.clone());
                    *statement = TempStmt::Anonymous(TempScope {
                        origin: None,
                        statements: vec![],
                    });
                    return Ok(());
                }
                self.expression(&mut v.initializer, owner, constants, depth)?;
                self.tuple_locals.remove(&v.name);
                if let Some(n) =
                    v.ty.as_ref()
                        .and_then(|t| self.tuple_len(t, owner))
                        .or_else(|| self.tuple_shape(&v.initializer.0, owner))
                {
                    self.tuple_locals.insert(v.name.clone(), n);
                }
                if v.value_type == mlc_syntax::ValueType::Constant
                    || ((v.ty.is_none() || self.is_str_type(v.ty.as_ref(), owner))
                        && constant_string(&v.initializer, constants).is_some())
                {
                    constants.insert(v.name.clone(), v.initializer.clone());
                } else {
                    constants.remove(&v.name);
                }
            }
            TempStmt::Assignment { target, value }
            | TempStmt::CompoundAssignment { target, value, .. } => {
                self.expression(target, owner, constants, depth)?;
                self.expression(value, owner, constants, depth)?;
            }
            TempStmt::Tail(v) | TempStmt::Expression(v) => {
                self.expression(v, owner, constants, depth)?
            }
            TempStmt::Return(Some(v)) => self.expression(v, owner, constants, depth)?,
            TempStmt::If {
                condition,
                then_scope,
                else_scope,
            } => {
                self.expression(condition, owner, constants, depth)?;
                self.scope(then_scope, owner, constants, depth)?;
                if let Some(scope) = else_scope {
                    self.scope(scope, owner, constants, depth)?;
                }
            }
            TempStmt::While { condition, scope } => {
                self.expression(condition, owner, constants, depth)?;
                self.scope(scope, owner, constants, depth)?;
            }
            TempStmt::For {
                iterator, scope, ..
            } => {
                self.expression(iterator, owner, constants, depth)?;
                self.scope(scope, owner, constants, depth)?;
            }
            TempStmt::Environment { bindings, scope } => {
                for binding in bindings {
                    self.expression(&mut binding.value, owner, constants, depth)?;
                }
                self.scope(scope, owner, constants, depth)?;
            }
            TempStmt::Anonymous(scope) => self.scope(scope, owner, constants, depth)?,
            TempStmt::StaticMatch { value, branches } | TempStmt::Match { value, branches } => {
                self.expression(value, owner, constants, depth)?;
                for (pattern, scope) in branches {
                    if let TempMatchPattern::Expression(v) = pattern {
                        self.expression(v, owner, constants, depth)?;
                    }
                    self.scope(scope, owner, constants, depth)?;
                }
            }
            TempStmt::VariantMatch {
                value, branches, ..
            } => {
                self.expression(value, owner, constants, depth)?;
                for (_, scope) in branches {
                    self.scope(scope, owner, constants, depth)?;
                }
            }
            TempStmt::MacroFor { .. } => {
                return Err("static for is only valid inside a macro function".into());
            }
            TempStmt::MacroAssert(_) => {}
            TempStmt::Precheck { check, .. } => {
                if let Some(binding) = &mut check.binding {
                    self.expression(&mut binding.initializer, owner, constants, depth)?;
                }
                self.expression(&mut check.value, owner, constants, depth)?;
                if let Some(block) = &mut check.handler {
                    self.scope(block, owner, constants, depth + 1)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn expression(
        &mut self,
        node: &mut Spanned<TempExpr>,
        owner: usize,
        constants: &HashMap<String, Spanned<TempExpr>>,
        depth: usize,
    ) -> Result<(), String> {
        let call = match &node.0 {
            TempExpr::MacroCall { path, .. } => Some((path.segments.join("::"), node.1)),
            _ => None,
        };
        self.expand_expression(node, owner, constants, depth)
            .map_err(|error| {
                let Some((name, span)) = call else {
                    return error;
                };
                if self.call_site.is_none() {
                    self.failed_call.get_or_insert(span);
                }
                let target = &self.plan.targets[owner];
                let position = match &target.input {
                    TargetInput::Source { lines, .. } => lines.span_start(span),
                    _ => None,
                };
                let file = target.file.display();
                if let Some(position) = position {
                    format!(
                        "{error}\n  at {name}! ({file}:{}:{})",
                        position.line, position.column
                    )
                } else {
                    format!(
                        "{error}\n  at {name}! ({file}, bytes {}..{})",
                        span.start, span.end
                    )
                }
            })
    }

    fn expand_expression(
        &mut self,
        node: &mut Spanned<TempExpr>,
        owner: usize,
        constants: &HashMap<String, Spanned<TempExpr>>,
        depth: usize,
    ) -> Result<(), String> {
        if depth > 64 {
            return Err("Macro expansion exceeded 64 nested calls".into());
        }
        // The concrete field list can depend on an instantiated type pack.
        if let TempExpr::Control(stmt) = &mut node.0
            && let TempStmt::MacroFor { sequence, .. } = &mut **stmt
        {
            if let TempExpr::Path(path) = &sequence.0
                && let [name] = path.segments.as_slice()
                && let Some(value) = constants.get(name)
            {
                *sequence = value.clone();
            }
            return Ok(());
        }
        self.materialize_tuple(node, owner);
        self.mark_spread(node, owner)?;
        self.reflect_expression(node, constants, owner)?;
        match &mut node.0 {
            TempExpr::Control(stmt) => {
                let mut block = TempScope {
                    origin: None,
                    statements: vec![((**stmt).clone(), node.1)],
                };
                self.scope(&mut block, owner, constants, depth)?;
                **stmt = block.statements.remove(0).0;
            }
            TempExpr::Group(v) | TempExpr::Unary { value: v, .. } => {
                self.expression(v, owner, constants, depth)?
            }
            TempExpr::Binary { operands, .. }
            | TempExpr::Array(operands)
            | TempExpr::Init {
                values: operands, ..
            } => {
                for v in operands {
                    self.expression(v, owner, constants, depth)?;
                }
            }
            TempExpr::Member { base, .. } => self.expression(base, owner, constants, depth)?,
            TempExpr::Call { callee, args } => {
                if let TempCallee::Expr(v) = callee {
                    self.expression(v, owner, constants, depth)?;
                }
                for v in args {
                    self.expression(v, owner, constants, depth)?;
                }
            }
            TempExpr::MacroCall { .. } => {
                self.macro_func_call_expand(node, owner, constants, depth)?;
            }
            _ => {}
        }
        Ok(())
    }
}
fn constant_string(
    value: &Spanned<TempExpr>,
    constants: &HashMap<String, Spanned<TempExpr>>,
) -> Option<Spanned<TempExpr>> {
    let value = immediate(value, constants, false).ok()?;
    matches!(
        value.0,
        TempExpr::Literal {
            kind: TempLiteralKind::String,
            ..
        }
    )
    .then(|| value.clone())
}

fn args_count(count: u64, span: Span) -> TempExpr {
    TempExpr::Call {
        callee: TempCallee::GenericPath {
            path: path("cast"),
            args: vec![ty("u64", span)],
        },
        args: vec![(
            TempExpr::Literal {
                kind: TempLiteralKind::Integer,
                text: count.to_string(),
            },
            span,
        )],
    }
}
