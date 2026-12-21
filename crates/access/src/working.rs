//! Parser storage. The output model uses only the budgeted equivalents.

#![allow(clippy::disallowed_types, reason = "unserialized working storage")]

pub(crate) type String = std::string::String;
pub(crate) type Box<T> = std::boxed::Box<T>;
pub(crate) type Vec<T> = std::vec::Vec<T>;
pub(crate) type BTreeMap<K, V> = std::collections::BTreeMap<K, V>;
pub(crate) type BTreeSet<T> = std::collections::BTreeSet<T>;
pub(crate) type HashMap<K, V> = std::collections::HashMap<K, V>;
