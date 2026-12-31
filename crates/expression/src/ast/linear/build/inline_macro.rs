//! Specialization resolves names in the definition module. Splice the checked
//! statements before ELIR assigns transfers, scopes and temporary numbers.
use super::*;
use crate::ast::{
    FuncIndex,
    linear::Transfer,
    statement::{AnonymousBlock, Binding, BranchRecipe, MatchPattern, Statement},
    types::base_type::DataType,
};
use std::{collections::HashMap, sync::Arc};

pub(super) fn expand(
    config: &mut Config,
    symbols: &dyn SymbolLookup,
    index: FuncIndex,
    values: Vec<OperandInput>,
    result: Option<TypeIndex>,
    span: Span,
) -> Result<ResolvedOperand, ElirError> {
    let template = symbols
        .symbols_in(index.file_id())
        .function_instance(index)
        .expect("macro specialization must precede expansion");
    let body = template.elir.as_ref().map_err(|_| ElirError { span })?;
    let boolean = symbols.get_base(DataType::Boolean, 1, false);
    let output = control::fresh_binding(
        config,
        result.unwrap_or_else(TypeIndex::empty),
        span,
        "__mlc__macro$",
    );
    let mut site = Site {
        span,
        boolean,
        output: output.clone(),
        arguments: HashMap::new(),
    };
    let mut statements = Vec::new();
    let mut params = body.parameters.iter();
    for value in values {
        if matches!(value.transfer, Some(Transfer::Discard)) {
            statements.push(Statement::Evaluate(OperandInput {
                transfer: None,
                ..value
            }));
            continue;
        }
        let param = params.next().unwrap();
        let mut value = value;
        let actual = if place_type(&value.source)
            .is_some_and(|ty| ty.unqualified_index(symbols) == param.ty.unqualified_index(symbols))
        {
            capture_indices(config, &mut value.source, &mut statements, span);
            value.source
        } else {
            materialize(config, &mut statements, value, param.ty, span)
        };
        site.arguments.insert(param.name.clone(), actual);
    }
    assert!(params.next().is_none());
    let mut expanded = template.expansion.as_deref().unwrap().to_vec();
    site.scope(&mut expanded);
    site.complete(&mut statements, expanded);
    Ok(ResolvedOperand::value(
        OperandSource::Control {
            binding: output.as_ref().into(),
            body: Box::new(Statement::AnonymousBlock(AnonymousBlock { statements })),
            span,
        },
        result.unwrap_or_else(TypeIndex::empty),
    ))
}

// Preserve projections rooted in caller storage. A computed base needs
// its own lifetime, so it is materialized just like any other rvalue.
fn place_type(source: &OperandSource) -> Option<TypeIndex> {
    use mlc_core::ir::OperandSource::*;
    match source {
        Result {
            value: ExprResult::Variable { id, .. } | ExprResult::Global { id, .. },
            ..
        } => Some(id.ty),
        Member {
            base, member_type, ..
        } => place_type(base).map(|_| *member_type),
        Index {
            base, element_type, ..
        } => place_type(base).map(|_| *element_type),
        Deref {
            source, pointee, ..
        } => place_type(source).map(|_| *pointee),
        _ => None,
    }
}

fn capture_indices(
    config: &mut Config,
    source: &mut OperandSource,
    out: &mut Vec<Statement>,
    span: Span,
) {
    match source {
        OperandSource::Member { base, .. } | OperandSource::Deref { source: base, .. } => {
            capture_indices(config, base, out, span)
        }
        OperandSource::Index { base, index, .. } => {
            capture_indices(config, base, out, span);
            if let Some(ty) = index.target {
                index.source = materialize(config, out, *index.clone(), ty, span);
            }
        }
        _ => {}
    }
}

fn materialize(
    config: &mut Config,
    out: &mut Vec<Statement>,
    value: OperandInput,
    ty: TypeIndex,
    span: Span,
) -> OperandSource {
    let local = control::fresh_binding(config, ty, span, "__mlc__macro$tmp$");
    let id = local.as_ref().into();
    out.push(Statement::VariableDecl(local, value));
    OperandSource::Result {
        value: ExprResult::Variable { id, span },
        span,
    }
}

