use super::ast::{
    Argument, Definitions, Dictionary, DictionaryMember, Includes, Interface, Member, Type,
    TypeKind,
};
use super::lexer::{Tokens, tokenize};

/// Interfaces and mixins only; `includes` statements are an error here.
#[allow(dead_code)] // build.rs reads includes through parse_definitions.
pub fn parse(source: &str) -> Result<Vec<Interface>, String> {
    let definitions = parse_definitions(source)?;
    match definitions.includes.first() {
        Some(i) => Err(format!("unexpected includes statement for {}", i.interface)),
        None => Ok(definitions.interfaces),
    }
}

pub fn parse_definitions(source: &str) -> Result<Definitions, String> {
    let tokens = tokenize(source)?;
    let mut tokens = Tokens::new(&tokens);
    let mut interfaces = Vec::new();
    let mut includes = Vec::new();
    let mut dictionaries = Vec::new();
    while tokens.peek().is_some() {
        if tokens.eat("dictionary") {
            dictionaries.push(dictionary(&mut tokens)?);
            continue;
        }
        if tokens.peek() != Some("interface") {
            let interface = tokens.identifier()?;
            tokens.expect("includes")?;
            let mixin = tokens.identifier()?;
            tokens.expect(";")?;
            includes.push(Includes { interface, mixin });
            continue;
        }
        tokens.expect("interface")?;
        let mixin = tokens.eat("mixin");
        let name = tokens.identifier()?;
        let parent = if !mixin && tokens.eat(":") {
            Some(tokens.identifier()?)
        } else {
            None
        };
        tokens.expect("{")?;
        let mut members: Vec<Member> = Vec::new();
        while !tokens.eat("}") {
            let member = member(&mut tokens).map_err(|e| format!("{name}: {e}"))?;
            if members.iter().any(|m| m.name() == member.name()) {
                return Err(format!(
                    "{name}: duplicate member {} (overloads are unsupported)",
                    member.name()
                ));
            }
            members.push(member);
        }
        tokens.expect(";")?;
        interfaces.push(Interface {
            name,
            parent,
            members,
            mixin,
            includes: Vec::new(),
        });
    }
    Ok(Definitions {
        interfaces,
        includes,
        dictionaries,
    })
}

/// The body of `dictionary Name [: Parent] { ... };`, after the keyword.
fn dictionary(tokens: &mut Tokens) -> Result<Dictionary, String> {
    let name = tokens.identifier()?;
    let parent = if tokens.eat(":") {
        Some(tokens.identifier()?)
    } else {
        None
    };
    tokens.expect("{")?;
    let mut members: Vec<DictionaryMember> = Vec::new();
    while !tokens.eat("}") {
        let required = tokens.eat("required");
        let ty = parse_type(tokens).map_err(|e| format!("{name}: {e}"))?;
        if matches!(ty.kind, TypeKind::Undefined | TypeKind::NodeArray) {
            return Err(format!("{name}: member of type {:?}", ty.kind));
        }
        let member = tokens.identifier()?;
        let default = if tokens.eat("=") {
            Some(default_literal(tokens)?)
        } else {
            None
        };
        if required && default.is_some() {
            return Err(format!("{name}.{member}: required member with a default"));
        }
        tokens.expect(";")?;
        if members.iter().any(|m| m.name == member) {
            return Err(format!("{name}: duplicate member {member}"));
        }
        members.push(DictionaryMember {
            name: member,
            ty,
            required,
            default,
        });
    }
    tokens.expect(";")?;
    Ok(Dictionary {
        name,
        parent,
        members,
    })
}

/// A default value: one literal token, or `{}` for a dictionary.
fn default_literal(tokens: &mut Tokens) -> Result<String, String> {
    match tokens.next().ok_or("missing default value")? {
        "{" => {
            tokens.expect("}")?;
            Ok("{}".into())
        }
        literal => Ok(literal.to_string()),
    }
}

