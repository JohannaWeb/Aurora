use std::fmt::Write;

use super::super::webidl::{Argument, Dictionary, DictionaryMember};
use super::types::{arg_type, convert_arg, snake_case};

/// A dictionary's members in WebIDL order: inherited dictionaries' first,
/// each dictionary's own sorted lexicographically.
fn dictionary_members<'d>(
    dictionary: &'d Dictionary,
    all: &'d [Dictionary],
) -> Vec<&'d DictionaryMember> {
    let mut members = match &dictionary.parent {
        Some(parent) => dictionary_members(all.iter().find(|d| &d.name == parent).unwrap(), all),
        None => Vec::new(),
    };
    let mut own: Vec<_> = dictionary.members.iter().collect();
    own.sort_by(|a, b| a.name.cmp(&b.name));
    members.extend(own);
    members
}

/// A struct for the dictionary and the function converting a JS value to it
/// (<https://webidl.spec.whatwg.org/#js-dictionary>). A member that is not
/// required and has no default is an `Option`, `None` when absent.
pub fn dictionary(dictionary: &Dictionary, all: &[Dictionary]) -> String {
    let name = &dictionary.name;
    let members = dictionary_members(dictionary, all);
    let mut fields = String::new();
    let mut body = String::new();
    for member in &members {
        let field = snake_case(&member.name);
        let arg = Argument {
            name: member.name.clone(),
            ty: member.ty.clone(),
            optional: !member.required,
            default: member.default.clone(),
            variadic: false,
        };
        writeln!(fields, "    pub(super) {field}: {},", arg_type(&arg)).unwrap();
        writeln!(
            body,
            "let v = match object {{ Some(object) => {{ let key = v8_str(scope, {key:?}); \
             object.get(scope, key.into()).ok_or(Error::Pending)? }} None => v8::undefined(scope).into() }};",
            key = member.name
        )
        .unwrap();
        if member.required {
            writeln!(
                body,
                "if v.is_undefined() {{ return Err(Error::Type(\"Failed to read the '{}' property from '{name}': \
                 Required member is undefined.\".into())); }}",
                member.name
            )
            .unwrap();
        }
        body.push_str(&convert_arg(
            &arg,
            &format!("member_{}", field.trim_start_matches("r#")),
        ));
    }
    let construct: String = members
        .iter()
        .map(|m| {
            let field = snake_case(&m.name);
            format!("{field}: member_{}, ", field.trim_start_matches("r#"))
        })
        .collect();
    format!(
        "#[derive(Debug)]\n#[allow(dead_code)]\npub(super) struct {name} {{\n{fields}}}\n\
         #[allow(non_snake_case, unused_variables)]\n\
         fn convert_dictionary_{name}(scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>, \
         value: v8::Local<v8::Value>) -> Fallible<{name}> {{\n\
         let object = if value.is_null_or_undefined() {{ None }} else {{ match v8::Local::<v8::Object>::try_from(value) {{\n\
         Ok(object) => Some(object),\n\
         Err(_) => return Err(Error::Type(\"Failed to convert value to '{name}'.\".into())) }} }};\n\
         {body}Ok({name} {{ {construct}}})\n}}\n"
    )
}
