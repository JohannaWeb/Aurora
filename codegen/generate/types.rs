use super::super::webidl::{Argument, Type, TypeKind};

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "box", "break", "const", "continue", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "static", "struct", "trait", "true", "type", "unsafe", "use", "where",
    "while", "yield",
];

/// `compareDocumentPosition` → `compare_document_position`,
/// `innerHTML` → `inner_html`.
pub fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            let prev_lower = chars[i - 1].is_ascii_lowercase() || chars[i - 1].is_ascii_digit();
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if prev_lower || (next_lower && chars[i - 1].is_ascii_uppercase()) {
                out.push('_');
            }
        }
        out.push(c.to_ascii_lowercase());
    }
    if KEYWORDS.contains(&out.as_str()) {
        out.insert_str(0, "r#");
    }
    out
}

pub(super) fn base_type(kind: &TypeKind) -> String {
    match kind {
        TypeKind::String => "String".into(),
        TypeKind::Boolean => "bool".into(),
        TypeKind::Integer { bits, signed } => format!("{}{bits}", if *signed { "i" } else { "u" }),
        TypeKind::Float { double, .. } => if *double { "f64" } else { "f32" }.into(),
        TypeKind::Undefined => "()".into(),
        TypeKind::Interface(_) => "NodePtr".into(),
        TypeKind::NodeArray => "Vec<NodePtr>".into(),
        TypeKind::NodeOrString => "NodeOrString".into(),
        TypeKind::Dictionary(name) => name.clone(),
    }
}

pub(super) fn rust_type(ty: &Type) -> String {
    if ty.nullable {
        format!("Option<{}>", base_type(&ty.kind))
    } else {
        base_type(&ty.kind)
    }
}

pub(super) fn arg_type(arg: &Argument) -> String {
    if arg.variadic {
        return format!("Vec<{}>", base_type(&arg.ty.kind));
    }
    // An optional argument without a default can be absent: `Option`. When it
    // is also nullable, null and absent both map to `None`.
    if arg.optional && arg.default.is_none() && !arg.ty.nullable {
        format!("Option<{}>", base_type(&arg.ty.kind))
    } else {
        rust_type(&arg.ty)
    }
}

/// Expression converting the JS value `v` to the (non-nullable) Rust type,
/// evaluating to `Fallible<T>`.
pub(super) fn convert(kind: &TypeKind) -> String {
    match kind {
        TypeKind::String => "conv::string(scope, v)".into(),
        TypeKind::Boolean => "Ok(v.boolean_value(scope))".into(),
        TypeKind::Integer { bits, signed } => {
            format!(
                "conv::integer(scope, v, {bits}, {signed}).map(|x| x as {})",
                base_type(kind)
            )
        }
        TypeKind::Float {
            double,
            unrestricted,
        } if *double => format!("conv::float(scope, v, true, {unrestricted})"),
        TypeKind::Float { unrestricted, .. } => {
            format!("conv::float(scope, v, false, {unrestricted}).map(|x| x as f32)")
        }
        TypeKind::Interface(name) => format!("conv::interface(scope, registry, v, {name:?})"),
        TypeKind::Dictionary(name) => format!("convert_dictionary_{name}(scope, registry, v)"),
        TypeKind::NodeOrString => "conv::node_or_string(scope, registry, v)".into(),
        TypeKind::Undefined | TypeKind::NodeArray => unreachable!("rejected by the parser"),
    }
}

fn default_value(arg: &Argument, literal: &str) -> String {
    match (&arg.ty.kind, literal) {
        (_, "null") => {
            assert!(
                arg.ty.nullable,
                "{}: null default on non-nullable type",
                arg.name
            );
            "None".into()
        }
        (TypeKind::String, s) if s.starts_with('"') => wrap(arg, &format!("String::from({s})")),
        (TypeKind::Boolean, "true" | "false") => wrap(arg, literal),
        (TypeKind::Integer { .. } | TypeKind::Float { .. }, n) => {
            let n: f64 = n
                .parse()
                .unwrap_or_else(|_| panic!("{}: bad default {n}", arg.name));
            // A typed literal (`0.0_f64`, `3_i32`) needs no cast.
            let ty = base_type(&arg.ty.kind);
            let literal = if ty.starts_with('f') {
                format!("{n:?}_{ty}")
            } else {
                format!("{}_{ty}", n as i64)
            };
            wrap(arg, &literal)
        }
        (_, other) => panic!("{}: unsupported default {other}", arg.name),
    }
}

fn wrap(arg: &Argument, value: &str) -> String {
    if arg.ty.nullable {
        format!("Some({value})")
    } else {
        value.into()
    }
}

/// Statement binding `name` to the converted value of `v`.
pub(super) fn convert_arg(arg: &Argument, name: &str) -> String {
    let conversion = convert(&arg.ty.kind);
    // A dictionary converts `undefined` to its defaults, which is also what
    // the only default the parser accepts for one (`{}`) means.
    if matches!(arg.ty.kind, TypeKind::Dictionary(_)) {
        return format!("let {name}: {} = {conversion}?;\n", arg_type(arg));
    }
    let value = if arg.ty.nullable {
        format!("if v.is_null_or_undefined() {{ None }} else {{ Some({conversion}?) }}")
    } else if arg.ty.null_to_empty {
        format!("if v.is_null() {{ String::new() }} else {{ {conversion}? }}")
    } else if arg.optional && arg.default.is_none() {
        format!("if v.is_undefined() {{ None }} else {{ Some({conversion}?) }}")
    } else {
        format!("{conversion}?")
    };
    let value = match &arg.default {
        Some(default) => format!(
            "if v.is_undefined() {{ {} }} else {{ {value} }}",
            default_value(arg, default)
        ),
        None => value,
    };
    format!("let {name}: {} = {value};\n", arg_type(arg))
}
