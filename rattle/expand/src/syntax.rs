//! What the parser records of an item that derives a trait the expander writes out.
//!
//! Types and bounds stay source text: the generated impls repeat them as written. The parser
//! keeps the token range of each type so that the generator can ask what shape it has.

/// A range of tokens, by index: from `lo` up to, not including, `hi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Range {
    /// The first token.
    pub(crate) lo: usize,
    /// One past the last token.
    pub(crate) hi: usize,
}

/// What an outer attribute is, as far as the expander cares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttrKind {
    /// A doc comment or `#[doc = …]`.
    Doc,
    /// `#[derive(…)]`: each path of the list as written, and its last segment.
    Derive(Vec<(String, String)>),
    /// `#[serde(…)]`: the tokens between the parentheses.
    Serde(Range),
    /// `#[schemars(…)]`: the tokens between the parentheses.
    Schemars(Range),
    /// `#[arg(…)]`, `#[command(…)]`, `#[value(…)]`, `#[group(…)]` or `#[clap(…)]`: which
    /// one, and the tokens between the parentheses.
    Clap(ClapAttr, Range),
    /// `#[cfg(…)]`.
    Cfg,
    /// `#[cfg_attr(…)]`; the flag says that it names serde, schemars or one of their derives.
    CfgAttr(bool),
    /// Any other attribute, by the last segment of its path.
    Other(String),
}

/// The attributes clap's derives read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClapAttr {
    /// `#[arg(…)]`.
    Arg,
    /// `#[command(…)]`.
    Command,
    /// `#[value(…)]`.
    Value,
    /// `#[group(…)]`.
    Group,
    /// `#[clap(…)]`, the old name of the three.
    Clap,
}

impl ClapAttr {
    /// The attribute's name.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Arg => "arg",
            Self::Command => "command",
            Self::Value => "value",
            Self::Group => "group",
            Self::Clap => "clap",
        }
    }
}

/// The derives of clap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClapDerive {
    /// `Parser`.
    Parser,
    /// `Args`.
    Args,
    /// `Subcommand`.
    Subcommand,
    /// `ValueEnum`.
    ValueEnum,
}

impl ClapDerive {
    /// Every derive of clap.
    pub(crate) const ALL: [Self; 4] = [Self::Parser, Self::Args, Self::Subcommand, Self::ValueEnum];

    /// The derive's name.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Parser => "Parser",
            Self::Args => "Args",
            Self::Subcommand => "Subcommand",
            Self::ValueEnum => "ValueEnum",
        }
    }
}

/// One outer attribute and the bytes it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Attr {
    /// What it is.
    pub(crate) kind: AttrKind,
    /// The offset of its first byte.
    pub(crate) start: usize,
    /// The offset after its last byte.
    pub(crate) end: usize,
}

/// The kind of a generic parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParamKind {
    /// `'a`.
    Lifetime,
    /// `T`.
    Type,
    /// `const N: usize`.
    Const,
}

/// One generic parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Param {
    /// Which kind it is.
    pub(crate) kind: ParamKind,
    /// Its name; a lifetime's includes the apostrophe.
    pub(crate) name: String,
    /// The parameter as an impl header declares it: as written, without a default.
    pub(crate) decl: String,
}

/// An item's generics.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Generics {
    /// The parameters, in order.
    pub(crate) params: Vec<Param>,
    /// The predicates of the where clause, as written.
    pub(crate) predicates: Vec<String>,
}

/// A field of a struct or of a variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Field {
    /// Its name as written (a raw identifier keeps its prefix); none in a tuple.
    pub(crate) name: Option<String>,
    /// The tokens of its type.
    pub(crate) ty: Range,
    /// Its attributes.
    pub(crate) attrs: Vec<Attr>,
    /// The offset of its first byte, for error messages.
    pub(crate) start: usize,
}

/// The fields of a struct or of a variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fields {
    /// `{ a: A, b: B }`.
    Named(Vec<Field>),
    /// `(A, B)`.
    Tuple(Vec<Field>),
    /// No fields and no delimiters.
    Unit,
}

/// A variant of an enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Variant {
    /// Its name as written.
    pub(crate) name: String,
    /// Its fields.
    pub(crate) fields: Fields,
    /// Its attributes.
    pub(crate) attrs: Vec<Attr>,
    /// The offset of its first byte, for error messages.
    pub(crate) start: usize,
}

/// The body of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Data {
    /// A struct.
    Struct(Fields),
    /// An enum.
    Enum(Vec<Variant>),
    /// An enum in a `macro_rules!` transcriber whose variants are one repetition of unit
    /// variants, each renamed by a metavariable.
    MacroEnum(MacroEnum),
}

/// The one enum shape the expander accepts inside a `macro_rules!` transcriber:
/// `$( … #[serde(rename = $name)] $variant, )+`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MacroEnum {
    /// The metavariable that holds a variant's identifier, with its `$`.
    pub(crate) variant: String,
    /// The metavariable that holds a variant's serde name, with its `$`.
    pub(crate) rename: String,
    /// The repetition operator, `+` or `*`.
    pub(crate) repeat: char,
    /// The metavariable that holds a variant's other attributes, with its `$`, when the
    /// variant starts with `$(#[$doc])*`.
    pub(crate) doc: Option<String>,
    /// Whether a doc comment is written out in the repetition, on every variant alike.
    pub(crate) fixed_doc: bool,
}

/// An item that derives `Serialize`, `Deserialize`, `JsonSchema` or one of clap's traits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Item {
    /// Its name as written.
    pub(crate) name: String,
    /// Its generics.
    pub(crate) generics: Generics,
    /// Its body.
    pub(crate) data: Data,
    /// Its attributes.
    pub(crate) attrs: Vec<Attr>,
    /// Whether it derives `Serialize`.
    pub(crate) serialize: bool,
    /// Whether it derives `Deserialize`.
    pub(crate) deserialize: bool,
    /// Whether it derives `JsonSchema`.
    pub(crate) schema: bool,
    /// The derive of clap it has, if it has one.
    pub(crate) clap: Option<ClapDerive>,
    /// The offset of its first byte, attributes included.
    pub(crate) start: usize,
    /// The offset after its last byte.
    pub(crate) end: usize,
    /// The innermost inline module it is in: the token index of that module's opening
    /// brace, or none at the top of the file.
    pub(crate) module: Option<usize>,
}
