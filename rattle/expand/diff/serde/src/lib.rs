//! The same definitions twice: `real` with serde's derives, `mine` with the impls that
//! `swarmops-expand` writes in their place. The tests compare what the two do.
//! `real_schema` and `mine_schema` are such a pair for schemars' derive.

pub mod helpers {
    //! Functions the definitions name by a path from the crate root.

    use crate::real::Units as RealUnits;

    /// Whether a number is zero.
    pub fn is_zero(value: &u64) -> bool {
        *value == 0
    }

    /// A default.
    pub fn a_default_with_quite_a_long_name() -> usize {
        25
    }

    /// A default that works for both copies of the enum.
    pub fn default_units<T: From<RealUnits>>() -> T {
        T::from(RealUnits::Gamma)
    }
}

pub mod mine;
// The schema definitions leave some items without a doc comment, and one with an empty one,
// on purpose: each gets a different schema.
#[allow(missing_docs, clippy::empty_docs)]
pub mod mine_schema;
pub mod real;
#[allow(missing_docs, clippy::empty_docs)]
pub mod real_schema;

impl From<real::Units> for mine::Units {
    fn from(units: real::Units) -> Self {
        match units {
            real::Units::AlphaBeta => Self::AlphaBeta,
            real::Units::Gamma => Self::Gamma,
            real::Units::HTTPServer => Self::HTTPServer,
        }
    }
}
