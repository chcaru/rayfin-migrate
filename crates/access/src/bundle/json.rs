use rfm_bounded::budget::Budget;
use std::mem::size_of;

use super::{
    Column, Error, Field, Finding, Index, IndexField, Link, Parameter, Query, Relationship,
    RelationshipField, Table, v1,
};

const MAX_DEPTH: usize = 16;
pub(super) const MAX_ELEMENTS: u64 = 262_144;
const MAX_CONTAINERS: u64 = 13 + 5 * MAX_ELEMENTS;
const MAX_STRING_BYTES: usize = 6 * 1024 * 1024;
const ELEMENT_BYTES: u64 = 256;
const CAPACITY_MULTIPLE: u64 = 4;
pub(super) const MAX_MEMORY: u64 =
    CAPACITY_MULTIPLE * (v1::MAX_ORACLE_BYTES + ELEMENT_BYTES * MAX_ELEMENTS);
pub(super) const MAX_STEPS: u64 = 5 * v1::MAX_ORACLE_BYTES;

const _: () = {
    for_type::<Table>();
    for_type::<Link>();
    for_type::<Relationship>();
    for_type::<Query>();
    for_type::<String>();
    for_type::<Finding>();
    for_type::<Field>();
    for_type::<Index>();
    for_type::<IndexField>();
    for_type::<RelationshipField>();
    for_type::<Parameter>();
    for_type::<Column>();
};

const fn for_type<T>() {
    assert!(size_of::<T>() as u64 <= ELEMENT_BYTES);
}

#[derive(Clone, Copy)]
enum Frame {
    Object,
    Array { next: bool },
}

fn array_elements(bytes: &[u8]) -> Result<u64, Error> {
    let mut stack = [Frame::Object; MAX_DEPTH];
    let mut depth = 0_usize;
    let mut containers = 0;
    let mut elements = 0;
    let mut string = None;
    let mut escaped = false;
    for &byte in bytes {
        if let Some(size) = string.as_mut() {
            if byte == b'"' && !escaped {
                string = None;
            } else {
                *size += 1;
                if *size > MAX_STRING_BYTES {
                    return Err(Error::OracleLimit("JSON string bytes"));
                }
            }
            escaped = !escaped && byte == b'\\';
            continue;
        }
        if byte.is_ascii_whitespace() {
            continue;
        }
        if let Some(Frame::Array { next }) = stack.get_mut(..depth).and_then(<[_]>::last_mut) {
            match byte {
                b',' => *next = true,
                b']' => {}
                _ if *next => {
                    elements += 1;
                    if elements > MAX_ELEMENTS {
                        return Err(Error::OracleLimit("JSON array elements"));
                    }
                    *next = false;
                }
                _ => {}
            }
        }
        match byte {
            b'"' => string = Some(0),
            b'[' | b'{' => {
                containers += 1;
                if containers > MAX_CONTAINERS {
                    return Err(Error::OracleLimit("JSON containers"));
                }
                let frame = stack
                    .get_mut(depth)
                    .ok_or(Error::OracleLimit("JSON depth"))?;
                *frame = if byte == b'[' {
                    Frame::Array { next: true }
                } else {
                    Frame::Object
                };
                depth += 1;
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(elements)
}

pub(super) fn preflight(bytes: &[u8], budget: &Budget) -> Result<(), Error> {
    let size = bytes.len() as u64;
    budget.step(size)?;
    let elements = array_elements(bytes)?;
    // Include Vec growth, the input, owned strings and parser scratch before deserializing.
    budget.charge(CAPACITY_MULTIPLE * (size + elements * ELEMENT_BYTES))?;
    budget.step(4 * size)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brackets_inside_escaped_strings_do_not_count() {
        assert_eq!(
            array_elements(br#"{"x": ["[,]\u0000\"\"", {}, []]}"#).unwrap(),
            3
        );
    }

    #[test]
    fn manifest_depth_and_string_bytes_are_bounded() {
        let at_depth = "[".repeat(MAX_DEPTH) + &"]".repeat(MAX_DEPTH);
        assert!(array_elements(at_depth.as_bytes()).is_ok());
        assert!(matches!(
            array_elements(format!("[{at_depth}]").as_bytes()),
            Err(Error::OracleLimit("JSON depth"))
        ));

        let mut token = "\"".to_owned() + &"x".repeat(MAX_STRING_BYTES);
        token.push('"');
        assert!(array_elements(token.as_bytes()).is_ok());
        token.insert(token.len() - 1, 'x');
        assert!(matches!(
            array_elements(token.as_bytes()),
            Err(Error::OracleLimit("JSON string bytes"))
        ));
    }

    #[test]
    fn manifest_arrays_and_container_counts_are_independent() {
        let mut list = "[".to_owned() + &"0,".repeat(MAX_ELEMENTS as usize - 1) + "[]]";
        assert_eq!(array_elements(list.as_bytes()).unwrap(), MAX_ELEMENTS);
        list.insert_str(list.len() - 1, ",0");
        assert!(matches!(
            array_elements(list.as_bytes()),
            Err(Error::OracleLimit("JSON array elements"))
        ));

        let mut objects = b"{}".repeat(MAX_CONTAINERS as usize);
        assert!(array_elements(&objects).is_ok());
        objects.extend_from_slice(b"{}");
        assert!(matches!(
            array_elements(&objects),
            Err(Error::OracleLimit("JSON containers"))
        ));
    }

    #[test]
    fn preflight_reserves_owned_storage_before_serde() {
        let manifest = b"[{}]";
        let budget = Budget::new(MAX_MEMORY, MAX_STEPS);
        preflight(manifest, &budget).unwrap();
        let used = budget.used();
        assert!(preflight(manifest, &Budget::new(used.bytes, used.steps)).is_ok());
        assert!(matches!(
            preflight(manifest, &Budget::new(used.bytes - 1, used.steps)),
            Err(Error::Budget(_))
        ));
    }
}
