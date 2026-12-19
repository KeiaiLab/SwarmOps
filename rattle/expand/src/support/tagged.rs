//! Reads an internally tagged enum.
//!
//! A piece of the generated `__serde_support` module; the expander leaves this header out.
//! This file follows serde's own helpers (MIT OR Apache-2.0); see `NOTICE.md`.

/// Reads an internally tagged enum: the variant its tag names, and everything
/// else kept.
pub(super) fn tagged<'de, D>(
    deserializer: D,
    tag: Name,
    variants: &'static [Name],
    expecting: Name,
) -> Result<(usize, Content<'de>), D::Error>
where
    D: de::Deserializer<'de>,
{
    deserializer.deserialize_any(TaggedVisitor {
        tag,
        variants,
        expecting,
    })
}

/// Splits the input of an internally tagged enum into its tag and the rest.
struct TaggedVisitor {
    tag: Name,
    variants: &'static [Name],
    expecting: Name,
}

#[automatically_derived]
impl<'de> de::Visitor<'de> for TaggedVisitor {
    type Value = (usize, Content<'de>);

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.expecting)
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: de::SeqAccess<'de>,
    {
        let Some(variant) = seq.next_element_seed(VariantKey(self.variants))? else {
            return Err(de::Error::missing_field(self.tag));
        };
        let rest = de::value::SeqAccessDeserializer::new(seq);
        Ok((variant, de::Deserialize::deserialize(rest)?))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: de::MapAccess<'de>,
    {
        let mut variant = None;
        let mut entries = Vec::new();
        while let Some(key) = map.next_key::<Content<'de>>()? {
            if key.as_str() == Some(self.tag) {
                if variant.is_some() {
                    return Err(de::Error::duplicate_field(self.tag));
                }
                variant = Some(map.next_value_seed(VariantKey(self.variants))?);
            } else {
                entries.push((key, map.next_value()?));
            }
        }
        match variant {
            Some(variant) => Ok((variant, Content::Map(entries))),
            None => Err(de::Error::missing_field(self.tag)),
        }
    }
}

/// Reads what an internally tagged enum holds beside the tag of a unit variant, and
/// returns that variant.
pub(super) fn tagged_unit<T, E>(
    content: &Content<'_>,
    expecting: &str,
    variant: T,
) -> Result<T, E>
where
    E: de::Error,
{
    let deserializer = Reader::new(content, true);
    de::Deserializer::deserialize_any(deserializer, UnitVisitor(expecting))?;
    Ok(variant)
}

/// Accepts what may stand beside the tag of a unit variant: nothing that is read.
struct UnitVisitor<'a>(&'a str);

#[automatically_derived]
impl<'de> de::Visitor<'de> for UnitVisitor<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, _: A) -> Result<(), A::Error> {
        Ok(())
    }

    fn visit_map<A>(self, mut map: A) -> Result<(), A::Error>
    where
        A: de::MapAccess<'de>,
    {
        while map
            .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
            .is_some()
        {}
        Ok(())
    }
}

/// Reads what an internally tagged enum holds beside the tag of a struct variant.
pub(super) fn tagged_struct<'de, V, E>(
    content: &Content<'de>,
    visitor: V,
) -> Result<V::Value, E>
where
    V: de::Visitor<'de>,
    E: de::Error,
{
    let deserializer = Reader::new(content, true);
    de::Deserializer::deserialize_any(deserializer, visitor)
}
