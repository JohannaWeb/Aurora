use std::fmt::Write;

use super::super::webidl::{Argument, Interface, Member, TypeKind};
use super::types::{arg_type, convert, convert_arg, rust_type, snake_case};

/// One callback: an outer V8 entry point and a typed inner function.
#[allow(clippy::too_many_arguments)]
fn callback(
    out: &mut String,
    interface: &str,
    trait_name: &str,
    fn_name: &str,
    trait_call: &str,
    args: &[Argument],
    ret: &str,
    ce_reactions: bool,
    error_context: &str,
) {
    let required = args.iter().filter(|a| !a.optional && !a.variadic).count();
    let mut body =
        format!("let this = unwrap_this(scope, registry, args.this(), {interface:?})?;\n");
    if required > 0 {
        writeln!(body, "check_arity(args, {required}, {error_context:?})?;").unwrap();
    }
    let mut names = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        let name = format!("arg{i}");
        if arg.variadic {
            writeln!(
                body,
                "let mut {name}: {} = Vec::new();\nfor index in {i}..args.length() {{ let v = args.get(index); \
                 {name}.push({}?); }}",
                arg_type(arg),
                convert(&arg.ty.kind)
            )
            .unwrap();
        } else {
            writeln!(body, "let v = args.get({i});").unwrap();
            body.push_str(&convert_arg(arg, &name));
        }
        names.push(name);
    }
    if ce_reactions {
        body.push_str("let _reactions = CeReactionsGuard::new(scope, registry);\n");
    }
    write!(
        body,
        "<Dom as {trait_name}Members>::{trait_call}(scope, registry, &this{})",
        names.iter().map(|n| format!(", {n}")).collect::<String>()
    )
    .unwrap();
    writeln!(
        out,
        "fn {fn_name}_impl<'s>(scope: &mut v8::PinScope<'s, '_>, registry: &Rc<NodeRegistry>, \
         args: &v8::FunctionCallbackArguments<'s>) -> Fallible<{ret}> {{\n{body}\n}}\n\
         fn {fn_name}<'s>(scope: &mut v8::PinScope<'s, '_>, args: v8::FunctionCallbackArguments<'s>, \
         mut rv: v8::ReturnValue) {{\n\
         let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {{ return; }};\n\
         let result = {fn_name}_impl(scope, &registry, &args);\n\
         finish(scope, &registry, result, &mut rv);\n}}"
    )
    .unwrap();
}

/// Trait, callbacks and the template installer for one interface. Members
/// of included mixins get callbacks brand-checked against this interface
/// that call the mixin's trait, which [`mixin_trait`] emits once.
pub fn members(interface: &Interface) -> String {
    let name = &interface.name;
    let mut out = String::new();
    let mut install = format!(
        "#[allow(non_snake_case)]\nfn install_members_{name}(scope: &mut v8::PinScope<'_, '_>, \
         template: v8::Local<v8::FunctionTemplate>) {{\n\
         let proto = template.prototype_template(scope);\n"
    );
    let trait_fns = emit(&mut out, &mut install, name, name, &interface.members);
    for mixin in &interface.includes {
        emit(&mut out, &mut install, name, &mixin.name, &mixin.members);
    }
    install.push_str("let _ = (scope, proto);\n}\n");
    if !trait_fns.is_empty() {
        writeln!(out, "pub(super) trait {name}Members {{\n{trait_fns}}}").unwrap();
    }
    out.push_str(&install);
    out
}

/// The `<Mixin>Members` trait that every including interface's callbacks call.
pub fn mixin_trait(mixin: &Interface) -> String {
    let trait_fns = emit(
        &mut String::new(),
        &mut String::new(),
        &mixin.name,
        &mixin.name,
        &mixin.members,
    );
    format!("pub(super) trait {}Members {{\n{trait_fns}}}\n", mixin.name)
}

