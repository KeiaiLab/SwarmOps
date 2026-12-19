//! Names as a document writes them.

/// The name of an element or an attribute, with its prefix if it has one, as the document
/// writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct QName<'a>(pub &'a str);

impl<'a> QName<'a> {
    /// The name's text.
    pub const fn into_inner(self) -> &'a str {
        self.0
    }
}

impl AsRef<str> for QName<'_> {
    fn as_ref(&self) -> &str {
        self.0
    }
}
