use super::super::methods::tests::verify;

#[test]
fn projected_receivers_require_the_element_capability_before_instantiation() {
    for (decl, access) in [
        ("x:$T", "x[0].read()"),
        ("x:[T:2]", "x[0].read()"),
        ("x:$Buffer<T>", "x->data[0].read()"),
        ("x:$Envelope<T>", "x->buffer.data[0].read()"),
        ("x:Buffer<T>", "x[0]->read()"),
        ("x:Buffer<T>", "x->read()"),
    ] {
        for (bound, pass) in [(":Readable", true), ("", false)] {
            verify(
                &format!(
                    "generic Readable(R) = interface R {{ func read($self) -> i32; }};
                     unit<T> Buffer {{ pub data:$T; }};
                     unit<T> Envelope {{ pub buffer:Buffer<T>; }};
                     impl Buffer<T> {{
                         #[operator(Index)]#
                         api func at($self, i:i32) -> $T {{ return @self->data[i]; }}
                         #[operator(Deref)]#
                         api func get($self) -> $T {{ return self->data; }}
                     }}
                     func<T{bound}> probe({decl}) -> i32 {{ return {access}; }}"
                ),
                pass,
            );
        }
    }
}
