//! Actions: `<action>`, `<edit-parameter-action>` and `<edit-group-action>`.

use rfm_ir::NodeId;
use rfm_ir::workbook::action::{Action, ActionKind, ActionLink, ActionSource, FieldMapping};
use rfm_ir::workbook::reference::{SheetRef, unbracket};
use rfm_ir::workbook::{ActionCommand, Activation, FieldRef, kind};
use roxmltree::Node;

use super::codes;
use super::cx::{self, Cx};
use super::fields;

/// Reads one child of `<actions>` that is an action; returns `None` for other elements.
pub(crate) fn action<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
) -> Option<Action> {
    let tag = cx::local(node);
    if !matches!(
        tag,
        "action" | "edit-parameter-action" | "edit-group-action"
    ) {
        return None;
    }
    cx.take(node);
    let Some(name) = cx.string(node, "name") else {
        cx.missing(node, "name");
        return None;
    };
    let id = cx.unique(NodeId::root(kind::ACTION, &unbracket(&name)), node);
    let (activation, auto_clear) = match cx.child(node, "activation") {
        Some(activation) => (
            cx.vocab(
                activation,
                "type",
                Activation::from_xml,
                Activation::is_unknown,
            ),
            cx.bool(activation, "auto-clear"),
        ),
        None => (None, None),
    };
    let source = match cx.child(node, "source") {
        Some(source) => ActionSource {
            kind: cx.string(source, "type"),
            dashboard: cx.string(source, "dashboard").map(SheetRef),
            worksheet: cx.string(source, "worksheet").map(SheetRef),
            exclude_sheets: cx
                .children(source, "exclude-sheet")
                .into_iter()
                .filter_map(|sheet| cx.string(sheet, "name").map(SheetRef))
                .collect(),
            datasource: cx.string(source, "datasource"),
        },
        None => {
            cx.missing(node, "source");
            ActionSource::default()
        }
    };
    let link = cx.child(node, "link").map(|link| ActionLink {
        expression: cx.string(link, "expression").unwrap_or_default(),
        caption: cx.string(link, "caption"),
        delimiter: cx.string(link, "delimiter"),
        escape: cx.string(link, "escape"),
        include_null: cx.bool(link, "include-null"),
        multi_select: cx.bool(link, "multi-select"),
        url_escape: cx.bool(link, "url-escape"),
        target: cx.string(link, "target"),
    });
    let mut params = Vec::new();
    let mut command = None;
    let container = if tag == "action" {
        let command_node = cx.child(node, "command");
        if let Some(command_node) = command_node {
            command = Some((
                command_node,
                cx.string(command_node, "command").unwrap_or_default(),
            ));
        }
        command_node
    } else {
        cx.child(node, "params")
    };
    if let Some(container) = container {
        params = fields::key_values_named(cx, container, "param", "name", "value");
    }
    let param = |name: &str| {
        params
            .iter()
            .find(|pair| pair.key == name)
            .map(|pair| pair.value.clone())
    };
    let kind = match tag {
        "edit-parameter-action" => {
            let source_field = param("source-field");
            let target_parameter = param("target-parameter");
            let (clear_option, clear_value) = match cx.child(node, "clear-option") {
                Some(clear) => (cx.string(clear, "type"), cx.string(clear, "value")),
                None => (None, None),
            };
            ActionKind::Parameter {
                source_field: source_field.and_then(|value| fields::parse_field(cx, node, &value)),
                target_parameter: target_parameter
                    .and_then(|value| fields::parse_field(cx, node, &value)),
                aggregation: cx
                    .child(node, "agg-type")
                    .and_then(|aggregation| cx.string(aggregation, "type")),
                clear_option,
                clear_value,
            }
        }
        "edit-group-action" => ActionKind::Set {
            target_set: param("target-group")
                .and_then(|value| fields::parse_field(cx, node, &value)),
            behavior: cx
                .child(node, "add-or-remove-marks")
                .and_then(|behavior| cx.string(behavior, "value")),
            clear_option: param("selection-clear-set-option"),
        },
        _ => {
            let target = param("target").map(SheetRef);
            let special_fields = param("special-fields");
            let exclusions = || {
                param("exclude")
                    .map(|value| sheet_list(&value))
                    .unwrap_or_default()
                    .into_iter()
                    .map(SheetRef)
                    .collect()
            };
            match command {
                Some((command_node, command)) => match ActionCommand::from_xml(&command) {
                    ActionCommand::Filter => {
                        let mappings = match &link {
                            Some(link) if link.expression.starts_with("tsl:") => {
                                match tsl_mappings(&link.expression) {
                                    Ok(mappings) => mappings,
                                    Err(message) => {
                                        cx.warn(codes::LINK_SYNTAX, message, node);
                                        Vec::new()
                                    }
                                }
                            }
                            _ => Vec::new(),
                        };
                        ActionKind::Filter {
                            target,
                            exclude: exclusions(),
                            special_fields,
                            mappings,
                            link,
                        }
                    }
                    ActionCommand::Highlight => ActionKind::Highlight {
                        target,
                        exclude: exclusions(),
                        special_fields,
                        field_captions: param("field-captions")
                            .map(|value| {
                                value
                                    .split(',')
                                    .filter(|piece| !piece.is_empty())
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default(),
                        link,
                    },
                    ActionCommand::GotoSheet => ActionKind::Navigation { target },
                    ActionCommand::Unknown(_) => {
                        cx.warn(
                            codes::UNKNOWN_VALUE,
                            format!("action command {command:?} is not known"),
                            command_node,
                        );
                        ActionKind::Other { command }
                    }
                },
                None => match link {
                    Some(link) => ActionKind::Url { link },
                    None => {
                        cx.missing(node, "command");
                        ActionKind::Other {
                            command: String::new(),
                        }
                    }
                },
            }
        }
    };
    Some(Action {
        location: cx.location(node),
        id,
        name,
        caption: cx.string(node, "caption"),
        activation,
        auto_clear,
        source,
        params,
        kind,
    })
}

/// Parses the field mappings of a `tsl:` filter expression:
/// `tsl:<sheet>?<target field>~s0=<<source field>~na>&...`, where the sheet and target field
/// are percent-encoded.
pub(crate) fn tsl_mappings(expression: &str) -> Result<Vec<FieldMapping>, String> {
    let Some(rest) = expression.strip_prefix("tsl:") else {
        return Err(format!("{expression:?} is not a tsl: expression"));
    };
    let Some((_, query)) = rest.split_once('?') else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in split_outside_angles(query, b'&') {
        if item.is_empty() {
            continue;
        }
        let Some((key, value)) = item.split_once('=') else {
            return Err(format!("filter mapping {item:?} has no '='"));
        };
        let key = key.split_once('~').map_or(key, |(field, _)| field);
        let decoded =
            percent_decode(key).ok_or_else(|| format!("{key:?} is not percent-encoded UTF-8"))?;
        let target = FieldRef::parse(&decoded)
            .ok_or_else(|| format!("{decoded:?} is not a field reference"))?;
        let source = match value
            .strip_prefix('<')
            .and_then(|value| value.strip_suffix('>'))
        {
            Some(inner) => {
                let inner = inner.rsplit_once('~').map_or(inner, |(field, _)| field);
                Some(
                    FieldRef::parse(inner)
                        .ok_or_else(|| format!("{inner:?} is not a field reference"))?,
                )
            }
            None => None,
        };
        out.push(FieldMapping { target, source });
    }
    Ok(out)
}

/// The sheet names of a list parameter such as an action's `exclude`: names joined by `,`, with a
/// `,` or `\` inside a name escaped by `\`. A name keeps its leading and trailing spaces, which
/// are part of a sheet's name. An escape at the very end is kept as written.
fn sheet_list(value: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut name = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => name.push(chars.next().unwrap_or('\\')),
            ',' => names.push(std::mem::take(&mut name)),
            _ => name.push(c),
        }
    }
    names.push(name);
    names.retain(|name| !name.is_empty());
    names
}

