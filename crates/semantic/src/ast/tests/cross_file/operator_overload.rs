use super::*;

#[test]
fn an_overload_is_exported_with_its_unit() {
    let mut package = PackageSymbolTable::new();
    let mut points = ast(
        4,
        "points",
        r#"
export unit Point { pub x:i32; };
impl Point {
    #[operator(Add)]#
    pub func add($self, other:$Point)->Point { return Point{self->x + other->x}; }
}
"#,
    );
    let exports = points.export(&mut package);
    assert!(!points.config.is_poisoned());
    assert!(exports.searchable.contains_key("points::Point::add"));
    analyze(&mut package, &mut points);

    let mut caller = ast(
        1,
        "caller",
        "import points; func main()->i32{var a=points::Point{2};var b=points::Point{3};var c=a+b;return c.x;}",
    );
    package.set_imports(FileId::new(1), [FileId::new(4)]);
    publish(&mut package, &mut caller);
    analyze(&mut package, &mut caller);
}

#[test]
fn extension_modules_cannot_add_an_overload_to_a_foreign_unit() {
    let mut package = PackageSymbolTable::new();
    let mut points = ast(4, "points", "export unit Point { pub x:i32; };");
    publish(&mut package, &mut points);
    analyze(&mut package, &mut points);

    let mut caller = ast(
        1,
        "caller",
        r#"
import points;
using Point = points::Point;
impl Point {
    #[operator(Add)]#
    pub func add($self, other:$Point)->Point { return Point{self->x + other->x}; }
}
"#,
    );
    package.set_imports(FileId::new(1), [FileId::new(4)]);
    caller.export(&mut package);
    assert!(
        matches!(
            caller.config.error_handle().first_error(),
            Some(CompileError::IllegalUse(
                IllegalUseError::InvalidOperator { .. }
            ))
        ),
        "{:?}",
        caller.config.error_handle()
    );
}
