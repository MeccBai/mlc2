use super::*;
use mlc_syntax::parser::TempGlobalStmt;

fn bind(source: &str) -> Option<Body> {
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
    Body::bind(f.body.as_ref().unwrap(), &params)
}

#[derive(Default)]
struct Emitter {
    reads: Vec<usize>,
    reject_condition: bool,
}

impl Target for Emitter {
    type Value = usize;
    type Condition = usize;
    type Statement = String;

    fn read(&mut self, slot: usize, _: Span) -> usize {
        self.reads.push(slot);
        slot
    }
    fn transfer(&mut self, value: usize, _: Span) -> Option<String> {
        Some(format!("return {value}"))
    }
    fn condition(&mut self, value: usize, _: Span) -> Option<usize> {
        (!self.reject_condition).then_some(value)
    }
    fn branch(&mut self, test: usize, yes: Vec<String>, no: Option<Vec<String>>) -> String {
        format!(
            "if {test} [{}] [{}]",
            yes.join(";"),
            no.unwrap_or_default().join(";")
        )
    }
}

#[test]
fn slots_and_structure_survive_multiple_specializations() {
    let source = "func<T> pick(x:T,y:T,b:bool)->T {if b {return y;} else {return x;}}";
    let body = bind(source).unwrap();
    assert_eq!(body.parameters(), ["x", "y", "b"]);
    assert!(body.tail().is_some());
    for _ in 0..2 {
        let mut target = Emitter::default();
        assert_eq!(
            body.interpret(&mut target).unwrap(),
            ["if 2 [return 1] [return 0]"]
        );
        assert_eq!(target.reads, [2, 1, 0]);
    }
}

#[test]
fn failed_condition_keeps_independent_statements_and_rejects_partial_output() {
    let body = bind("func<T> f(x:T,b:T)->T {if b {return b;} return x;}").unwrap();
    let mut target = Emitter {
        reject_condition: true,
        ..Default::default()
    };
    assert!(body.interpret(&mut target).is_none());
    assert_eq!(target.reads, [1, 0]);
}

#[test]
fn unsupported_operations_decline_the_whole_template_before_interpretation() {
    assert!(bind("func<T> f(x:T,b:bool)->T {if b {return x;} return other(x);}").is_none());
    assert!(bind("func<T> f(x:T)->T {return missing;}").is_none());
}
