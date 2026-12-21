use std::io::{Read, Seek};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rfm_bounded::archive::{Archive, EntryError};
use rfm_bounded::budget::{Kept, KeptList, Spent};
use rfm_ir::Severity;
use roxmltree::Node;
use sha2::{Digest as _, Sha256};

use crate::diagnose::{Reports, try_report};
use crate::inventory::{Design, DesignProperty, Resource, ResourceMediaType};
use crate::working::{BTreeMap, String};
use crate::{Error, Limits, Part, PartKind, codes, document_path, names, number, xml};

const TEMPLATE_RELS: &str = "template/_rels/template.xml.rels";
const SHARED_IMAGE: &str = "http://schemas.microsoft.com/office/2007/relationships/shared-image";
const RESOURCE_DIR: &str = "template/database/resources/";

pub(crate) fn is_relationship_part(part: &Part) -> bool {
    part.name.as_str() == TEMPLATE_RELS
}

pub(crate) fn case_key(name: &str) -> String {
    name.chars()
        .map(|c| {
            unicode_case_mapping::case_folded(c)
                .and_then(|folded| char::from_u32(folded.get()))
                .unwrap_or(c)
        })
        .collect()
}

pub(crate) fn find<'a>(resources: &'a [Resource], key: &str) -> Option<&'a Resource> {
    let index = resources
        .binary_search_by(|resource| resource.case_key.as_str().cmp(key))
        .ok()?;
    resources.get(index)
}

struct Link<'p, 'doc, 'input> {
    relation: Node<'doc, 'input>,
    target: Option<(&'p Part, usize)>,
    name: Kept,
}

struct Image {
    media_type: ResourceMediaType,
    size: u64,
    sha256: Kept,
    base64: Kept,
}

pub(crate) struct Reader<'a, 'b, 'p, R> {
    pub(crate) archive: &'a mut Archive<R>,
    pub(crate) parts: &'p [Part],
    pub(crate) indices: &'p [usize],
    pub(crate) limits: Limits,
    pub(crate) diagnostics: &'a mut Reports<'b>,
}

