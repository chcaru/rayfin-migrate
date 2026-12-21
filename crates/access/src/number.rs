use std::str::FromStr;

mod sealed {
    /// Private supertrait restricting `Integer` to the types listed here.
    pub trait Sealed {}

    impl Sealed for i16 {}
    impl Sealed for i32 {}
    impl Sealed for i64 {}
    impl Sealed for i128 {}
    impl Sealed for u8 {}
    impl Sealed for u16 {}
    impl Sealed for u32 {}
    impl Sealed for u64 {}
    impl Sealed for usize {}
}

/// The integer field types that the reader can parse from document text.
pub(crate) trait Integer: FromStr + sealed::Sealed {}

impl Integer for i16 {}
impl Integer for i32 {}
impl Integer for i64 {}
impl Integer for i128 {}
impl Integer for u8 {}
impl Integer for u16 {}
impl Integer for u32 {}
impl Integer for u64 {}
impl Integer for usize {}

/// Parses a document number without constructing any shared text types.
#[expect(clippy::disallowed_methods, reason = "sealed integer parsing")]
pub(crate) fn parse_integer<T: Integer>(value: &str) -> Option<T> {
    value.parse().ok()
}

/// Converts a source line or column to the shared diagnostic coordinate type.
#[expect(clippy::disallowed_methods, reason = "saturating u32 coordinates")]
pub(crate) fn saturating_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}
