// macros: Expand a heterogeneous argument pack at compile time.
// Run: mlc run macros.m2
// Expected output (one value per line): item=42, item=true, item=hello
import std;
import std::fmt;
import std::meta;


macro func show_each!(label:str, values:std::meta::Args<std::fmt::Display>) {
    // A fixed str argument must resolve to a literal during expansion.
    static for value in values {
        std::println!("{}={}", label, value);
    }
}


func main() -> i32 {
    show_each!("item", 42, true, "hello");
    show_each!("unused"); // An empty pack emits no lines.
    return 0;
}