/// Callbacks and install statements for `members`, declared by `owner` (the
/// interface itself or a mixin) and installed on `interface`. Returns the
/// owner's trait items.
fn emit(
    out: &mut String,
    install: &mut String,
    interface: &str,
    owner: &str,
    members: &[Member],
) -> String {
    let name = interface;
    let prefix = if owner == interface {
        snake_case(interface)
    } else {
        format!("{}_{}", snake_case(interface), snake_case(owner))
    };
    let mut trait_fns = String::new();
    let receiver = "scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>, this: &NodePtr";
    for member in members {
        match member {
            Member::Const {
                name: const_name,
                ty,
                value,
            } => {
                let value = match ty.kind {
                    TypeKind::Boolean => format!("v8::Boolean::new(scope, {value})"),
                    _ => {
                        let n = if let Some(hex) = value.strip_prefix("0x") {
                            i64::from_str_radix(hex, 16).unwrap()
                        } else {
                            value.parse::<i64>().unwrap()
                        };
                        format!("v8::Number::new(scope, {n}_f64)")
                    }
                };
                writeln!(
                    install,
                    "define_constant(scope, template, proto, {const_name:?}, {value}.into());"
                )
                .unwrap();
            }
            Member::Attribute {
                name: attr,
                ty,
                readonly,
                ce_reactions,
                stringifier,
            } => {
                let getter = format!("{prefix}_get_{}", snake_case(attr).trim_start_matches("r#"));
                let rust_name = snake_case(attr);
                writeln!(
                    trait_fns,
                    "fn {rust_name}({receiver}) -> Fallible<{}>;",
                    rust_type(ty)
                )
                .unwrap();
                let context = format!("Failed to read the '{attr}' property from '{name}'");
                callback(
                    out,
                    name,
                    owner,
                    &getter,
                    &rust_name,
                    &[],
                    &rust_type(ty),
                    false,
                    &context,
                );
                let setter = if *readonly {
                    "None".to_string()
                } else {
                    let setter = format!("{prefix}_set_{}", rust_name.trim_start_matches("r#"));
                    let set_name = format!("set_{}", rust_name.trim_start_matches("r#"));
                    writeln!(
                        trait_fns,
                        "fn {set_name}({receiver}, value: {}) -> Fallible<()>;",
                        rust_type(ty)
                    )
                    .unwrap();
                    let value = Argument {
                        name: "value".into(),
                        ty: ty.clone(),
                        optional: false,
                        default: None,
                        variadic: false,
                    };
                    let context = format!("Failed to set the '{attr}' property on '{name}'");
                    callback(
                        out,
                        name,
                        owner,
                        &setter,
                        &set_name,
                        &[value],
                        "()",
                        *ce_reactions,
                        &context,
                    );
                    format!("Some(accessor(scope, {setter}, \"set {attr}\", 1))")
                };
                writeln!(
                    install,
                    "let getter = accessor(scope, {getter}, \"get {attr}\", 0);\n\
                     proto.set_accessor_property(v8_str(scope, {attr:?}).into(), Some(getter), {setter}, \
                     v8::PropertyAttribute::NONE);"
                )
                .unwrap();
                if *stringifier {
                    writeln!(
                        install,
                        "let function = accessor(scope, {getter}, \"toString\", 0);\n\
                         proto.set_with_attr(v8_str(scope, \"toString\").into(), function.into(), \
                         v8::PropertyAttribute::NONE);"
                    )
                    .unwrap();
                }
            }
            Member::Operation {
                name: op,
                ret,
                args,
                ce_reactions,
            } => {
                let rust_name = snake_case(op);
                let fn_name = format!("{prefix}_{}", rust_name.trim_start_matches("r#"));
                let params: String = args
                    .iter()
                    .map(|a| format!(", {}: {}", snake_case(&a.name), arg_type(a)))
                    .collect();
                writeln!(
                    trait_fns,
                    "fn {rust_name}({receiver}{params}) -> Fallible<{}>;",
                    rust_type(ret)
                )
                .unwrap();
                let context = format!("Failed to execute '{op}' on '{name}'");
                callback(
                    out,
                    name,
                    owner,
                    &fn_name,
                    &rust_name,
                    args,
                    &rust_type(ret),
                    *ce_reactions,
                    &context,
                );
                let length = args.iter().filter(|a| !a.optional && !a.variadic).count();
                writeln!(
                    install,
                    "let function = accessor(scope, {fn_name}, {op:?}, {length});\n\
                     proto.set_with_attr(v8_str(scope, {op:?}).into(), function.into(), \
                     v8::PropertyAttribute::NONE);"
                )
                .unwrap();
            }
        }
    }
    trait_fns
}