fn split_outside_angles(text: &str, separator: u8) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            b'<' => depth += 1,
            b'>' => depth = depth.saturating_sub(1),
            _ if byte == separator && depth == 0 => {
                out.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    out
}

/// Decodes `%XX` escapes; `None` when an escape is malformed or the result is not UTF-8.
pub(crate) fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%' {
            let hex = text.get(index + 1..index + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(byte);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tsl_expressions_yield_mappings() {
        let mappings = tsl_mappings(
            "tsl:Sheet%201?%5BOrders%5D.%5BRegion%5D~s0=<[Orders].[none:Region:nk]~na>&%5BOrders%5D.%5BYear%5D~s0=2020",
        )
        .unwrap_or_default();
        assert_eq!(
            mappings,
            vec![
                FieldMapping {
                    target: FieldRef::new(Some("Orders"), "[Region]"),
                    source: Some(FieldRef::new(Some("Orders"), "[none:Region:nk]")),
                },
                FieldMapping {
                    target: FieldRef::new(Some("Orders"), "[Year]"),
                    source: None,
                },
            ]
        );
        assert!(tsl_mappings("tsl:Sheet?%5Bx").is_err());
        assert!(tsl_mappings("tsl:Sheet?%ZZ=1").is_err());
        assert_eq!(tsl_mappings("tsl:Sheet").ok(), Some(Vec::new()));
    }

    #[test]
    fn sheet_lists_keep_spaces_and_unescape_commas() {
        assert_eq!(
            sheet_list("Show hub ,Avg\\, Wait time, Open rate,Income\\\\expense,,Last\\"),
            vec![
                "Show hub ",
                "Avg, Wait time",
                " Open rate",
                "Income\\expense",
                "Last\\"
            ]
        );
        assert!(sheet_list("").is_empty());
    }

    #[test]
    fn percent_decoding_rejects_truncated_escapes() {
        assert_eq!(percent_decode("a%20b").as_deref(), Some("a b"));
        assert_eq!(percent_decode("a%2"), None);
        assert_eq!(percent_decode("%FF"), None);
    }
}
