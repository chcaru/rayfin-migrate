//! Charged-output and source checks for bounded readers.

use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

use serde::ser::{
    Impossible, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct,
};
use serde::{Serialize, Serializer};

/// Checks that the values serialized from `value` carry the required retention tags and
/// returns the structural paths seen. Each `skipped` pair names a parent path and a field
/// to skip. The root path is `$`.
///
/// # Panics
///
/// Panics with `label` and the serializer's error if the check fails.
#[must_use]
pub fn assert_charged(
    label: &str,
    value: &(impl Serialize + ?Sized),
    skipped: &[(&str, &str)],
) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    value
        .serialize(Walk {
            path: "$".to_owned(),
            seen: &mut seen,
            mark: Mark::None,
            skipped,
        })
        .unwrap_or_else(|error| panic!("{label}: {error}"));
    seen
}

/// Visits Rust source files in path order, omitting `target` directories with a `CACHEDIR.TAG` file.
///
/// # Panics
///
/// Panics if a directory or source file cannot be read.
pub fn visit_sources(dir: &Path, mut visit: impl FnMut(&Path, &str)) {
    fn walk(dir: &Path, visit: &mut impl FnMut(&Path, &str)) {
        if dir.file_name().is_some_and(|name| name == "target")
            && dir.join("CACHEDIR.TAG").is_file()
        {
            return;
        }
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        entries.sort_by_cached_key(std::fs::DirEntry::path);
        for entry in entries {
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(&path, visit);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                visit(&path, &std::fs::read_to_string(&path).unwrap());
            }
        }
    }
    walk(dir, &mut visit);
}

#[derive(Debug)]
struct Uncharged(String);

impl fmt::Display for Uncharged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Uncharged {}

impl serde::ser::Error for Uncharged {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self("serializer reported an error".to_owned())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    None,
    Text,
    List,
    Map,
}

struct Walk<'a> {
    path: String,
    seen: &'a mut BTreeSet<String>,
    mark: Mark,
    skipped: &'a [(&'a str, &'a str)],
}

impl Walk<'_> {
    fn child(&mut self, suffix: &str, value: &(impl Serialize + ?Sized)) -> Result<(), Uncharged> {
        value.serialize(Walk {
            path: format!("{}{suffix}", self.path),
            seen: self.seen,
            mark: Mark::None,
            skipped: self.skipped,
        })
    }

    fn check(&self, required: Mark) -> Result<(), Uncharged> {
        if self.mark == required {
            Ok(())
        } else {
            Err(Uncharged(format!(
                "missing or misplaced retention tag at {}",
                self.path
            )))
        }
    }

    fn checked(self, required: Mark) -> Result<Self, Uncharged> {
        self.check(required)?;
        self.seen.insert(self.path.clone());
        Ok(self)
    }

    fn field(
        &mut self,
        key: &'static str,
        value: &(impl Serialize + ?Sized),
    ) -> Result<(), Uncharged> {
        if self.skipped.contains(&(self.path.as_str(), key)) {
            Ok(())
        } else {
            self.child(&format!(".{key}"), value)
        }
    }
}

macro_rules! scalars {
    ($($method:ident($ty:ty)),* $(,)?) => {
        $(
            fn $method(self, _: $ty) -> Result<(), Uncharged> {
                self.checked(Mark::None).map(|_| ())
            }
        )*
    };
}

