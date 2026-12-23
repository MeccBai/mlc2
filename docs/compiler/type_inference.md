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

[Symbol resolution](../../crates/semantic/src/ast/symbols/resolver.rs) checks visibility and looks up declarations.
[Type application](../../crates/type/src/application.rs) resolves type syntax
and requests concrete instances through the [semantic context](../../crates/semantic/src/ast/type_application.rs).
The type crate never owns a resolution session or emits diagnostics. The
[call adapter](../../crates/semantic/src/infer/calls.rs) supplies signatures and
constraint evidence, then maps failures to source diagnostics.
[Constant evaluation](../../crates/semantic/src/constant_eval.rs) materializes values during semantic analysis.
The EIR builder supplies source spans and emits the resulting operands. These stages share the
package type pool and do not maintain a separate inference cache.
