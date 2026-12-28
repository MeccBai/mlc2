use super::analyze;

fn check(source: &str, valid: bool) {
    let ast = analyze(source);
    let errors = &ast.config.error_handle().errors;
    assert_eq!(errors.len(), usize::from(!valid), "{source}\n{errors:?}");
    assert!(ast.symbols.instances.functions.is_empty());
}

#[test]
fn unused_index_expressions_require_integral_indices_on_every_path() {
    for (bound, valid) in [
        ("std::meta::is_integer(I)", true),
        ("I == i32 || u64 == I", true),
        ("std::meta::is_integer(I) || std::meta::is_float(I)", false),
        ("std::meta::copy_able(I)", false),
    ] {
        check(
            &format!(
                "import std::meta;
            generic IndexType(I)={bound};
            func<T,I:IndexType> probe(x:[T:2],i:I)->T{{return x[i];}}"
            ),
            valid,
        );
    }
    check("func<T> probe(x:$T)->T{return x[true];}", false);
    check("func<T> probe(x:i32){x[0];}", false);
}

#[test]
fn unused_fields_and_methods_respect_receiver_and_owner() {
    let source = "unit<T> Cell { value:T; };
        impl Cell<T> { pub func peek('$self)->'$T{return @self->value;} }";
    check(source, true);
    for body in ["x.value;", "x.missing;", "x[0];", "x();", "x + x;"] {
        check(
            &format!("{source} func<T> probe(x:Cell<T>){{{body}}}"),
            false,
        );
    }
    check("func<T> probe(x:i32){x.missing();}", false);
    check("func<T> probe(x:i32){val y=x.missing;}", false);
    check("func<T> probe(x:str){x.first_byte(1);}", false);
    check("func<T> probe(x:str)->u8{return x.first_byte();}", true);
    check("func<T> probe(x:str)->bool{return x.first_byte();}", false);
}

#[test]
fn numeric_proof_is_required_on_either_side_of_an_operator() {
    for expr in ["v + 1", "1 + v", "v < 1", "1 < v"] {
        for (bound, valid) in [("", false), (":Number", true)] {
            check(
                &format!(
                    "import std::meta;
                generic Number(V)=std::meta::is_integer(V) || std::meta::is_float(V);
                func<T{bound}> probe(v:T){{val result={expr};}}"
                ),
                valid,
            );
        }
    }
}

#[test]
fn scalar_equality_can_prove_index_requirements_across_a_call() {
    check(
        "import std::meta;
        generic Integer(I)=std::meta::is_integer(I);
        generic Width(I)=I == i32 || u64 == I;
        func<I:Integer> read(data:$i32,i:I)->i32{return data[i];}
        func<T:Width> probe(data:$i32,i:T)->i32{return read(data,i);}",
        true,
    );
}
