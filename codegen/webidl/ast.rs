/// A WebIDL subset: interfaces with constants, regular attributes and
/// regular operations, plus dictionaries. Anything outside it is a parse
/// error rather than silently ignored, so unsupported IDL can't produce
/// wrong bindings.
#[derive(Clone, Debug, PartialEq)]
pub struct Interface {
    pub name: String,
    pub parent: Option<String>,
    pub members: Vec<Member>,
    /// `interface mixin`: never installed itself, only through `includes`.
    pub mixin: bool,
    /// Mixins this interface includes, resolved by [`super::resolve_mixins`].
    pub includes: Vec<Interface>,
}

/// `dictionary Name [: Parent] { ... };`
#[derive(Clone, Debug, PartialEq)]
pub struct Dictionary {
    pub name: String,
    pub parent: Option<String>,
    pub members: Vec<DictionaryMember>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DictionaryMember {
    pub name: String,
    pub ty: Type,
    pub required: bool,
    pub default: Option<String>,
}

/// Everything one IDL source declares.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Definitions {
    pub interfaces: Vec<Interface>,
    pub includes: Vec<Includes>,
    pub dictionaries: Vec<Dictionary>,
}

/// `A includes B;`
#[derive(Clone, Debug, PartialEq)]
pub struct Includes {
    pub interface: String,
    pub mixin: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Member {
    Const {
        name: String,
        ty: Type,
        value: String,
    },
    /// `stringifier` also makes `toString()` return the attribute.
    Attribute {
        name: String,
        ty: Type,
        readonly: bool,
        ce_reactions: bool,
        stringifier: bool,
    },
    Operation {
        name: String,
        ret: Type,
        args: Vec<Argument>,
        ce_reactions: bool,
    },
}

impl Member {
    pub fn name(&self) -> &str {
        match self {
            Member::Const { name, .. }
            | Member::Attribute { name, .. }
            | Member::Operation { name, .. } => name,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Type {
    pub kind: TypeKind,
    pub nullable: bool,
    /// `[LegacyNullToEmptyString]`: `null` converts to `""`, not `"null"`.
    pub null_to_empty: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeKind {
    String,
    Boolean,
    Integer {
        bits: u8,
        signed: bool,
    },
    Float {
        double: bool,
        unrestricted: bool,
    },
    Undefined,
    Interface(String),
    /// `NodeList`/`HTMLCollection`, returned as a fresh JS array until those
    /// interfaces exist. Only valid as a non-null read-only attribute's or
    /// operation result's type.
    NodeArray,
    /// `(Node or DOMString)`, the only union supported so far.
    NodeOrString,
    /// A dictionary type, only as an operation argument. The parser reads
    /// every other capitalized name as an interface; [`super::resolve_dictionaries`]
    /// turns the ones naming a dictionary into this.
    Dictionary(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Argument {
    pub name: String,
    pub ty: Type,
    pub optional: bool,
    pub default: Option<String>,
    /// `T... name`: takes the remaining arguments. Only the last argument.
    pub variadic: bool,
}
