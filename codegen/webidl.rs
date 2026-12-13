#[path = "webidl/ast.rs"]
mod ast;
#[path = "webidl/lexer.rs"]
mod lexer;
#[path = "webidl/parser.rs"]
mod parser;
#[path = "webidl/resolve.rs"]
mod resolve;
#[cfg(test)]
#[path = "webidl/tests.rs"]
mod tests;

#[allow(unused_imports)]
pub use ast::{
    Argument, Definitions, Dictionary, DictionaryMember, Includes, Interface, Member, Type,
    TypeKind,
};
#[allow(unused_imports)]
pub use parser::{parse, parse_definitions};
pub use resolve::{inheritance_order, resolve_dictionaries, resolve_mixins};
