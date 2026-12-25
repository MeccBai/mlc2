# Semantic inference

Inference runs within the current worker. The semantic layer supplies diagnostic
`Config` and the current generic bindings. Read-only queries use `SymbolLookup`.
Structural inference uses `InferenceContext` to intern types without editing
declarations. Resolving constraint patterns can instantiate a template, so that
step receives the full `Resolution` context.
The caller passes the expected type when one is available. Inference does not own
the AST, resource-move state or LLVM ABI mappings.

[Type inference](../../crates/type/src/infer.rs) determines operator results and value categories.
[Call inference](../../crates/type/src/infer/calls.rs) binds type parameters for ordinary calls,
methods, associated functions and aggregate initializers. It delegates recursive matching to
[generics](../../crates/type/src/infer/generics.rs). [Numeric inference](../../crates/type/src/infer/numeric.rs)
selects integer targets, checks representability and handles literal widening.

### Method parameters

Syntax IR keeps the spelling of the receiver. During declaration binding, a method
with `has_receiver` stores `self` at index zero in both `params` and
`parameter_bindings`. The type distinguishes shared and exclusive references.
For a by-value receiver, the binding distinguishes `self` from `mut self`.
Associated functions have no receiver slot.

Inference, Source Summary, ELIR and LLVM use this same parameter order. Member
calls supply the receiver once before matching arguments. Use `explicit_params()`
for operations that bind the owner separately, such as matching an interface
requirement. The LLVM hidden return pointer remains an ABI detail.

[Symbol resolution](../../crates/context/src/ast/symbols/resolver.rs) checks visibility and looks up declarations.
[Type application](../../crates/type/src/application.rs) resolves type syntax
and requests concrete instances through the [semantic context](../../crates/context/src/ast/type_application.rs).
The type crate never owns a resolution session or emits diagnostics. The
[call adapter](../../crates/context/src/infer/calls.rs) supplies signatures and
constraint evidence, then maps failures to source diagnostics.
[Constant evaluation](../../crates/context/src/constant_eval.rs) materializes values during semantic analysis.
The ELIR builder supplies source spans and emits the resulting operands. These stages share the
package type pool and do not maintain a separate inference cache.

## Callable result types

[Callable projections](../../crates/context/src/ast/types/callable.rs) bind the
receiver first. For `return_of<F, A, B>`, the call adapter then matches the input
sequence `A, B` against the method parameters and validates the inferred bounds.
A type query neither emits a call nor consumes its inputs. `args_of` still requires
a known signature and uses explicit method type parameters.

A generic anonymous function contributes a zero-field Unit and a generic shared
Call method to the enclosing declaration group. A non-generic anonymous function
continues to produce a function pointer. Tuple field types and the trailing Args
pack supply the two input sequences used by partial application. The call method
declares its own capability bound, so constructing a wrapper does not require a
concrete callback signature.

The macro evaluator runs before typed symbol resolution. Its syntax-level
reflection matches argument patterns and substitutes the captured type names.
Only the typed call resolver has access to the full capability solver.

GSIR records repeated uses of abstract values as deferred ownership checks.
After substitution, the ELIR move checker decides whether a use consumes the
value. Explicit Copy bounds still restrict which types may enter a template.
