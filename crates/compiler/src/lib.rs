#![feature(rustc_private)]

extern crate rustc_ast;
extern crate rustc_driver;
extern crate rustc_interface;
extern crate rustc_session;
extern crate rustc_span;

pub mod ast_builder;
pub mod backend;
mod builtin_sdk;
pub mod classes;
pub mod compat_codegen;
pub mod compat_imports;
pub mod compat_parser;
pub mod native_request_plan;
pub mod entry_ownership;
pub mod frontend;
pub mod generics;
pub mod index_proofs;
pub mod join_reads;
pub mod modules;
pub mod ownership;
pub mod package_sources;
pub mod parsing;
mod parsing_depth;
pub mod platform;
pub mod sdk;
mod semantic_ir;
mod semantic_codegen;
pub mod stable_functions;
mod string_literals;
pub mod types;

pub use pyrustc_runtime as runtime;
