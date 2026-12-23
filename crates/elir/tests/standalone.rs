use mlc_elir::{Callee, LinearBody, Model, OperandInput, OperandSource};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Symbols;
impl Model for Symbols {
    type Node = u32;
    type TypeIndex = u32;
    type FuncIndex = u32;
    type InterfaceIndex = u32;
    type Statement = ();
    type Contract = ();
    type ConstValue = String;
    fn literal(v: &String) -> &str {
        v
    }
    fn function(id: u32) -> u32 {
        id
    }
    fn direct(callee: &Callee<Self>) -> Option<u32> {
        match callee {
            Callee::Function(id) | Callee::Interface(id) => Some(*id),
            _ => None,
        }
    }
}

#[test]
fn linearize_and_visit_a_call_without_a_compiler_context() {
    let mut body = LinearBody::<Symbols>::default();
    let span = (3..7).into();
    let expr = body.append_normalized(OperandInput {
        target: None,
        transfer: None,
        source: OperandSource::Call {
            result_type: None,
            callee: Callee::Function(12),
            values: vec![],
            pipeline: false,
            span,
        },
    });
    assert_eq!(body.span(expr), span);
    assert_eq!(body.references().collect::<Vec<_>>(), [12]);
    assert_eq!(body.calls().next().unwrap().span, span);
    body.retain_instructions(|_, _| false);
    assert!(body.instructions(expr).is_empty());
    assert_eq!(body.calls().count(), 0);
}
