use super::*;
use mlc_syntax::parser::TempGlobalStmt;

fn bind(source: &str) -> Body {
    let lexed = mlc_syntax::lexer::tokenize(source).unwrap();
    let (module, errors) = mlc_syntax::parser::parse(&lexed.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}");
    let module = module.unwrap();
    let TempGlobalStmt::Func(f) = &module[0].0 else {
        panic!()
    };
    let params = f
        .symbol
        .params
        .iter()
        .map(|p| p.name.clone())
        .collect::<Vec<_>>();
    let scope = f.body.as_ref().unwrap();
    let body = Body::bind(scope, &params).unwrap();
    body
}

#[derive(Default)]
struct Emitter {
    reads: Vec<usize>,
    depth: usize,
    reject_condition: bool,
}
impl Emitter {
    fn read(&mut self, value: &Operand) -> String {
        match &value.0 {
            Expr::Read(slot) => {
                self.reads.push(*slot);
                slot.to_string()
            }
            Expr::Path(path) => path.segments.join("::"),
            Expr::Call {
                callee: Callee::Named((path, _)),
                args,
            } => {
                let args = args.iter().map(|arg| self.read(arg)).collect::<Vec<_>>();
                format!("{}({})", path.segments.join("::"), args.join(","))
            }
            other => panic!("unexpected expression: {other:?}"),
        }
    }
}

impl Target for Emitter {
    type Condition = String;
    type Statement = String;
    fn enter(&mut self, _: Region) {
        self.depth += 1;
    }
    fn leave(&mut self) {
        self.depth -= 1;
    }
    fn emit(&mut self, op: &Operation, _: Span) -> Option<String> {
        Some(match op {
            Operation::Return(Some(value)) => format!("return {}", self.read(value)),
            Operation::Return(None) => "return".into(),
            Operation::Evaluate(input) | Operation::Tail(input) => self.read(input),
            Operation::Declare { slot, .. } => format!("let {slot}"),
            Operation::Assign { value, .. } => format!("assign {}", self.read(value)),
            Operation::Break => "break".into(),
            Operation::Continue => "continue".into(),
            Operation::Yield(value) => format!("yield {}", self.read(value)),
            Operation::For { slot, body, .. } => {
                format!("for {slot} [{}]", body.interpret(self)?.join(";"))
            }
            Operation::Match { branches, .. } => format!("match {}", branches.len()),
            Operation::VariantMatch { branches, .. } => {
                let mut arms = Vec::new();
                for (_, body) in branches {
                    arms.push(body.interpret(self)?.join(";"));
                }
                format!("variant [{}]", arms.join("|"))
            }
            Operation::Environment { body, .. } => {
                format!("env [{}]", body.interpret(self)?.join(";"))
            }
        })
    }
    fn condition(&mut self, value: &Operand) -> Option<String> {
        let input = self.read(value);
        (!self.reject_condition).then_some(input)
    }
    fn branch(&mut self, test: String, yes: Vec<String>, no: Option<Vec<String>>) -> String {
        format!(
            "if {test} [{}] [{}]",
            yes.join(";"),
            no.unwrap_or_default().join(";")
        )
    }
    fn anonymous(&mut self, body: Vec<String>) -> String {
        format!("scope [{}]", body.join(";"))
    }
    fn while_loop(&mut self, test: String, body: Vec<String>) -> String {
        format!("while {test} [{}]", body.join(";"))
    }
}

#[test]
fn loop_and_arm_slots_are_local_to_their_bodies() {
    let body = bind(
        "func<T> f(iter:T,v:T) {
        for e in iter { v = e; continue; }
        match x = v { T => { return x; }, _ => { return x; } }
        return e;
    }",
    );
    assert_eq!(body.slots(), 4);
    let mut target = Emitter::default();
    assert_eq!(
        body.interpret(&mut target).unwrap(),
        [
            "for 2 [assign 2;continue]",
            "variant [return 3|return x]",
            "return e"
        ]
    );
}

#[test]
fn slots_and_structure_survive_multiple_specializations() {
    let body = bind("func<T> pick(x:T,y:T,b:bool)->T {if b {return y;} else {return x;}}");
    assert_eq!(body.parameters(), ["x", "y", "b"]);
    assert!(body.tail().is_some());
    for _ in 0..2 {
        let mut target = Emitter::default();
        assert_eq!(
            body.interpret(&mut target).unwrap(),
            ["if 2 [return 1] [return 0]"]
        );
        assert_eq!(target.reads, [2, 1, 0]);
        assert_eq!(target.depth, 0);
    }
}

#[test]
fn failed_condition_keeps_independent_statements_and_rejects_partial_output() {
    let body = bind("func<T> f(x:T,b:T)->T {if b {return b;} return x;}");
    let mut target = Emitter {
        reject_condition: true,
        ..Default::default()
    };
    assert!(body.interpret(&mut target).is_none());
    assert_eq!(target.reads, [1, 0]);
    assert_eq!(target.depth, 0);
}

