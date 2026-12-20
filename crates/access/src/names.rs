use crate::working::String;
use rfm_bounded::budget::{Budget, Spent};

// Access allows 64 characters in object or field names and 255 in control names.
// Four times the larger, rounded up.
pub(crate) const MAX_NAME_SCALARS: usize = 1_024;

pub(crate) fn too_long(budget: &Budget, name: &str) -> Result<bool, Spent> {
    if name.len() <= MAX_NAME_SCALARS {
        return Ok(false);
    }
    budget.work(name.len())?;
    Ok(name.chars().nth(MAX_NAME_SCALARS).is_some())
}

pub(crate) fn decoded_too_long(budget: &Budget, name: &str) -> Result<bool, Spent> {
    if name.len() <= MAX_NAME_SCALARS {
        return Ok(false);
    }
    budget.work(name.len())?;
    if name.contains("_x") {
        too_long(budget, &decode_name(budget, name)?)
    } else {
        too_long(budget, name)
    }
}

/// Decodes the `_xHHHH_` spelling of a name in a schema or rows part, without decoding it twice.
pub(crate) fn decode_name(budget: &Budget, name: &str) -> Result<String, Spent> {
    budget.work(name.len())?;
    let mut out = String::new();
    let mut rest = name;
    while let Some((prefix, suffix)) = rest.split_once("_x") {
        budget.step(1)?;
        out.push_str(prefix);
        if let Some((unit, tail)) = escape(suffix) {
            if let Some(c) = char::from_u32(u32::from(unit)) {
                out.push(c);
                rest = tail;
                continue;
            }
            if let Some((low, end)) = tail.strip_prefix("_x").and_then(escape)
                && (0xd800..=0xdbff).contains(&unit)
                && (0xdc00..=0xdfff).contains(&low)
                && let Some(Ok(c)) = char::decode_utf16([unit, low]).next()
            {
                out.push(c);
                rest = end;
                continue;
            }
        }
        out.push_str("_x");
        rest = suffix;
    }
    out.push_str(rest);
    Ok(out)
}

fn escape(name: &str) -> Option<(u16, &str)> {
    let (raw, tail) = name.split_at_checked(4)?;
    if !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((u16::from_str_radix(raw, 16).ok()?, tail.strip_prefix('_')?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_xml_names_once() {
        let budget = Budget::new(u64::MAX, u64::MAX);
        let decode = |name| decode_name(&budget, name).unwrap();
        assert_eq!(decode("Order_x0020_Details"), "Order Details");
        assert_eq!(decode("Tbl_x005F_x0020_Odd"), "Tbl_x0020_Odd");
        assert_eq!(decode("Ü_x0025__x002f__x003F_"), "Ü%/?");
        assert_eq!(decode("_xD83D__xDCE6_"), "📦");
        assert_eq!(decode("_x+123__x00à_"), "_x+123__x00à_");
    }
}
