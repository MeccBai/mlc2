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
    Body::bind(f.body.as_ref().unwrap(), &params).unwrap()
}

#[derive(Default)]
struct Emitter {
    reads: Vec<usize>,
    depth: usize,
    reject_condition: bool,
}
impl Emitter {
    fn read(&mut self, value: &Operand) -> String {
        match value {
            Operand::Read { slot, .. } => {
                self.reads.push(*slot);
                slot.to_string()
            }
            Operand::Resolve(_) => "resolve".into(),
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
            Operation::Evaluate(input) => self.read(input),
            Operation::Declare { slot, .. } => format!("let {slot}"),
            Operation::Lower(_) => "lower".into(),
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
fn type_dependent_expression_and_unknown_name_are_not_claimed_as_bound() {
    let mut target = Emitter::default();
    let body = bind("func<T> f(x:T,b:bool)->T {if b {return x;} return other(x);}");
    assert_eq!(
        body.interpret(&mut target).unwrap(),
        ["if 1 [return 0] []", "return resolve"]
    );
    let missing = bind("func<T> f(x:T)->T {return missing;}");
    assert_eq!(missing.interpret(&mut target).unwrap(), ["return resolve"]);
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
            "return resolve"
        ]
    );
    assert_eq!(target.depth, 0);
}