impl Serializer for Walk<'_> {
    type Ok = ();
    type Error = Uncharged;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Impossible<(), Uncharged>;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    scalars! {
        serialize_bool(bool), serialize_i8(i8), serialize_i16(i16), serialize_i32(i32),
        serialize_i64(i64), serialize_i128(i128), serialize_u8(u8), serialize_u16(u16),
        serialize_u32(u32), serialize_u64(u64), serialize_u128(u128), serialize_f32(f32),
        serialize_f64(f64)
    }

    fn serialize_char(self, _: char) -> Result<(), Uncharged> {
        self.checked(Mark::Text).map(|_| ())
    }
    fn serialize_str(self, _: &str) -> Result<(), Uncharged> {
        self.checked(Mark::Text).map(|_| ())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<(), Uncharged> {
        self.checked(Mark::Text).map(|_| ())
    }
    fn serialize_none(self) -> Result<(), Uncharged> {
        self.check(Mark::None)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), Uncharged> {
        self.check(Mark::None)?;
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), Uncharged> {
        self.checked(Mark::None).map(|_| ())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Uncharged> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<(), Uncharged> {
        self.serialize_unit()
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        mut self,
        name: &'static str,
        value: &T,
    ) -> Result<(), Uncharged> {
        self.check(Mark::None)?;
        self.mark = match name {
            "$bounded::Kept" => Mark::Text,
            "$bounded::KeptList" => Mark::List,
            "$bounded::KeptMap" => Mark::Map,
            _ => Mark::None,
        };
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        mut self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Uncharged> {
        self.check(Mark::None)?;
        self.child(&format!(".{variant}"), value)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self, Uncharged> {
        let mut walk = self.checked(Mark::List)?;
        walk.mark = Mark::None;
        Ok(walk)
    }
    fn serialize_tuple(self, len: usize) -> Result<Self, Uncharged> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(self, _: &'static str, len: usize) -> Result<Self, Uncharged> {
        self.serialize_tuple(len)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Uncharged> {
        Err(Uncharged(format!(
            "uncharged tuple variant at {}",
            self.path
        )))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self, Uncharged> {
        let mut walk = self.checked(Mark::Map)?;
        walk.mark = Mark::None;
        Ok(walk)
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self, Uncharged> {
        self.checked(Mark::None)
    }
    fn serialize_struct_variant(
        mut self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self, Uncharged> {
        use std::fmt::Write as _;
        write!(self.path, ".{variant}").unwrap();
        self.serialize_struct(variant, len)
    }
}

macro_rules! sequences {
    ($($trait:ident::$method:ident),* $(,)?) => {
        $(
            impl $trait for Walk<'_> {
                type Ok = ();
                type Error = Uncharged;

                fn $method<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Uncharged> {
                    self.child("[]", value)
                }
                fn end(self) -> Result<(), Uncharged> { Ok(()) }
            }
        )*
    };
}

sequences! {
    SerializeSeq::serialize_element, SerializeTuple::serialize_element,
    SerializeTupleStruct::serialize_field,
}

impl SerializeMap for Walk<'_> {
    type Ok = ();
    type Error = Uncharged;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Uncharged> {
        self.child("{key}", key)
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Uncharged> {
        self.child("{value}", value)
    }
    fn end(self) -> Result<(), Uncharged> {
        Ok(())
    }
}

macro_rules! structs {
    ($($trait:ident),* $(,)?) => {
        $(
            impl $trait for Walk<'_> {
                type Ok = ();
                type Error = Uncharged;

                fn serialize_field<T: Serialize + ?Sized>(
                    &mut self, key: &'static str, value: &T,
                ) -> Result<(), Uncharged> {
                    self.field(key, value)
                }
                fn end(self) -> Result<(), Uncharged> { Ok(()) }
            }
        )*
    };
}

structs!(SerializeStruct, SerializeStructVariant);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_gate_rejects_unmarked_values_at_their_field() {
        #[derive(Serialize)]
        struct Unmarked {
            scalar: &'static str,
            list: [u8; 2],
        }

        let mut seen = BTreeSet::new();
        let mut walk = Walk {
            path: "$".to_owned(),
            seen: &mut seen,
            mark: Mark::None,
            skipped: &[],
        };
        let unmarked = Unmarked {
            scalar: "private test text",
            list: [0, 1],
        };
        for (field, failure) in [
            ("scalar", walk.field("scalar", &unmarked.scalar)),
            ("list", walk.field("list", &unmarked.list)),
        ] {
            assert_eq!(
                failure.unwrap_err().to_string(),
                format!("missing or misplaced retention tag at $.{field}")
            );
        }
    }
}
