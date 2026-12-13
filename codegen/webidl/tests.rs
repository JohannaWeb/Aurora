use super::*;

#[test]
fn parses_comments_and_orders_cross_file_inheritance() {
    let mut interfaces = parse("// child\ninterface Element : Node {}; /* root later */").unwrap();
    interfaces.extend(parse("interface Node : EventTarget {}; interface EventTarget {};").unwrap());
    assert_eq!(
        inheritance_order(interfaces)
            .unwrap()
            .iter()
            .map(|i| i.name.as_str())
            .collect::<Vec<_>>(),
        ["EventTarget", "Node", "Element"]
    );
}

#[test]
fn parses_members() {
    let interfaces = parse(
        r#"interface Node {
            const unsigned short ELEMENT_NODE = 1;
            readonly attribute DOMString? nodeValue;
            [CEReactions] attribute unsigned long long size;
            attribute [LegacyNullToEmptyString] DOMString data;
            boolean contains(Node? other);
            [CEReactions] undefined set(DOMString _default,
                optional unrestricted double x = 1.5, optional boolean flag);
        };"#,
    )
    .unwrap();
    let members = &interfaces[0].members;
    assert_eq!(
        members[0],
        Member::Const {
            name: "ELEMENT_NODE".into(),
            ty: Type {
                kind: TypeKind::Integer {
                    bits: 16,
                    signed: false
                },
                nullable: false,
                null_to_empty: false,
            },
            value: "1".into(),
        }
    );
    assert!(
        matches!(&members[1], Member::Attribute { readonly: true, ty, .. }
        if ty.nullable && ty.kind == TypeKind::String)
    );
    assert!(
        matches!(&members[2], Member::Attribute { readonly: false, ce_reactions: true, ty, .. }
        if ty.kind == TypeKind::Integer { bits: 64, signed: false })
    );
    assert!(matches!(&members[3], Member::Attribute { ty, .. }
        if ty.null_to_empty && ty.kind == TypeKind::String));
    let Member::Operation {
        args,
        ce_reactions,
        ret,
        ..
    } = &members[5]
    else {
        panic!("expected operation");
    };
    assert!(*ce_reactions && ret.kind == TypeKind::Undefined);
    assert_eq!(args[0].name, "default");
    assert_eq!(args[1].default.as_deref(), Some("1.5"));
    assert!(args[2].optional && args[2].default.is_none());
}

#[test]
fn resolves_mixins_into_including_interfaces() {
    let definitions = parse_definitions(
        "interface mixin M { readonly attribute HTMLCollection children; };
         interface A { readonly attribute long x; }; A includes M;",
    )
    .unwrap();
    let interfaces = resolve_mixins(definitions.interfaces, &definitions.includes).unwrap();
    assert_eq!(interfaces.len(), 1);
    assert_eq!(interfaces[0].includes[0].name, "M");
    for (source, error) in [
        ("interface A {}; A includes Missing;", "unknown mixin"),
        ("interface mixin M {}; B includes M;", "unknown interface"),
        (
            "interface mixin M { attribute long x; }; interface A { attribute long x; }; A includes M;",
            "clashes",
        ),
    ] {
        let definitions = parse_definitions(source).unwrap();
        let error_text = resolve_mixins(definitions.interfaces, &definitions.includes).unwrap_err();
        assert!(error_text.contains(error), "{source}");
    }
    for source in [
        "interface A { attribute NodeList x; };",
        "interface A { NodeList? f(); };",
        "interface A { undefined f(NodeList x); };",
        "interface A {}; A includes M;",
    ] {
        assert!(parse(source).is_err(), "{source}");
    }
}

fn resolved(source: &str) -> Result<Definitions, String> {
    let mut definitions = parse_definitions(source)?;
    resolve_dictionaries(&mut definitions.interfaces, &mut definitions.dictionaries)?;
    Ok(definitions)
}

