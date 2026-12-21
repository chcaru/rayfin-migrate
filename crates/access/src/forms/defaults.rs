use rfm_bounded::budget::Budget;
use rfm_ir::data_app::{FormView, TwipsRect};
use rfm_ir::{Diagnostics, Severity};

use super::Site;
use crate::inventory::{Control, DesignProperty};
use crate::number::{Integer, parse_integer};
use crate::{codes, working::String};

#[derive(Clone, Copy)]
pub(super) struct Properties<'a> {
    budget: &'a Budget,
    own: &'a [DesignProperty],
    inherited: &'a [DesignProperty],
}

impl<'a> Properties<'a> {
    pub(super) const fn new(budget: &'a Budget, own: &'a [DesignProperty]) -> Self {
        Self {
            budget,
            own,
            inherited: &[],
        }
    }

    pub(super) const fn inheriting(mut self, defaults: &'a [DesignProperty]) -> Self {
        self.inherited = defaults;
        self
    }

    pub(super) fn get(self, name: &str) -> Option<&'a str> {
        for property in self.own.iter().rev().chain(self.inherited.iter().rev()) {
            self.budget.step(1).ok()?;
            if property.name.as_str().eq_ignore_ascii_case(name) {
                let text = property.text.as_str();
                self.budget.work(text.len()).ok()?;
                return Some(text);
            }
        }
        None
    }

    pub(super) fn text(self, name: &str) -> Option<String> {
        self.get(name)
            .filter(|value| !value.is_empty())
            .and_then(|value| self.budget.own(value).ok())
    }

    pub(super) fn number<T: Integer>(self, name: &str) -> Option<T> {
        parse_integer(self.get(name)?.trim())
    }

    pub(super) fn flag(self, name: &str, base: bool) -> Option<bool> {
        let value = self.get(name)?;
        if value.eq_ignore_ascii_case("NotDefault") {
            return Some(!base);
        }
        match value {
            "Yes" | "True" => Some(true),
            "No" | "False" => Some(false),
            _ => parse_integer::<i64>(value).map(|number| number != 0),
        }
    }
}

pub(super) struct Defaults<'a> {
    pub(super) site: &'a Site<'a>,
    pub(super) diagnostics: &'a mut Diagnostics,
}

impl Defaults<'_> {
    fn used(&mut self, name: &str, value: impl std::fmt::Display) {
        self.site.report(
            self.diagnostics,
            codes::BASE_DEFAULT_USED,
            Severity::Info,
            format!("{name} uses the base default {value}."),
        );
    }

    pub(super) fn flag(&mut self, properties: Properties<'_>, name: &'static str) -> bool {
        let base = match name {
            "AllowEdits" | "AllowAdditions" | "AllowDeletions" | "NavigationButtons"
            | "RecordSelectors" | "Visible" | "Enabled" | "TabStop" => true,
            "PopUp" | "Modal" | "DataEntry" | "Locked" => false,
            #[allow(clippy::unreachable, reason = "callers pass a measured base flag")]
            _ => unreachable!("not a measured base flag"),
        };
        properties.flag(name, base).unwrap_or_else(|| {
            self.used(name, if base { "Yes" } else { "No" });
            base
        })
    }

    pub(super) fn view(&mut self, properties: Properties<'_>) -> Option<FormView> {
        match properties.number("DefaultView") {
            Some(0) => Some(FormView::Single),
            Some(1) => Some(FormView::Continuous),
            Some(2) => Some(FormView::Datasheet),
            None if properties.get("DefaultView").is_none() => {
                self.used("DefaultView", "Continuous");
                Some(FormView::Continuous)
            }
            _ => None,
        }
    }

    pub(super) fn number(&mut self, properties: Properties<'_>, name: &str, base: u16) -> u16 {
        properties.number(name).unwrap_or_else(|| {
            self.used(name, base);
            base
        })
    }

    pub(super) fn decimals(&mut self, own: Properties<'_>, field: Properties<'_>) -> Option<u8> {
        match own
            .get("DecimalPlaces")
            .or_else(|| field.get("DecimalPlaces"))
        {
            Some("Auto" | "255") => None,
            Some(value) => parse_integer(value).or_else(|| {
                self.used("DecimalPlaces", "Auto");
                None
            }),
            None => {
                self.used("DecimalPlaces", "Auto");
                None
            }
        }
    }

    pub(super) fn list(
        &mut self,
        properties: Properties<'_>,
        widths: &[i64],
    ) -> Option<(u8, u8, bool)> {
        let columns = properties.number("ColumnCount").unwrap_or_else(|| {
            self.used("ColumnCount", 1);
            1
        });
        let bound = if let Some(value) = properties.get("BoundColumn") {
            // SaveAsText stores a zero-based column, with -1 selecting the list index.
            #[expect(clippy::disallowed_methods, reason = "checked list column number")]
            let bound = u8::try_from(parse_integer::<i32>(value.trim())?.checked_add(1)?).ok()?;
            bound
        } else {
            self.used("BoundColumn", 1);
            1
        };
        let first_visible = (0..columns).find(|index| widths.get(usize::from(*index)) != Some(&0));
        let limit = properties.flag("LimitToList", false).unwrap_or_else(|| {
            let base = bound == 0 || first_visible.is_some_and(|index| index + 1 != bound);
            self.used("LimitToList", if base { "Yes" } else { "No" });
            base
        });
        Some((columns, bound, limit))
    }

    pub(super) fn rect(&mut self, control: &Control, properties: Properties<'_>) -> TwipsRect {
        let mut axis = |written: Option<i64>, name, cached, size: Option<i64>, edge| {
            let start: i64 = written
                .or_else(|| properties.number(cached))
                .unwrap_or_else(|| {
                    self.used(name, 0);
                    0
                });
            let length = size
                .or_else(|| {
                    properties
                        .number::<i64>(edge)
                        .and_then(|end| end.checked_sub(start))
                })
                .unwrap_or_default();
            (start, length)
        };
        let (left, width) = axis(
            control.left,
            "Left",
            "LayoutCachedLeft",
            control.width,
            "LayoutCachedWidth",
        );
        let (top, height) = axis(
            control.top,
            "Top",
            "LayoutCachedTop",
            control.height,
            "LayoutCachedHeight",
        );
        TwipsRect {
            left,
            top,
            width,
            height,
        }
    }
}
