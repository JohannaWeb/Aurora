mod element;
mod matching;
mod parser;
pub(crate) mod query;
mod states;
#[cfg(test)]
mod tests;

pub(crate) use matching::{all_matches, closest, first_match, matches};
pub(crate) use parser::{Selectors, parse};
