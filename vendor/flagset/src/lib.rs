//! Sets of flags, with the names that `der` and `x509-cert` call them by.
#![no_std]
use core::{fmt, hash, marker::PhantomData, ops};

/// An enum whose values are bits of a number.
pub trait Flags: Copy + 'static {
    type Type: Copy
        + Default
        + Eq
        + Ord
        + fmt::Debug
        + hash::Hash
        + ops::BitAnd<Output = Self::Type>
        + ops::BitOr<Output = Self::Type>
        + ops::BitOrAssign
        + ops::Not<Output = Self::Type>;
    /// Every flag there is.
    const LIST: &'static [Self];
    fn bit(self) -> Self::Type;
    /// The empty set.
    fn none() -> FlagSet<Self> {
        FlagSet::default()
    }
}

/// The set has bits that no flag stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidBits;
impl fmt::Display for InvalidBits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid bits")
    }
}

pub struct FlagSet<F: Flags>(F::Type, PhantomData<F>);

impl<F: Flags> FlagSet<F> {
    fn of(bits: F::Type) -> Self {
        Self(bits, PhantomData)
    }
    fn all() -> F::Type {
        F::LIST.iter().fold(F::Type::default(), |all, f| all | f.bit())
    }
    pub fn new(bits: F::Type) -> Result<Self, InvalidBits> {
        if bits & !Self::all() == F::Type::default() { Ok(Self::of(bits)) } else { Err(InvalidBits) }
    }
    /// Leaves out the bits that no flag stands for.
    pub fn new_truncated(bits: F::Type) -> Self {
        Self::of(bits & Self::all())
    }
    pub fn full() -> Self {
        Self::of(Self::all())
    }
    pub fn bits(self) -> F::Type {
        self.0
    }
    pub fn is_empty(self) -> bool {
        self.0 == F::Type::default()
    }
    pub fn contains(self, other: impl Into<Self>) -> bool {
        let other = other.into().0;
        self.0 & other == other
    }
}
impl<F: Flags> Clone for FlagSet<F> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<F: Flags> Copy for FlagSet<F> {}
impl<F: Flags> Default for FlagSet<F> {
    fn default() -> Self {
        Self::of(F::Type::default())
    }
}
impl<F: Flags> PartialEq for FlagSet<F> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<F: Flags> Eq for FlagSet<F> {}
impl<F: Flags> PartialOrd for FlagSet<F> {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl<F: Flags> Ord for FlagSet<F> {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.0.cmp(&other.0)
    }
}
impl<F: Flags> hash::Hash for FlagSet<F> {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        self.0.hash(state)
    }
}
impl<F: Flags> fmt::Debug for FlagSet<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FlagSet({:?})", self.0)
    }
}
impl<F: Flags> From<F> for FlagSet<F> {
    fn from(flag: F) -> Self {
        Self::of(flag.bit())
    }
}
impl<F: Flags, R: Into<FlagSet<F>>> ops::BitOr<R> for FlagSet<F> {
    type Output = Self;
    fn bitor(self, other: R) -> Self {
        Self::of(self.0 | other.into().0)
    }
}
impl<F: Flags, R: Into<FlagSet<F>>> ops::BitOrAssign<R> for FlagSet<F> {
    fn bitor_assign(&mut self, other: R) {
        self.0 |= other.into().0
    }
}

/// Makes an enum of flags. Its values are written as bits.
#[macro_export]
macro_rules! flags {
    ($($(#[$about:meta])* $vis:vis enum $name:ident: $bits:ty { $($(#[$each:meta])* $flag:ident = $value:expr),+ $(,)? })+) => {$(
        $(#[$about])*
        #[repr($bits)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        $vis enum $name { $($(#[$each])* $flag = $value),+ }
        impl $crate::Flags for $name {
            type Type = $bits;
            const LIST: &'static [Self] = &[$($name::$flag),+];
            fn bit(self) -> $bits {
                self as $bits
            }
        }
        impl<R: Into<$crate::FlagSet<$name>>> ::core::ops::BitOr<R> for $name {
            type Output = $crate::FlagSet<$name>;
            fn bitor(self, other: R) -> Self::Output {
                $crate::FlagSet::from(self) | other
            }
        }
    )+};
}