#[test]
fn named_calls_bind_arguments_but_leave_module_symbols_for_lookup() {
    let mut target = Emitter::default();
    let body = bind("func<T> f(x:T,b:bool)->T {if b {return x;} return other(x);}");
    assert_eq!(
        body.interpret(&mut target).unwrap(),
        ["if 1 [return 0] []", "return other(0)"]
    );
    assert_eq!(target.reads, [1, 0, 0]);
    let missing = bind("func<T> f(x:T)->T {return missing;}");
    assert_eq!(missing.interpret(&mut target).unwrap(), ["return missing"]);
}

#[test]
fn sibling_locals_do_not_escape_their_region() {
    let body = bind(
        "func<T> f(x:T,b:bool)->T {while b {val y=x;return y;} if b {val y=x;return y;}return y;}",
    );
    let mut target = Emitter::default();
    assert_eq!(body.slots(), 4);
    assert_eq!(
        body.interpret(&mut target).unwrap(),
        [
            "while 1 [let 2;return 2]",
            "if 1 [let 3;return 3] []",
            "return y"
        ]
    );
    assert_eq!(target.depth, 0);
}

#[test]
fn branch_initializer_binds_inner_reads_before_publishing_the_new_slot() {
    let body = bind(
        "func<T> f(x:T, b:bool, cb:T) {
        val x = if b { val y=cb(x); y } else { x };
        return x;
    }",
    );
    let Instruction::Emit(Operation::Declare { slot: 4, variable }) = &body.block.0[0].0 else {
        panic!()
    };
    let Expr::Control(control) = &variable.initializer.0 else {
        panic!()
    };
    let Instruction::Branch {
        condition: (Expr::Read(1), _),
        yes,
        no: Some(no),
    } = control.as_ref()
    else {
        panic!()
    };
    let Instruction::Emit(Operation::Declare { slot: 3, variable }) = &yes.0[0].0 else {
        panic!()
    };
    let Expr::Call {
        callee: Callee::Expr(callee),
        args,
    } = &variable.initializer.0
    else {
        panic!()
    };
    assert_eq!(callee.0, Expr::Read(2));
    assert_eq!(args[0].0, Expr::Read(0));
    assert!(matches!(
        yes.0[1].0,
        Instruction::Emit(Operation::Yield((Expr::Read(3), _)))
    ));
    assert!(matches!(
        no.0[0].0,
        Instruction::Emit(Operation::Yield((Expr::Read(0), _)))
    ));
    assert!(matches!(
        body.block.0[1].0,
        Instruction::Emit(Operation::Return(Some((Expr::Read(4), _))))
    ));
}

#[test]
fn environment_match_and_member_assignment_share_lexical_bindings() {
    let body = bind(
        "func<T> f(x:T, y:T) {
        anonymous env(scale=x) {
            match x { y => { x.field = y; }, _ => {} }
        }
    }",
    );
    let Instruction::Emit(Operation::Environment { bindings, body }) = &body.block.0[0].0 else {
        panic!()
    };
    assert_eq!(bindings[0].value.0, Expr::Read(0));
    let Instruction::Emit(Operation::Match { branches, .. }) = &body.0[0].0 else {
        panic!()
    };
    assert!(matches!(
        branches[0].0,
        Pattern::Expression((Expr::Read(1), _))
    ));
    let Instruction::Emit(Operation::Assign { target, value, .. }) = &branches[0].1.0[0].0 else {
        panic!()
    };
    let Expr::Member { base, .. } = &target.0 else {
        panic!()
    };
    assert_eq!(base.0, Expr::Read(0));
    assert_eq!(value.0, Expr::Read(1));
}

#[test]
fn spread_binding_only_shadows_the_outer_slot_in_its_body() {
    let body = bind(
        "func<T> f(input:T,field:T) {
        sum(static for field in std::meta::members_of<T>() {
            input.std::meta::replace(field.name)
        });
        return field;
    }",
    );
    let Instruction::Emit(Operation::Evaluate((Expr::Call { args, .. }, _))) = &body.block.0[0].0
    else {
        panic!()
    };
    let Expr::Spread { body: spread, .. } = &args[0].0 else {
        panic!()
    };
    let Instruction::Emit(Operation::Yield((Expr::MacroMember { base, binding, .. }, _))) =
        &spread.0[0].0
    else {
        panic!()
    };
    assert_eq!(base.0, Expr::Read(0));
    let Expr::Member { base, .. } = &binding.0 else {
        panic!()
    };
    assert_eq!(base.0, Expr::Read(2));
    assert!(matches!(
        body.block.0[1].0,
        Instruction::Emit(Operation::Return(Some((Expr::Read(1), _))))
    ));
}
