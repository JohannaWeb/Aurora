use std::collections::BTreeSet;

use super::ast::{Dictionary, Includes, Interface, Member, Type, TypeKind};

/// Turns interface-typed operation arguments and dictionary members that
/// name a dictionary into [`TypeKind::Dictionary`], and checks the
/// dictionaries: known parents, no cycles, no shadowed inherited members,
/// and dictionaries only where they are supported (non-nullable operation
/// arguments, optional ones defaulting to `{}`).
pub fn resolve_dictionaries(
    interfaces: &mut [Interface],
    dictionaries: &mut [Dictionary],
) -> Result<(), String> {
    let names: BTreeSet<String> = dictionaries.iter().map(|d| d.name.clone()).collect();
    if names.len() != dictionaries.len() {
        return Err("duplicate dictionary name".into());
    }
    let is_dictionary = |ty: &Type| matches!(&ty.kind, TypeKind::Interface(n) if names.contains(n));
    for dictionary in dictionaries.iter() {
        let mut seen: Vec<&str> = dictionary.members.iter().map(|m| m.name.as_str()).collect();
        let mut parent = dictionary.parent.as_deref();
        let mut depth = 0;
        while let Some(name) = parent {
            let found = dictionaries
                .iter()
                .find(|d| d.name == name)
                .ok_or_else(|| format!("{}: unknown parent dictionary {name}", dictionary.name))?;
            depth += 1;
            if depth > dictionaries.len() {
                return Err(format!("{}: dictionary inheritance cycle", dictionary.name));
            }
            for member in &found.members {
                if seen.contains(&member.name.as_str()) {
                    return Err(format!(
                        "{}: member {} shadows {name}'s",
                        dictionary.name, member.name
                    ));
                }
                seen.push(&member.name);
            }
            parent = found.parent.as_deref();
        }
        if let Some(member) = dictionary.members.iter().find(|m| is_dictionary(&m.ty)) {
            return Err(format!(
                "{}.{}: nested dictionaries are unsupported",
                dictionary.name, member.name
            ));
        }
    }
    for interface in interfaces.iter_mut() {
        for member in &mut interface.members {
            match member {
                Member::Const { ty, name, .. } | Member::Attribute { ty, name, .. }
                    if is_dictionary(ty) =>
                {
                    return Err(format!(
                        "{}.{name}: a dictionary is only valid as an argument",
                        interface.name
                    ));
                }
                Member::Operation {
                    name, ret, args, ..
                } => {
                    if is_dictionary(ret) {
                        return Err(format!(
                            "{}.{name}: dictionary return types are unsupported",
                            interface.name
                        ));
                    }
                    for arg in args.iter_mut().filter(|a| is_dictionary(&a.ty)) {
                        if arg.ty.nullable {
                            return Err(format!(
                                "{}.{name}: a dictionary cannot be nullable",
                                interface.name
                            ));
                        }
                        if arg.optional && arg.default.as_deref() != Some("{}") {
                            return Err(format!(
                                "{}.{name}: optional dictionary {} needs = {{}}",
                                interface.name, arg.name
                            ));
                        }
                        if let TypeKind::Interface(dictionary) = &arg.ty.kind {
                            arg.ty.kind = TypeKind::Dictionary(dictionary.clone());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Attaches each included mixin to its interface and drops the mixins from
/// the list. Unknown names, double inclusion and member clashes are errors.
pub fn resolve_mixins(
    definitions: Vec<Interface>,
    includes: &[Includes],
) -> Result<Vec<Interface>, String> {
    let (mixins, mut interfaces): (Vec<_>, Vec<_>) = definitions.into_iter().partition(|i| i.mixin);
    for include in includes {
        let mixin = mixins
            .iter()
            .find(|m| m.name == include.mixin)
            .ok_or_else(|| format!("unknown mixin: {}", include.mixin))?;
        let interface = interfaces
            .iter_mut()
            .find(|i| i.name == include.interface)
            .ok_or_else(|| format!("unknown interface: {}", include.interface))?;
        if interface.includes.iter().any(|m| m.name == mixin.name) {
            return Err(format!("{} includes {} twice", interface.name, mixin.name));
        }
        let names = interface
            .members
            .iter()
            .chain(interface.includes.iter().flat_map(|m| &m.members));
        let names: Vec<&str> = names.map(Member::name).collect();
        if let Some(clash) = mixin.members.iter().find(|m| names.contains(&m.name())) {
            return Err(format!(
                "{}: {} from {} clashes",
                interface.name,
                clash.name(),
                mixin.name
            ));
        }
        interface.includes.push(mixin.clone());
    }
    Ok(interfaces)
}

pub fn inheritance_order(mut pending: Vec<Interface>) -> Result<Vec<Interface>, String> {
    let mut names = BTreeSet::new();
    for interface in &pending {
        if !names.insert(interface.name.clone()) {
            return Err(format!("duplicate interface: {}", interface.name));
        }
    }
    for interface in &pending {
        if let Some(parent) = &interface.parent
            && !names.contains(parent)
        {
            return Err(format!("unknown parent: {parent}"));
        }
        for member in interface
            .members
            .iter()
            .chain(interface.includes.iter().flat_map(|m| &m.members))
        {
            let types: Vec<&Type> = match member {
                Member::Const { .. } => Vec::new(),
                Member::Attribute { ty, .. } => vec![ty],
                Member::Operation { ret, args, .. } => std::iter::once(ret)
                    .chain(args.iter().map(|a| &a.ty))
                    .collect(),
            };
            for ty in types {
                if let TypeKind::Interface(name) = &ty.kind
                    && !names.contains(name)
                {
                    return Err(format!(
                        "{}.{}: unknown type {name}",
                        interface.name,
                        member.name()
                    ));
                }
            }
        }
    }
    let mut ordered: Vec<Interface> = Vec::new();
    while !pending.is_empty() {
        let index = pending
            .iter()
            .position(|i| {
                i.parent
                    .as_ref()
                    .is_none_or(|parent| ordered.iter().any(|i| &i.name == parent))
            })
            .ok_or("interface inheritance cycle")?;
        ordered.push(pending.remove(index));
    }
    Ok(ordered)
}
