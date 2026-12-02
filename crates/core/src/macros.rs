//! Macro expansion is a syntax-to-syntax phase, before runtime semantic analysis.
use crate::{ast::builtins::BuiltinModule, lexer::LineTable, parser::out::*};
use std::collections::{HashMap, HashSet};
use std::path::Path;

mod macro_func_call_expand;
mod macro_interface_generate;
mod reflection;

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
    value: TempMacroFunc,
}
struct Expander<'a> {
    plan: &'a MacroContext<'a>,
    definitions: HashMap<String, Definition>,
    aliases: HashMap<String, (String, bool)>,
    visible: HashMap<usize, HashSet<usize>>,
    generated: Vec<(usize, TempGlobalStmt)>,
    serial: usize,
    signatures_only: bool,
    calls: Vec<MacroCallInfo>,
    reflection: Option<reflection::Reflection>,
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
) -> Result<Vec<MacroCallInfo>, String> {
    let mut ex = Expander {
        plan,
        definitions: HashMap::new(),
        aliases: HashMap::new(),
        visible: HashMap::new(),
        generated: vec![],
        serial: 0,
        signatures_only,
        calls: vec![],
        reflection: None,
        pack: None,
    };
    for target in &plan.targets {
        for (item, _) in &modules[&target.id] {
            match item {
                TempGlobalStmt::MacroFunc(value) => {
                    let name = format!("{}::{}", target.module_name, value.name);
                    if ex
                        .definitions
                        .insert(
                            name.clone(),
                            Definition {
                                owner: target.id,
                                value: value.clone(),
                            },
                        )
                        .is_some()
                    {
                        return Err(format!("Duplicate macro {name}!"));
                    }
                }
                TempGlobalStmt::Using(value) => {
                    if let TempType::Path(p) = &value.target.0 {
                        ex.aliases.insert(
                            format!("{}::{}", target.module_name, value.name),
                            (
                                p.segments.join("::"),
                                value.visibility == TempVisibility::Export,
                            ),
                        );
                    }
                }
                _ => {}
            }
        }
        let mut visible = HashSet::from([target.id]);
        visible.extend(target.visible_imports.iter().copied());
        ex.visible.insert(target.id, visible);
    }
    for &id in &plan.order {
        let mut module = modules.remove(&id).unwrap();
        module.retain(|(item, _)| !matches!(item, TempGlobalStmt::MacroFunc(_)));
        let mut constants = HashMap::new();
        for (item, _) in &module {
            if let TempGlobalStmt::Variable(variable) = item {
                if let Some(value) = constant_string(&variable.initializer, &constants) {
                    if variable.ty.is_none() || ex.is_str_type(variable.ty.as_ref(), id) {
                        constants.insert(variable.name.clone(), value);
                    }
                }
            }
        }
        for (item, _) in &mut module {
            match item {
                TempGlobalStmt::Func(function) => {
                    if let Some(scope) = &mut function.body {
                        ex.scope(scope, id, &constants, 0)?;
                    }
                }
                TempGlobalStmt::Interface(function) => {
                    if let Some(scope) = &mut function.body {
                        ex.scope(scope, id, &constants, 0)?;
                    }
                }
                TempGlobalStmt::Variable(variable) => {
                    ex.expression(&mut variable.initializer, id, &constants, 0)?
                }
                _ => {}
            }
        }
        modules.insert(id, module);
    }
    ex.macro_interface_generate(modules)?;
    for (id, item) in ex.generated {
        modules.get_mut(&id).unwrap().push((item, (0..0).into()));
    }
    Ok(ex.calls)
}
impl Expander<'_> {
    fn macro_evaluator<'a>(
        &'a self,
        constants: &'a HashMap<String, Spanned<TempExpr>>,
    ) -> reflection::Evaluator<'a> {
        reflection::Evaluator {
            reflection: self.reflection.as_ref(),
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
        let mut name = path.segments.join("::");
        for _ in 0..64 {
            if name == "str" {
                return true;
            }
            if !name.contains("::") {
                name = format!("{}::{name}", self.plan.targets[owner].module_name);
            }
            let Some((target, _)) = self.aliases.get(&name) else {
                return false;
            };
            name = target.clone();
        }
        false
    }

    fn scope(
        &mut self,
        scope: &mut TempScope,
        owner: usize,
        constants: &HashMap<String, Spanned<TempExpr>>,
        depth: usize,
    ) -> Result<(), String> {
        let mut constants = constants.clone();
        for (statement, span) in &mut scope.statements {
            if self.reflect_statement(statement, *span, owner, &constants, depth)? {
                continue;
            }
            match statement {
                TempStmt::Variable(v) => {
                    if matches!(
                        self.macro_evaluator(&constants)
                            .evaluate(&v.initializer, 0)?,
                        reflection::MacroValue::Arg(_)
                            | reflection::MacroValue::Type(_)
                            | reflection::MacroValue::Name(_)
                            | reflection::MacroValue::Args(_)
                    ) {
                        if v.value_type != crate::ast::types::ValueType::Constant {
                            return Err("A macro value must use a const binding".into());
                        }
                        constants.insert(v.name.clone(), v.initializer.clone());
                        *statement = TempStmt::Anonymous(TempScope { statements: vec![] });
                        continue;
                    }
                    self.expression(&mut v.initializer, owner, &constants, depth)?;
                    if v.value_type == crate::ast::types::ValueType::Constant
                        || ((v.ty.is_none() || self.is_str_type(v.ty.as_ref(), owner))
                            && constant_string(&v.initializer, &constants).is_some())
                    {
                        constants.insert(v.name.clone(), v.initializer.clone());
                    } else {
                        constants.remove(&v.name);
                    }
                }
                TempStmt::Assignment { target, value }
                | TempStmt::CompoundAssignment { target, value, .. } => {
                    self.expression(target, owner, &constants, depth)?;
                    self.expression(value, owner, &constants, depth)?;
                }
                TempStmt::Expression(v) => self.expression(v, owner, &constants, depth)?,
                TempStmt::Return(Some(v)) => self.expression(v, owner, &constants, depth)?,
                TempStmt::If {
                    condition,
                    then_scope,
                    else_scope,
                } => {
                    self.expression(condition, owner, &constants, depth)?;
                    self.scope(then_scope, owner, &constants, depth)?;
                    if let Some(scope) = else_scope {
                        self.scope(scope, owner, &constants, depth)?;
                    }
                }
                TempStmt::While { condition, scope } => {
                    self.expression(condition, owner, &constants, depth)?;
                    self.scope(scope, owner, &constants, depth)?;
                }
                TempStmt::For {
                    iterator, scope, ..
                } => {
                    self.expression(iterator, owner, &constants, depth)?;
                    self.scope(scope, owner, &constants, depth)?;
                }
                TempStmt::Anonymous(scope) => self.scope(scope, owner, &constants, depth)?,
                TempStmt::Match { value, branches } => {
                    self.expression(value, owner, &constants, depth)?;
                    for (pattern, scope) in branches {
                        if let TempMatchPattern::Expression(v) = pattern {
                            self.expression(v, owner, &constants, depth)?;
                        }
                        self.scope(scope, owner, &constants, depth)?;
                    }
                }
                TempStmt::VariantMatch {
                    value, branches, ..
                } => {
                    self.expression(value, owner, &constants, depth)?;
                    for (_, scope) in branches {
                        self.scope(scope, owner, &constants, depth)?;
                    }
                }
                TempStmt::MacroFor { .. } => {
                    return Err("static for is only valid inside a macro function".into());
                }
                TempStmt::MacroAssert { .. } => {}
                TempStmt::Precheck { value, .. } => {
                    self.expression(value, owner, &constants, depth)?
                }
                _ => {}
            }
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
        self.reflect_expression(node, constants)?;
        let span = node.1;
        match &mut node.0 {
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
fn substitute_expr(node: &mut Spanned<TempExpr>, names: &HashMap<String, String>) {
    match &mut node.0 {
        TempExpr::Path(p) if p.segments.len() == 1 => {
            if let Some(name) = names.get(&p.segments[0]) {
                p.segments[0] = name.clone();
            }
        }
        TempExpr::Group(v)
        | TempExpr::Unary { value: v, .. }
        | TempExpr::Member { base: v, .. } => substitute_expr(v, names),
        TempExpr::MacroMember { base, binding, .. } => {
            substitute_expr(base, names);
            substitute_expr(binding, names);
        }
        TempExpr::Binary { operands, .. }
        | TempExpr::Array(operands)
        | TempExpr::Init {
            values: operands, ..
        } => {
            for v in operands {
                substitute_expr(v, names)
            }
        }
        TempExpr::Call { callee, args } => {
            if let TempCallee::Expr(v) = callee {
                substitute_expr(v, names)
            }
            for v in args {
                substitute_expr(v, names)
            }
        }
        TempExpr::MacroCall { args, .. } => {
            for v in args {
                substitute_expr(v, names)
            }
        }
        _ => {}
    }
}
fn substitute_scope(scope: &mut TempScope, names: &HashMap<String, String>) {
    for (statement, _) in &mut scope.statements {
        match statement {
            TempStmt::Variable(v) => substitute_expr(&mut v.initializer, names),
            TempStmt::Expression(v) | TempStmt::Return(Some(v)) => substitute_expr(v, names),
            TempStmt::Precheck { value, .. } => substitute_expr(value, names),
            TempStmt::Assignment { target, value }
            | TempStmt::CompoundAssignment { target, value, .. } => {
                substitute_expr(target, names);
                substitute_expr(value, names)
            }
            TempStmt::MacroFor { scope, .. } | TempStmt::Anonymous(scope) => {
                substitute_scope(scope, names)
            }
            TempStmt::If {
                condition,
                then_scope,
                else_scope,
            } => {
                substitute_expr(condition, names);
                substitute_scope(then_scope, names);
                if let Some(scope) = else_scope {
                    substitute_scope(scope, names)
                }
            }
            TempStmt::While { condition, scope } => {
                substitute_expr(condition, names);
                substitute_scope(scope, names)
            }
            TempStmt::For {
                iterator, scope, ..
            } => {
                substitute_expr(iterator, names);
                substitute_scope(scope, names)
            }
            TempStmt::Match { value, branches } => {
                substitute_expr(value, names);
                for (_, scope) in branches {
                    substitute_scope(scope, names)
                }
            }
            TempStmt::VariantMatch {
                value, branches, ..
            } => {
                substitute_expr(value, names);
                for (_, scope) in branches {
                    substitute_scope(scope, names)
                }
            }
            _ => {}
        }
    }
}
fn constant_string(
    value: &Spanned<TempExpr>,
    constants: &HashMap<String, Spanned<TempExpr>>,
) -> Option<Spanned<TempExpr>> {
    let mut value = value.clone();
    for _ in 0..64 {
        match &value.0 {
            TempExpr::Literal {
                kind: TempLiteralKind::String,
                ..
            } => return Some(value),
            TempExpr::Group(inner) => value = (**inner).clone(),
            TempExpr::Path(path) if path.segments.len() == 1 => {
                value = constants.get(&path.segments[0])?.clone()
            }
            _ => return None,
        }
    }
    None
}

pub fn reflection_bindings(scope: &TempScope, result: &mut Vec<(Span, Spanned<String>)>) {
    for (statement, span) in &scope.statements {
        match statement {
            TempStmt::MacroFor {
                binding,
                sequence,
                scope,
            } => {
                if matches!(&sequence.0, TempExpr::Call { callee: TempCallee::GenericPath { path, .. }, .. } if path.segments == ["std", "meta", "members_of"])
                {
                    result.push((*span, binding.clone()));
                }
                reflection_bindings(scope, result);
            }
            TempStmt::Anonymous(scope)
            | TempStmt::While { scope, .. }
            | TempStmt::For { scope, .. } => reflection_bindings(scope, result),
            TempStmt::If {
                then_scope,
                else_scope,
                ..
            } => {
                reflection_bindings(then_scope, result);
                if let Some(scope) = else_scope {
                    reflection_bindings(scope, result);
                }
            }
            TempStmt::Match { branches, .. } => {
                for (_, scope) in branches {
                    reflection_bindings(scope, result);
                }
            }
            TempStmt::VariantMatch { branches, .. } => {
                for (_, scope) in branches {
                    reflection_bindings(scope, result);
                }
            }
            _ => {}
        }
    }
}

pub fn reflection_signature(path: &str) -> Option<&'static str> {
    match path {
        "std::meta::members_of" => Some("func members_of<T>() -> std::meta::Args"),
        "std::meta::type_name" => Some("func type_name<T>() -> const str"),
        "std::meta::assert" => Some("func assert(type: std::meta::Type, requirement)"),
        "std::meta::str" => Some("func str(name: std::meta::Name) -> const str"),
        "std::meta::name" => Some("func name(text: const str) -> std::meta::Name"),
        "std::meta::replace" => Some("func replace(name: std::meta::Name | const str)"),
        _ => None,
    }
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