struct Site {
    span: Span,
    boolean: TypeIndex,
    output: Arc<Binding>,
    arguments: HashMap<String, OperandSource>,
}

impl Site {
    fn truth(&self) -> OperandInput {
        self.boolean(true)
    }
    fn boolean(&self, flag: bool) -> OperandInput {
        OperandInput {
            source: OperandSource::Result {
                value: ExprResult::Const {
                    literal: ConstValue {
                        value: flag.to_string(),
                        ty: self.boolean,
                    },
                    span: self.span,
                },
                span: self.span,
            },
            target: Some(self.boolean),
            transfer: None,
        }
    }

    fn rename(&self, name: &mut String) {
        *name = format!("{}${}", self.output.name, name);
    }

    fn local(&self, binding: &mut Arc<Binding>) {
        self.rename(&mut Arc::make_mut(binding).name);
    }

    fn scope(&self, body: &mut [Statement]) {
        for stmt in body {
            self.statement(stmt);
        }
    }

    fn statement(&self, stmt: &mut Statement) {
        use mlc_core::statement::Statement::*;
        match stmt {
            VariableDecl(var, input) | Initialize(var, input, _) | CompoundPlace(var, input) => {
                self.local(var);
                self.input(input);
            }
            Evaluate(input) => self.input(input),
            Assignment(a) => {
                self.input(&mut a.variable);
                self.input(&mut a.value);
            }
            ReturnBlock(ret) => {
                if let Some(v) = &mut ret.value {
                    self.input(v);
                }
            }
            IfBlock(s) => {
                self.input(&mut s.condition);
                self.scope(&mut s.then_branch);
                if let Some(other) = &mut s.else_branch {
                    self.scope(other);
                }
            }
            WhileBlock(s) => {
                self.input(&mut s.condition);
                self.scope(&mut s.stmts);
            }
            ForBlock(s) => {
                self.input(&mut s.condition);
                for child in s.init.iter_mut().chain(&mut s.execution) {
                    self.statement(child);
                }
                self.scope(&mut s.stmts);
            }
            MatchBlock(s) => {
                self.input(&mut s.value);
                for (pattern, body) in &mut s.branches {
                    if let MatchPattern::Value(value) = pattern {
                        self.input(value);
                    }
                    self.scope(body);
                }
            }
            VariantMatch(s) => {
                self.input(&mut s.value);
                for (_, binding, body) in &mut s.branches {
                    self.local(binding);
                    self.scope(body);
                }
                if let Some(body) = &mut s.default {
                    self.scope(body);
                }
            }
            AnonymousBlock(b) => self.scope(&mut b.statements),
            SourcePosition(at) => *at = self.span,
            Continue | Break => {}
            LoweringError(_) | Poison => unreachable!("checked macro body"),
        }
    }

    fn input(&self, input: &mut OperandInput) {
        self.source(&mut input.source);
    }

    fn source(&self, source: &mut OperandSource) {
        use mlc_core::ir::OperandSource::*;
        source.set_span(self.span);
        match source {
            Result { value, .. } => {
                if let ExprResult::Variable { id, .. } = value {
                    if let Some(actual) = self.arguments.get(&id.name) {
                        *source = actual.clone();
                    } else {
                        self.rename(&mut id.name);
                    }
                }
            }
            Control { binding, body, .. } => {
                self.rename(&mut binding.name);
                self.statement(body);
            }
            Repack { source, extra, .. } => {
                self.input(source);
                if let Some(extra) = extra {
                    self.input(extra);
                }
            }
            BoundCall { base, values, .. }
            | IndirectCall {
                pointer: base,
                values,
                ..
            } => {
                self.source(base);
                for value in values {
                    self.input(value);
                }
            }
            Composite { operands, .. } => {
                for value in operands {
                    self.source(value);
                }
            }
            Unary { input, .. } | Member { base: input, .. } | Deref { source: input, .. } => {
                self.source(input)
            }
            Prepared(input, _) | Union { payload: input, .. } => self.input(input),
            Intrinsic { values, .. } | Call { values, .. } | Aggregate { values, .. } => {
                for value in values {
                    self.input(value);
                }
            }
            Index { base, index, .. } => {
                self.source(base);
                self.input(index);
            }
            FunctionAddress { .. } | WideInt { .. } | Todo { .. } | String { .. } => {}
        }
    }
}

