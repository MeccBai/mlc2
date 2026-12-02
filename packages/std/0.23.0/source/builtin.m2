export import std::fmt;

// The compiler emits abort directly; panic reuses the standard Display formatter.
export func abort();
export using panic = std::fmt::__panic;

// Compiler and build configuration queries are compile-time constants.
export enum System { Windows, Linux, Macos };
export const func host_os() -> System;
export const func is_debug() -> bool;