impl<'p, R: Read + Seek> Reader<'_, '_, 'p, R> {
    pub(crate) fn read(
        &mut self,
        part: &Part,
        root: Node<'_, '_>,
        positions: &xml::Positions<'_, '_>,
        resources: &mut KeptList<Resource>,
    ) -> Result<(), Error> {
        if !xml::is(root, Some(xml::PACKAGE_REL), "Relationships") {
            return Ok(());
        }
        let budget = self.diagnostics.budget();
        let mut links: BTreeMap<Kept, Option<Link<'_, '_, '_>>> = BTreeMap::new();
        for relation in
            xml::named_children(budget, Some(root), Some(xml::PACKAGE_REL), "Relationship")
        {
            let relation = relation?;
            if xml::attr(budget, relation, "Type")? != Some(SHARED_IMAGE) {
                continue;
            }
            let Some(name) = self.name(relation)? else {
                self.refuse(
                    part,
                    relation,
                    positions,
                    "A shared picture has no readable name sidecar.",
                )?;
                continue;
            };
            let target = self.target(relation)?;
            if target.is_none() {
                self.refuse(
                    part,
                    relation,
                    positions,
                    "A shared picture has no target resource part.",
                )?;
            }
            let key = case_key(&name);
            budget.ordered_probe(links.len(), key.len())?;
            if let Some(link) = links.get_mut(key.as_str()) {
                *link = None;
                self.refuse(
                    part,
                    relation,
                    positions,
                    "More than one shared picture has the same name.",
                )?;
                continue;
            }
            budget.ordered_probe(links.len(), key.len())?;
            budget.record::<(Kept, Option<Link<'_, '_, '_>>)>()?;
            links.insert(
                budget.keep(&key)?,
                Some(Link {
                    relation,
                    target,
                    name,
                }),
            );
        }
        let mut images = BTreeMap::new();
        for entry in budget.visits(links) {
            let (key, Some(link)) = entry? else {
                continue;
            };
            let Some((file, index)) = link.target else {
                continue;
            };
            let path = file.name.as_str();
            budget.ordered_probe(images.len(), path.len())?;
            if !images.contains_key(path) {
                budget.ordered_probe(images.len(), path.len())?;
                budget.record::<(&str, Option<Image>)>()?;
                images.insert(path, self.image(file, index)?);
            }
            budget.ordered_probe(images.len(), path.len())?;
            let Some(Some(image)) = images.get(path) else {
                self.refuse(
                    part,
                    link.relation,
                    positions,
                    "A shared picture's target could not be read.",
                )?;
                continue;
            };
            budget.charge_text(path.len())?;
            budget.push(
                resources,
                Resource {
                    name: link.name,
                    part: file.name.clone(),
                    media_type: image.media_type,
                    size: image.size,
                    sha256: image.sha256.clone(),
                    base64: image.base64.clone(),
                    case_key: key,
                },
            )?;
        }
        Ok(())
    }

    fn name(&mut self, relation: Node<'_, '_>) -> Result<Option<Kept>, Error> {
        let budget = self.diagnostics.budget();
        let Some(id) = xml::attr(budget, relation, "Id")? else {
            return Ok(None);
        };
        budget.work(id.len())?;
        if id.is_empty() || id.contains(['/', '\\']) || names::too_long(budget, id)? {
            return Ok(None);
        }
        let sidecar = format!("{RESOURCE_DIR}{id}-name.txt");
        let Some((file, index)) = self.file(&sidecar)? else {
            return Ok(None);
        };
        let text = part_result(
            self.archive
                .read_text(index, self.limits.part_bytes(file.kind)),
        )?;
        let Some(text) = text else {
            return Ok(None);
        };
        let text = text.as_str();
        if text.is_empty() || names::too_long(budget, text)? {
            return Ok(None);
        }
        Ok(Some(budget.keep(text)?))
    }

    fn target(&self, relation: Node<'_, '_>) -> Result<Option<(&'p Part, usize)>, Spent> {
        let budget = self.diagnostics.budget();
        if !matches!(
            xml::attr(budget, relation, "TargetMode")?,
            None | Some("Internal")
        ) {
            return Ok(None);
        }
        let Some(target) = xml::attr(budget, relation, "Target")? else {
            return Ok(None);
        };
        if !target.starts_with("database/resources/") || document_path(budget, target)?.is_none() {
            return Ok(None);
        }
        self.file(&format!("template/{target}"))
    }

    fn file(&self, path: &str) -> Result<Option<(&'p Part, usize)>, Spent> {
        let budget = self.diagnostics.budget();
        budget.ordered_probe(self.parts.len(), path.len())?;
        let found = self
            .parts
            .binary_search_by(|part| part.name.as_str().cmp(path))
            .ok();
        Ok(found
            .map(|i| (&self.parts[i], self.indices[i]))
            .filter(|(file, _)| file.kind == PartKind::Resource))
    }

    fn image(&mut self, file: &Part, index: usize) -> Result<Option<Image>, Error> {
        let Some(bytes) = part_result(
            self.archive
                .read_bytes(index, self.limits.part_bytes(file.kind)),
        )?
        else {
            return Ok(None);
        };
        let bytes = bytes.as_slice();
        let budget = self.diagnostics.budget();
        budget.work(bytes.len())?;
        Ok(Some(Image {
            media_type: media_type(bytes),
            size: bytes.len() as u64,
            sha256: budget.keep_with(64, || hex(&Sha256::digest(bytes)).into())?,
            base64: budget.keep_with(bytes.len().div_ceil(3) * 4, || {
                STANDARD.encode(bytes).into()
            })?,
        }))
    }

    fn refuse(
        &mut self,
        part: &Part,
        relation: Node<'_, '_>,
        positions: &xml::Positions<'_, '_>,
        message: &'static str,
    ) -> Result<(), Spent> {
        let budget = self.diagnostics.budget();
        try_report(
            self.diagnostics,
            &part.name,
            codes::SHARED_PICTURE,
            Severity::Warning,
            || Ok((Some(positions.element(budget, relation)?), None, message)),
        )
    }
}

fn part_result<T>(result: Result<T, EntryError>) -> Result<Option<T>, Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(EntryError::TotalLimit) => Err(Error::TotalContentLimit),
        Err(_) => Ok(None),
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 0x0F)]));
    }
    out
}

fn media_type(bytes: &[u8]) -> ResourceMediaType {
    use ResourceMediaType::{Bmp, Gif, Jpeg, Png, Unrecognised};
    match bytes {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Png,
        [0xff, 0xd8, 0xff, ..] => Jpeg,
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Gif,
        [b'B', b'M', ..] => Bmp,
        _ => Unrecognised,
    }
}

pub(crate) fn check_design(
    part: &Part,
    design: &Design,
    resources: &[Resource],
    diagnostics: &mut Reports<'_>,
) -> Result<(), Spent> {
    let budget = diagnostics.budget();
    for properties in budget.visits(
        std::iter::once(&design.properties)
            .chain(design.controls.iter().map(|item| &item.properties)),
    ) {
        let mut name = None;
        let mut shared = false;
        for property in budget.visits(properties?) {
            let DesignProperty {
                name: property,
                text,
            } = property?;
            match property.as_str() {
                "Picture" => name = Some(text.as_str()),
                "PictureType" => {
                    budget.work(text.len())?;
                    shared = number::parse_integer::<i64>(text) == Some(2);
                }
                _ => {}
            }
        }
        if let Some(name) = name.filter(|name| shared && !name.is_empty()) {
            let resolved = if names::too_long(budget, name)? {
                false
            } else {
                budget.work(name.len())?;
                let key = case_key(name);
                budget.ordered_probe(resources.len(), key.len())?;
                find(resources, &key).is_some()
            };
            if !resolved {
                crate::diagnose::report(
                    diagnostics,
                    &part.name,
                    codes::SHARED_PICTURE,
                    Severity::Warning,
                    || {
                        (
                            None,
                            None,
                            "A shared picture named by this design does not resolve to a resource part.",
                        )
                    },
                )?;
            }
        }
    }
    Ok(())
}
