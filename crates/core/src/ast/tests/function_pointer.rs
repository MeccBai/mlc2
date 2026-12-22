use super::*;

#[test]
fn function_pointer_lifetime_contract_is_directional() {
    valid(
        "func pick(x:'$i32,y:$i32)->'$i32{return x;}func main(){val p:func($i32,$i32)->$i32=function_get(pick);}",
    );
    invalid_semantics(
        "func pick(x:$i32,y:$i32)->$i32{return y;}func main(){val p:func('$i32,$i32)->'$i32=function_get(pick);}",
    );
    invalid_semantics(
        "func pick(x:$i32,y:'$i32)->'$i32{return y;}func main(){val p:func('$i32,$i32)->'$i32=function_get(pick);}",
    );
}

#[test]
fn generic_method_lifetime_contract_is_directional() {
    valid(
        "generic View{func get($self,x:$i32)->$i32;};unit P{};pub P::func get($self,x:'$i32)->'$i32{return x;}func<T:View> check_view(t:T){}func main(){check_view<P>(P{});}",
    );
    let ast = invalid_semantics(
        "generic View{func get('$self,x:$i32)->'$i32;};unit P{};pub P::func get($self,x:$i32)->$i32{return x;}func<T:View> check_view(t:T){}func main(){check_view<P>(P{});}",
    );
    assert!(format!("{:?}", ast.config.error_handle().errors).contains("lifetime contract"));
}

#[test]
fn explicit_function_addresses_and_indirect_calls_are_checked() {
    for source in [
        "unit<F> Box{pub f:F;}func id(x:i32)->i32{return x;}func<T> wrap(f:func(T)->T)->Box<func(T)->T>{return Box<func(T)->T>{f};}func main()->i32{var x=wrap<i32>(function_get(id));return function_call(x.f,42);}",
        "func max(a:i32,b:i32)->i32{return a;}func apply(f:func(i32,i32)->i32)->i32{return function_call(f,1,2);}func main()->i32{var p:func(i32,i32)->i32=function_get(max);return apply(p);}",
        "func<const N:i32> pick()->i32{return N;}func main()->i32{var p=function_get<42>(pick);return function_call(p);}",
        "func noop(){}func main(){var p:func()=function_get(noop);function_call(p);}",
        "func id(x:i32)->i32{return x;}func make()->func(i32)->i32{return function_get(id);}func main()->i32{var p=make();return function_call(p,42);}",
        "unit<T> Holder{pub f:func(T)->T;}func id(x:i32)->i32{return x;}func<T> apply(f:func(T)->T,x:T)->T{return function_call(f,x);}func main()->i32{var h=Holder<i32>{function_get(id)};return apply(h.f,42);}",
        "func id(x:i32)->i32{return x;}union F = func(i32)->i32 | i32;func main()->i32{var x=F{function_get(id)};match(y=@x){func(i32)->i32=>{return function_call($y,42);},i32=>{return $y;}}}",
        "func max(a:i32,b:i32)->i32 { return a; } func main()->i32 { var p = function_get(max); return function_call(p,1,2); }",
        "func<T> max(a:T,b:T)->T { return a; } func main()->u32 { var p = function_get<u32>(max); return function_call(p,cast<u32>(1),cast<u32>(2)); }",
        "func a(x:i32)->i32{return x;} func b(x:i32)->i32{return x;} func main(){var p=function_get(a);p=function_get(b);function_call(p,1);}",
        "func a(x:i32)->i32{return x;} func main()->i32 {var p=[function_get(a)];return function_call(p[0],4);}",
        "func a(x:i32)->i32{return x;} func<F> invoke(f:F)->i32{return function_call(f,3);} func main()->i32 {return invoke(function_get(a));}",
    ] {
        valid(source);
    }
}

#[test]
fn function_pointer_errors_are_semantic_not_panics() {
    for source in [
        "func f(x:i32)->i32{return x;}func main(){var p:func(bool)->i32=function_get(f);}",
        "func f(x:i32)->i32{return x;}func main(){var p:func(i32)=function_get(f);}",
        "#[c_abi]# func f(x:i32)->i32{return x;}func main(){var p:func(i32)->i32=function_get(f);}",
        "func<T> f(x:T)->T{return x;} func main(){var p=function_get(f);}",
        "func f(x:i32){} func main(){var p=function_get<i32>(f);}",
        "func f(x:i32){} func main(){var p=function_get(f);function_call(p);}",
        "func f(x:i32){} func main(){var p=function_get(f);function_call(p,true);}",
        "func f(x:i32){} func main(){var p=function_get(f);p<i32>(1);}",
        "func main(){function_call(42);}",
        "func main(){function_call();}",
        "func f(){} func main(){function_call<i32>(function_get(f));}",
        "func f(x:i32){} func main(){var p=function_get(1);}",
        "func f(x:i32){} func main(){var p=function_get(f,f);}",
        "func main(){var x=1;var p=function_get(x);}",
        "func f(){} func main(){var p=function_get(f);var x=p+p;}",
        "func f(){} func main(){var p=function_get(f);var x=-p;}",
        "func f(){} func main(){var p=function_get(f);var x=$p;}",
        "func f(){} func main(){var p=function_get(f);match(p){_=>{}}}",
        "func f(x:i32){} func g(x:bool){} func main(){var p=function_get(f);p=function_get(g);}",
        "func f()->i32{return 1;} func g()->bool{return true;} func main(){var p=function_get(f);p=function_get(g);}",
        "func f(x:i32){} func g(x:i32,...){} func main(){var p=function_get(f);p=function_get(g);}",
        "func f(p:$i32){} func g(p:$mut i32){} func main(){var p=function_get(f);p=function_get(g);}",
        "func main(){var p=function_get(cast);}",
        "func f(){}func main(){var p=std::function(f);}",
        "func a(){} func<F> f(p:F){var array:[F:2]=[p];} func main(){f(function_get(a));}",
        "unit Holder<F>{callback:F;}; func a(){} func<F> f(p:F){var array:[Holder<F>:2]=[Holder<F>{p}];} func main(){f(function_get(a));}",
        "func f(x:i32){} #[c_abi]# func g(x:i32){} func main(){var p=function_get(f);p=function_get(g);}",
        "unit U{}; pub U::func f($self){} func main(){var p=function_get(U::f);}",
    ] {
        assert!(build(source).config.is_poisoned(), "{source}");
    }
}

#[test]
fn pointer_values_are_callable_at_every_callee_position() {
    for source in [
        "func id(x:i32)->i32{return x;}func main(){val p=function_get(id);p(7);}",
        "unit Holder{pub callback:func(i32)->i32;}func id(x:i32)->i32{return x;}func main(){val h=Holder{function_get(id)};h.callback(7);}",
        "func id(x:i32)->i32{return x;}func main(){val p=[function_get(id)];p[0](7);}",
        "func id(x:i32)->i32{return x;}func factory()->func(i32)->i32{return function_get(id);}func main()->i32{return factory()(7);}",
    ] {
        valid(source);
    }
}

#[test]
fn indirect_calls_require_explicit_environment_arguments() {
    valid(
        "func read(env key:i32)->i32{return key;} func main()->i32{var ptr=function_get(read);return function_call(ptr,42);}",
    );
    let source = "func read(env key:i32)->i32{return key;} func main(){var ptr=function_get(read);anonymous env(key = 42) {function_call(ptr);}}";
    assert_error(
        source,
        "function_call(ptr)",
        CompileError::IllegalUse(crate::diagnostic::error::IllegalUseError::ArgumentCountMismatch),
    );
}