fn member(tokens: &mut Tokens) -> Result<Member, String> {
    let mut ce_reactions = false;
    if tokens.eat("[") {
        loop {
            match tokens.identifier()?.as_str() {
                "CEReactions" => ce_reactions = true,
                // Only says the result is a fresh object; nothing to generate.
                "NewObject" => {}
                other => return Err(format!("unsupported extended attribute [{other}]")),
            }
            if tokens.eat("]") {
                break;
            }
            tokens.expect(",")?;
        }
    }
    if tokens.eat("const") {
        if ce_reactions {
            return Err("[CEReactions] on a constant".into());
        }
        let ty = parse_type(tokens)?;
        if ty.nullable || !matches!(ty.kind, TypeKind::Integer { .. } | TypeKind::Boolean) {
            return Err("constants must be integer or boolean".into());
        }
        let name = tokens.identifier()?;
        tokens.expect("=")?;
        let value = tokens.next().ok_or("missing constant value")?.to_string();
        tokens.expect(";")?;
        return Ok(Member::Const { name, ty, value });
    }
    let stringifier = tokens.eat("stringifier");
    let readonly = tokens.eat("readonly");
    if stringifier && tokens.peek() != Some("attribute") && !readonly {
        return Err("only stringifier attributes are supported".into());
    }
    if readonly || tokens.peek() == Some("attribute") {
        tokens.expect("attribute")?;
        let ty = parse_type(tokens)?;
        if ty.kind == TypeKind::Undefined {
            return Err("attribute of type undefined".into());
        }
        if ty.kind == TypeKind::NodeArray && (!readonly || ty.nullable) {
            return Err("NodeList/HTMLCollection only as a non-null readonly attribute".into());
        }
        if stringifier && ty.kind != TypeKind::String {
            return Err("a stringifier attribute must be a string".into());
        }
        let name = tokens.identifier()?;
        tokens.expect(";")?;
        return Ok(Member::Attribute {
            name,
            ty,
            readonly,
            ce_reactions,
            stringifier,
        });
    }
    let ret = parse_type(tokens)?;
    if ret.kind == TypeKind::NodeArray && ret.nullable {
        return Err("NodeList/HTMLCollection results cannot be nullable".into());
    }
    let name = tokens.identifier()?;
    tokens.expect("(")?;
    let mut args: Vec<Argument> = Vec::new();
    while !tokens.eat(")") {
        if !args.is_empty() {
            tokens.expect(",")?;
        }
        if args.last().is_some_and(|a: &Argument| a.variadic) {
            return Err("a variadic argument must be the last one".into());
        }
        let optional = tokens.eat("optional");
        let ty = parse_type(tokens)?;
        if matches!(ty.kind, TypeKind::Undefined | TypeKind::NodeArray) {
            return Err(format!("argument of type {:?}", ty.kind));
        }
        let variadic = tokens.eat("...");
        if variadic && (optional || ty.nullable) {
            return Err("variadic arguments cannot be optional or nullable".into());
        }
        let arg_name = tokens.identifier()?;
        let default = if optional && tokens.eat("=") {
            Some(default_literal(tokens)?)
        } else {
            None
        };
        if !optional && !variadic && args.iter().any(|a| a.optional) {
            return Err(format!(
                "required argument {arg_name} follows an optional one"
            ));
        }
        args.push(Argument {
            name: arg_name,
            ty,
            optional,
            default,
            variadic,
        });
    }
    tokens.expect(";")?;
    Ok(Member::Operation {
        name,
        ret,
        args,
        ce_reactions,
    })
}

fn parse_type(tokens: &mut Tokens) -> Result<Type, String> {
    let integer = |bits, signed| TypeKind::Integer { bits, signed };
    let float = |double, unrestricted| TypeKind::Float {
        double,
        unrestricted,
    };
    let mut null_to_empty = false;
    if tokens.eat("[") {
        match tokens.identifier()?.as_str() {
            "LegacyNullToEmptyString" => null_to_empty = true,
            other => return Err(format!("unsupported type extended attribute [{other}]")),
        }
        tokens.expect("]")?;
    }
    if tokens.eat("(") {
        let first = tokens.next();
        tokens.expect("or")?;
        let second = tokens.next();
        tokens.expect(")")?;
        let kind = match (first, second) {
            (Some("Node"), Some("DOMString")) | (Some("DOMString"), Some("Node")) => {
                TypeKind::NodeOrString
            }
            _ => return Err(format!("unsupported union ({first:?} or {second:?})")),
        };
        if null_to_empty {
            return Err("[LegacyNullToEmptyString] on a union".into());
        }
        return Ok(Type {
            kind,
            nullable: tokens.eat("?"),
            null_to_empty,
        });
    }
    let kind = match tokens.next() {
        Some("DOMString" | "USVString") => TypeKind::String,
        Some("boolean") => TypeKind::Boolean,
        Some("undefined") => TypeKind::Undefined,
        Some("byte") => integer(8, true),
        Some("octet") => integer(8, false),
        Some("short") => integer(16, true),
        Some("long") if tokens.eat("long") => integer(64, true),
        Some("long") => integer(32, true),
        Some("unsigned") => match tokens.next() {
            Some("short") => integer(16, false),
            Some("long") if tokens.eat("long") => integer(64, false),
            Some("long") => integer(32, false),
            token => {
                return Err(format!(
                    "expected short or long after unsigned, got {token:?}"
                ));
            }
        },
        Some("float") => float(false, false),
        Some("double") => float(true, false),
        Some("unrestricted") => match tokens.next() {
            Some("float") => float(false, true),
            Some("double") => float(true, true),
            token => {
                return Err(format!(
                    "expected float or double after unrestricted, got {token:?}"
                ));
            }
        },
        Some("NodeList" | "HTMLCollection") => TypeKind::NodeArray,
        Some(name) if name.starts_with(|c: char| c.is_ascii_uppercase()) => {
            TypeKind::Interface(name.to_string())
        }
        token => return Err(format!("unsupported type {token:?}")),
    };
    let nullable = tokens.eat("?");
    if nullable && kind == TypeKind::Undefined {
        return Err("undefined cannot be nullable".into());
    }
    if null_to_empty && (nullable || kind != TypeKind::String) {
        return Err("[LegacyNullToEmptyString] needs a non-nullable string type".into());
    }
    Ok(Type {
        kind,
        nullable,
        null_to_empty,
    })
}
