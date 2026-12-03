// type-bound-macros: Generate methods from a Unit's fields.
// Run: mlc run type_bound_macros.m2
// Expected output (one per line): Point, x=3, y=4, Box<i32>, value=42
import std;
import std::fmt;
import std::meta;


unit Point: DumpMethods {
    x:i32;
    y:i32;
};

unit Box<T> {
    value:T;
};

macro<T> func dump!(self) {
    const name = std::meta::type_name<T>();
    std::println!("{}", name);
    static for member in std::meta::members_of<T>() {
        std::meta::assert(std::meta::require_check(member.type, std::fmt::Display));
        // Generated self access can read private fields.
        std::println!("{}={}", std::meta::str(member.name), self->std::meta::replace(member.name));
    }
}


pub Box<i32>::func dump(self) = dump!<Box<i32>>();


// Point applies this reusable group and supplies the receiver type.
macro unit DumpMethods {
    pub func dump(self) = dump!();
};

func main() -> i32 {
    val point = Point{3, 4};
    val box = Box<i32>{42};
    point.dump();
    box.dump();
    return 0;
}