#[test]
fn parses_and_resolves_dictionaries() {
    let definitions = resolved(
        "dictionary Base { boolean capture = false; };
         dictionary Options : Base { required DOMString name; Node? target = null; long count; };
         interface A { undefined f(DOMString x, optional Options options = {}); };",
    )
    .unwrap();
    let options = &definitions.dictionaries[1];
    assert_eq!(options.parent.as_deref(), Some("Base"));
    assert!(options.members[0].required);
    assert_eq!(options.members[1].default.as_deref(), Some("null"));
    assert_eq!(options.members[2].default, None);
    let Member::Operation { args, .. } = &definitions.interfaces[0].members[0] else {
        panic!("expected an operation");
    };
    assert_eq!(args[1].ty.kind, TypeKind::Dictionary("Options".into()));
    assert_eq!(args[1].default.as_deref(), Some("{}"));
    assert_eq!(args[0].ty.kind, TypeKind::String);

    for (source, error) in [
        ("dictionary D : Missing {};", "unknown parent"),
        ("dictionary D : E {}; dictionary E : D {};", "cycle"),
        (
            "dictionary B { long x; }; dictionary D : B { long x; };",
            "shadows",
        ),
        ("dictionary D {}; dictionary D {};", "duplicate dictionary"),
        ("dictionary D {}; dictionary E { D inner; };", "nested"),
        (
            "dictionary D {}; interface A { attribute D x; };",
            "only valid as an argument",
        ),
        ("dictionary D {}; interface A { D f(); };", "return"),
        (
            "dictionary D {}; interface A { undefined f(D? x); };",
            "nullable",
        ),
        (
            "dictionary D {}; interface A { undefined f(optional D x); };",
            "= {}",
        ),
    ] {
        assert!(resolved(source).unwrap_err().contains(error), "{source}");
    }
    for source in [
        "dictionary D { required long x = 1; };",
        "dictionary D { long x; long x; };",
        "dictionary D { undefined x; };",
        "dictionary D { long x }",
    ] {
        assert!(parse_definitions(source).is_err(), "{source}");
    }
}

#[test]
fn parses_variadic_node_or_string_arguments() {
    let interfaces = parse(
        "interface A { undefined f(DOMString a, (Node or DOMString)... nodes); \
         undefined g(long... xs); undefined h(optional double x = 1.5); };",
    )
    .unwrap();
    let Member::Operation { args, .. } = &interfaces[0].members[0] else {
        panic!()
    };
    assert!(args[1].variadic && args[1].ty.kind == TypeKind::NodeOrString);
    assert!(!args[0].variadic);
    let Member::Operation { args, .. } = &interfaces[0].members[2] else {
        panic!()
    };
    assert_eq!(args[0].default.as_deref(), Some("1.5"));
    for source in [
        "interface A { undefined f(long... xs, long y); };",
        "interface A { undefined f(optional long... xs); };",
        "interface A { undefined f(long?... xs); };",
        "interface A { undefined f((Node or long) x); };",
        "interface A { undefined f((Node and DOMString) x); };",
    ] {
        assert!(parse(source).is_err(), "{source}");
    }
}

#[test]
fn parses_stringifier_attributes() {
    let interfaces = parse("interface A { stringifier attribute USVString href; };").unwrap();
    assert!(matches!(
        &interfaces[0].members[0],
        Member::Attribute {
            stringifier: true,
            ..
        }
    ));
    for source in [
        "interface A { stringifier attribute long x; };",
        "interface A { stringifier DOMString f(); };",
    ] {
        assert!(parse(source).is_err(), "{source}");
    }
}

#[test]
fn rejects_invalid_or_unsupported_idl() {
    for source in [
        "interface {};",
        "interface A {}",
        "/* unfinished",
        "partial interface A {};",
        "interface A {}; garbage",
        "interface A { [SameObject] readonly attribute long x; };",
        "interface A { any x(); };",
        "interface A { undefined f(long a); undefined f(); };",
        "interface A { undefined f(optional long a, long b); };",
        "interface A { const DOMString X = \"x\"; };",
        "interface A { attribute undefined x; };",
        "interface A { attribute [LegacyNullToEmptyString] DOMString? x; };",
        "interface A { attribute [LegacyNullToEmptyString] long x; };",
        "interface A { attribute [Clamp] long x; };",
    ] {
        assert!(parse(source).is_err(), "{source}");
    }
    for source in [
        "interface A {}; interface A {};",
        "interface A : Missing {};",
        "interface A : B {}; interface B : A {};",
        "interface A { attribute Missing x; };",
    ] {
        assert!(
            inheritance_order(parse(source).unwrap()).is_err(),
            "{source}"
        );
    }
}