impl Site {
    // Straight-line expansions need no extra branch. Early exits use a
    // single-iteration scope, with a flag only when crossing an inner loop.
    fn complete(&self, out: &mut Vec<Statement>, mut body: Vec<Statement>) {
        use crate::ast::statement::WhileStatement;
        let tail = if matches!(body.last(), Some(Statement::ReturnBlock(_))) {
            let Some(Statement::ReturnBlock(ret)) = body.pop() else {
                unreachable!()
            };
            ret.value
        } else {
            None
        };
        let mut flag = None;
        let early = self.exits(&mut body, false, &mut flag);
        if let Some(value) = tail {
            body.push(Statement::Initialize(
                self.output.clone(),
                value,
                BranchRecipe(None),
            ));
        }
        if !early {
            out.extend(body);
            return;
        }
        if let Some(binding) = flag {
            out.push(Statement::VariableDecl(binding, self.boolean(false)));
        }
        body.push(Statement::Break);
        out.push(Statement::WhileBlock(WhileStatement {
            boolean: self.boolean,
            condition: self.truth(),
            stmts: body,
        }));
    }

    fn exits(
        &self,
        body: &mut Vec<Statement>,
        nested: bool,
        flag: &mut Option<Arc<Binding>>,
    ) -> bool {
        use crate::ast::statement::{Assignment, IfStatement};
        let mut exits = false;
        let mut i = 0;
        while i < body.len() {
            match &mut body[i] {
                Statement::ReturnBlock(ret) => {
                    let mut statements = Vec::new();
                    if let Some(value) = ret.value.take() {
                        statements.push(Statement::Initialize(
                            self.output.clone(),
                            value,
                            BranchRecipe(None),
                        ));
                    }
                    if nested {
                        let slot = flag.get_or_insert_with(|| {
                            Arc::new(Binding {
                                name: format!("{}$exit$", self.output.name),
                                declaration_span: self.span,
                                var_type: self.boolean,
                                constant: Default::default(),
                                usage: 1.into(),
                            })
                        });
                        statements.push(Statement::Assignment(Assignment {
                            variable: self.flag(slot),
                            value: self.truth(),
                            target_type: self.boolean,
                        }));
                    }
                    statements.push(Statement::Break);
                    body[i] = Statement::AnonymousBlock(AnonymousBlock { statements });
                    exits = true;
                }
                Statement::WhileBlock(crate::ast::statement::WhileStatement { stmts, .. })
                | Statement::ForBlock(crate::ast::statement::ForStatement { stmts, .. }) => {
                    if self.exits(stmts, true, flag) {
                        i += 1;
                        body.insert(
                            i,
                            Statement::IfBlock(IfStatement {
                                selector: BranchRecipe(None),
                                condition: self.flag(flag.as_ref().unwrap()),
                                then_branch: vec![Statement::Break],
                                else_branch: None,
                            }),
                        );
                        exits = true;
                    }
                }
                Statement::IfBlock(s) => {
                    exits |= self.exits(&mut s.then_branch, nested, flag);
                    if let Some(other) = &mut s.else_branch {
                        exits |= self.exits(other, nested, flag);
                    }
                }
                Statement::MatchBlock(s) => {
                    for (_, branch) in &mut s.branches {
                        exits |= self.exits(branch, nested, flag);
                    }
                }
                Statement::VariantMatch(s) => {
                    for (_, _, branch) in &mut s.branches {
                        exits |= self.exits(branch, nested, flag);
                    }
                    if let Some(other) = &mut s.default {
                        exits |= self.exits(other, nested, flag);
                    }
                }
                Statement::AnonymousBlock(b) => {
                    exits |= self.exits(&mut b.statements, nested, flag)
                }
                _ => {}
            }
            i += 1;
        }
        exits
    }

    fn flag(&self, slot: &Binding) -> OperandInput {
        OperandInput {
            source: OperandSource::Result {
                value: ExprResult::Variable {
                    id: slot.into(),
                    span: self.span,
                },
                span: self.span,
            },
            target: Some(self.boolean),
            transfer: None,
        }
    }
}
