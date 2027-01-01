//! Diagnostic codes of the builder: the single table of `ASM` codes and their meaning.
//!
//! A code, once published, keeps its meaning. Numbering: `00xx` what is not emitted at all,
//! `01xx` sheets and their charts, `02xx` dashboard zones, `03xx` fixture data, `04xx` the join with the data path's queries.

use rfm_ir::DiagnosticCode;

/// One entry of the code table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeInfo {
    /// The code.
    pub code: DiagnosticCode,
    /// What it means.
    pub meaning: &'static str,
}

/// A worksheet published as a tab of its own has no page in the app (every tab the layout plans
/// becomes one).
pub const STANDALONE_SHEET: DiagnosticCode = DiagnosticCode::from_static("ASM0001");
/// A story is not emitted.
pub const STORY: DiagnosticCode = DiagnosticCode::from_static("ASM0002");
/// A dashboard zone is hidden when the dashboard opens: it is not emitted.
pub const HIDDEN_ZONE: DiagnosticCode = DiagnosticCode::from_static("ASM0003");

/// A worksheet has no visual plan: the sheet is a placeholder.
pub const NO_VISUAL_PLAN: DiagnosticCode = DiagnosticCode::from_static("ASM0101");
/// A sheet uses a construct the component library cannot express: the sheet is a placeholder.
pub const SHEET_BLOCKED: DiagnosticCode = DiagnosticCode::from_static("ASM0102");
/// A color keeps the library's default palette or ramp, not the workbook's.
pub const DEFAULT_PALETTE: DiagnosticCode = DiagnosticCode::from_static("ASM0103");
/// A label or tooltip is not drawn as Tableau draws it: a template reduced to its fields (it shows
/// a value the app has none for), a template drawn without its text styles, or Tableau's default
/// tooltip, which lists every field of the view where the library's lists the fields on Tooltip.
pub const TEMPLATE_REDUCED: DiagnosticCode = DiagnosticCode::from_static("ASM0104");
/// A member order other than data source or manual on a field that is not a header (a color, shape
/// or size scale's members): members appear in the order of the data.
pub const ORDER_FROM_DATA: DiagnosticCode = DiagnosticCode::from_static("ASM0105");
/// A fixed axis bound is not a number or a date: the side is automatic.
pub const AXIS_BOUND: DiagnosticCode = DiagnosticCode::from_static("ASM0106");
/// A field's type in the semantic model differs from the type Tableau reports for its column.
pub const TYPE_MISMATCH: DiagnosticCode = DiagnosticCode::from_static("ASM0107");
/// A color, shape or size member is not a literal: it is not assigned.
pub const MEMBER_LITERAL: DiagnosticCode = DiagnosticCode::from_static("ASM0108");
/// A layer has several fields on color but the visual plan carries no combination of them (a
/// plan from before combinations were read): the sheet is a placeholder.
pub const COLOR_COMBINATION: DiagnosticCode = DiagnosticCode::from_static("ASM0109");
/// A setting of the visual plan the chart does not carry (shapes, sizes, opacity, tick spacing,
/// an axis subtitle, the drawing order of a dual axis): it is drawn the library's way.
pub const PLAN_SETTING: DiagnosticCode = DiagnosticCode::from_static("ASM0110");
/// A reference line or band is drawn with a stated deviation: an attribute the workbook leaves
/// unset (Tableau's default is not known) or one the library does not draw, such as a label.
pub const REFERENCE_STYLE: DiagnosticCode = DiagnosticCode::from_static("ASM0111");
/// A color is drawn by a rule the documentation leaves open and the capture cannot confirm: the
/// color of each step of a stepped ramp.
pub const COLOR_RULE: DiagnosticCode = DiagnosticCode::from_static("ASM0112");
/// A continuous size is drawn over the library's range for the mark: the range Tableau's size
/// slider gives is not written in the workbook.
pub const SIZE_RANGE: DiagnosticCode = DiagnosticCode::from_static("ASM0113");
/// A text table's row or column banding is not drawn.
pub const BANDING: DiagnosticCode = DiagnosticCode::from_static("ASM0114");
/// A grand total or subtotal the view shows is not drawn: the sheet is drawn without it and lists
/// it in its omissions, so the app is not complete.
pub const TOTALS_LEFT_OUT: DiagnosticCode = DiagnosticCode::from_static("ASM0115");
/// A sheet whose rows draw more marks than the library draws and do not scroll: it draws its
/// first rows, and the rest is an omission.
pub const MARK_BUDGET: DiagnosticCode = DiagnosticCode::from_static("ASM0116");
/// A header sorted by a field whose value per member the query's rows do not give (an average, a
/// distinct count, a ratio or a table calculation over rows finer than the member, a field the query
/// does not return, or rows of several grains): its members are drawn in the order of the rows.
pub const ORDER_VALUE_PER_MEMBER: DiagnosticCode = DiagnosticCode::from_static("ASM0117");
/// A scrolling table's row height the workbook writes is not a whole number of pixels; the
/// library's default is drawn.
pub const ROW_HEIGHT: DiagnosticCode = DiagnosticCode::from_static("ASM0118");
/// A reference line at a total or at a date, or one the visual plan leaves out, is not drawn: the
/// chart is drawn without it and says so, and the sheet lists it in its omissions, so the app is
/// not complete.
pub const REFERENCE_LEFT_OUT: DiagnosticCode = DiagnosticCode::from_static("ASM0119");
/// A geographic map is drawn by the experimental map component: outlines bundled with the app,
/// Tableau's basemap drawn from them (no streets, terrain or place labels), coordinates from the
/// open gazetteer or from Tableau's capture.
pub const MAP_EXPERIMENTAL: DiagnosticCode = DiagnosticCode::from_static("ASM0190");
/// A map layer draws a custom shape image (one with a visible pixel, or one that cannot be
/// decoded): the map draws its marks as circles and lists the image in its omissions.
pub const MAP_SHAPE_IMAGE: DiagnosticCode = DiagnosticCode::from_static("ASM0191");

/// A dashboard object the app cannot render yet: the zone is a placeholder.
pub const ZONE_PLACEHOLDER: DiagnosticCode = DiagnosticCode::from_static("ASM0201");
/// A text or title shows values the app lacks: a field is left out, others stay as written.
pub const DYNAMIC_TEXT: DiagnosticCode = DiagnosticCode::from_static("ASM0202");
/// A setting of a zone the app does not carry (the link of an image, a text or a chart title; a
/// text alignment or font size it cannot read): the zone is drawn without it.
pub const ZONE_SETTING: DiagnosticCode = DiagnosticCode::from_static("ASM0203");
/// A button face is drawn in the library's style where Tableau draws its own: its built-in icon
/// (a face with neither caption nor image) or a caption font attribute the workbook leaves unset.
pub const BUTTON_FACE: DiagnosticCode = DiagnosticCode::from_static("ASM0204");
/// A title or text run takes the library's base text style (10 pt, `#333333`, the page's font)
/// for a setting the workbook leaves unset: Tableau's own default for it is not established.
pub const TEXT_BASE_STYLE: DiagnosticCode = DiagnosticCode::from_static("ASM0205");
/// Zones that follow a parameter in Tableau stay as they open in the app.
pub const ZONE_VISIBILITY: DiagnosticCode = DiagnosticCode::from_static("ASM0206");

/// Tableau's rows for a sheet are not known (by the rule G1 applies): its fixture is empty and no
/// gate compares data with it.
pub const NO_FIXTURE: DiagnosticCode = DiagnosticCode::from_static("ASM0301");
/// A field of a query is not a column of the captured data: its fixture values are null.
pub const FIXTURE_COLUMN: DiagnosticCode = DiagnosticCode::from_static("ASM0302");
/// Retired: the captured data was truncated at the capture's row limit. Truncated data is not
/// Tableau's rows by G1's rule, so it is now [`NO_FIXTURE`] with reason `rowLimited`.
pub const FIXTURE_TRUNCATED: DiagnosticCode = DiagnosticCode::from_static("ASM0303");
/// Captured rows of a sheet whose panes are at different grains could not be told apart by
/// grain: their grain is null in the fixture, and no gate compares the sheet's data with it.
pub const FIXTURE_GRAIN: DiagnosticCode = DiagnosticCode::from_static("ASM0304");
/// A captured scenario whose state of the app's inputs is not known (a filter step, which is
/// not an input of a query module yet, or steps that cannot be applied): no fixture is written
/// for it and no gate drives the app into it.
pub const SCENARIO_STATE: DiagnosticCode = DiagnosticCode::from_static("ASM0305");

/// The data path planned no query for a sheet: its query module fails loudly when run.
pub const NO_QUERY_PLAN: DiagnosticCode = DiagnosticCode::from_static("ASM0401");
/// A field of a query module is carried by no result column of the planned query: the module
/// fails loudly when run.
pub const NO_RESULT_COLUMN: DiagnosticCode = DiagnosticCode::from_static("ASM0402");
/// A field's type differs from the type of the result column that carries it.
pub const RESULT_TYPE: DiagnosticCode = DiagnosticCode::from_static("ASM0403");
/// A fused query or a request issuer of the data plan names a sheet without a query module the
/// app can send: the fused query's members, or the sheet, send their own queries instead.
pub const REQUEST_MEMBER: DiagnosticCode = DiagnosticCode::from_static("ASM0404");
/// A member list or drop-down filter control whose members the data plan has no query for: it
/// lists the members its saved and current states name, and its zone counts as unfinished
/// (`filterControlDomain`).
pub const NO_DOMAIN_QUERY: DiagnosticCode = DiagnosticCode::from_static("ASM0405");
/// An action of the workbook the app does not answer on a source chart: a selection of its marks
/// there is refused by name and changes nothing; or an action the app leaves out and names on
/// each of its drawn sources:
/// `activationHover`, `activationMenu` (also an action written with no activation type, as
/// Tableau writes a tooltip-menu action), `activationUnknown`,
/// `urlAction`, `navigationAction`, `setAction` or `actionTypeUnknown`. On-select highlights on
/// named fields dim non-matching marks on drawn targets. A highlight with no plan record is
/// `highlightAction`; a drawn source missing from the record is `highlightSourceUnplanned`.
/// A filter action the data plan cannot serve is `filterTargetUnplanned`,
/// `filterSourceUnplanned` or `filterTargetNotDrawn`; a parameter action nothing drawn reads is
/// `parameterUnread`. A parameter action kept once beside another that sets the parameter the
/// same way is not an omission: the kept one lists it (`standsFor`) and an info diagnostic names
/// the pair (`parameterDuplicate`).
/// A refusal is named by reason, including `activationHover`, `highlightAllFields`,
/// `highlightField` and `highlightTarget`. Each action naming a source drawn as a placeholder is
/// left out there as `sourceNotDrawn`, as a whole when it has no drawn source left.
pub const ACTION_REFUSED: DiagnosticCode = DiagnosticCode::from_static("ASM0406");
/// A parameter that opens on a field's value whose planned opening query cannot be sent: it
/// opens refused (`parameter:fieldDefault`), and so does every sheet that reads it.
pub const OPENING_REFUSED: DiagnosticCode = DiagnosticCode::from_static("ASM0407");
/// A filter control drawn but not wired: it sets no input of the app, and its zone counts as
/// unfinished (`filterControl`, "drawn, not wired"). The message names why by a key in
/// parentheses: the zone's field matches no filter of its worksheet (`noFilter`); the filter
/// cannot be an input ([`rfm_plan::NoFilterInput::key`]: `actionSets`, `parameterSets`,
/// `clock`, `topN`, `stage:tableCalcFilter`, `groupShape`, …; `controlNotMatched` when the
/// planner ties no control to the filter the zone matched, a disagreement to chase); the
/// worksheet does not plan (`sheetUnplanned`, with the planner's blockers by code and
/// construct); the data plan does not cover the worksheet (`sheetNotInPlan`); or the worksheet
/// plans and refused a Measure Names control (`domainMember:*`, including `driven`, a domain
/// derivation refusal such as `textSource`, `layout`, `shared`, `bound`, `arm`, `order`, and
/// `unlistedOrder`); or no planned query reads the filter's input (`inputUnread`).
pub const CONTROL_NOT_WIRED: DiagnosticCode = DiagnosticCode::from_static("ASM0408");

/// Every code with its meaning, in code order.
pub const CODES: &[CodeInfo] = &[
    CodeInfo {
        code: STANDALONE_SHEET,
        meaning: "a worksheet published as a tab of its own has no page",
    },
    CodeInfo {
        code: STORY,
        meaning: "a story is not emitted",
    },
    CodeInfo {
        code: HIDDEN_ZONE,
        meaning: "a zone hidden when the dashboard opens is not emitted",
    },
    CodeInfo {
        code: NO_VISUAL_PLAN,
        meaning: "a worksheet has no visual plan: placeholder",
    },
    CodeInfo {
        code: SHEET_BLOCKED,
        meaning: "a sheet uses a construct the library cannot express: placeholder",
    },
    CodeInfo {
        code: DEFAULT_PALETTE,
        meaning: "a color uses the library's default palette or ramp",
    },
    CodeInfo {
        code: TEMPLATE_REDUCED,
        meaning: "a label or tooltip is drawn the library's way: reduced to its fields, without its text styles, or as the library's default tooltip",
    },
    CodeInfo {
        code: ORDER_FROM_DATA,
        meaning: "a computed member order is taken from the data",
    },
    CodeInfo {
        code: AXIS_BOUND,
        meaning: "a fixed axis bound is not a number or a date: automatic",
    },
    CodeInfo {
        code: TYPE_MISMATCH,
        meaning: "a field's model type differs from the captured column type",
    },
    CodeInfo {
        code: MEMBER_LITERAL,
        meaning: "a member of an assignment is not a literal: not assigned",
    },
    CodeInfo {
        code: COLOR_COMBINATION,
        meaning: "several fields on color without a combination in the plan: placeholder",
    },
    CodeInfo {
        code: PLAN_SETTING,
        meaning: "a setting of the visual plan is not carried: drawn the library's way",
    },
    CodeInfo {
        code: REFERENCE_STYLE,
        meaning: "a reference line or band attribute is unset or not drawn: the library's applies",
    },
    CodeInfo {
        code: COLOR_RULE,
        meaning: "a color follows a rule Tableau does not document: the assumed rule applies",
    },
    CodeInfo {
        code: SIZE_RANGE,
        meaning: "a continuous size is drawn over the library's range: Tableau's is not known",
    },
    CodeInfo {
        code: BANDING,
        meaning: "a text table's row or column banding is not drawn",
    },
    CodeInfo {
        code: TOTALS_LEFT_OUT,
        meaning: "a grand total or subtotal is not drawn: an omission of the sheet",
    },
    CodeInfo {
        code: MARK_BUDGET,
        meaning: "a sheet draws more marks than the library draws: its first rows only",
    },
    CodeInfo {
        code: ORDER_VALUE_PER_MEMBER,
        meaning: "a header sorted by a field needs its value per member, which the query does not return: the order of the rows",
    },
    CodeInfo {
        code: ROW_HEIGHT,
        meaning: "a scrolling table's row height the workbook writes is not a whole number of pixels; the library's default is drawn",
    },
    CodeInfo {
        code: REFERENCE_LEFT_OUT,
        meaning: "a reference line at a total or a date, or one the visual plan leaves out, is not drawn; the chart is drawn without it and says so",
    },
    CodeInfo {
        code: MAP_EXPERIMENTAL,
        meaning: "a map is drawn by the experimental map component, its basemap from bundled outlines",
    },
    CodeInfo {
        code: ZONE_PLACEHOLDER,
        meaning: "a dashboard object the app cannot render yet: placeholder",
    },
    CodeInfo {
        code: DYNAMIC_TEXT,
        meaning: "a text or title shows values the app lacks: a field is left out, others stay as written",
    },
    CodeInfo {
        code: ZONE_SETTING,
        meaning: "a setting of a zone is not carried: drawn without it",
    },
    CodeInfo {
        code: BUTTON_FACE,
        meaning: "a button face is drawn in the library's style, not Tableau's built-in one",
    },
    CodeInfo {
        code: TEXT_BASE_STYLE,
        meaning: "a title or text takes the library's base style where the workbook sets none",
    },
    CodeInfo {
        code: ZONE_VISIBILITY,
        meaning: "zones a parameter shows or hides in Tableau stay as they open",
    },
    CodeInfo {
        code: NO_FIXTURE,
        meaning: "Tableau's rows for a sheet are not known: empty fixture, data not compared",
    },
    CodeInfo {
        code: FIXTURE_COLUMN,
        meaning: "a query field is not a captured column: null fixture values",
    },
    CodeInfo {
        code: FIXTURE_TRUNCATED,
        meaning: "retired: truncated captured data (now ASM0301, rowLimited)",
    },
    CodeInfo {
        code: FIXTURE_GRAIN,
        meaning: "captured rows not attributed to a grain: their data is not compared",
    },
    CodeInfo {
        code: SCENARIO_STATE,
        meaning: "a captured scenario's state of the inputs is not known: no fixture, not driven",
    },
    CodeInfo {
        code: NO_QUERY_PLAN,
        meaning: "no query planned for a sheet: the query module fails when run",
    },
    CodeInfo {
        code: NO_RESULT_COLUMN,
        meaning: "a query field has no result column: the query module fails when run",
    },
    CodeInfo {
        code: RESULT_TYPE,
        meaning: "a field's type differs from its result column's type",
    },
    CodeInfo {
        code: REQUEST_MEMBER,
        meaning: "a fused query or request names a sheet the app cannot send: sent on its own",
    },
    CodeInfo {
        code: NO_DOMAIN_QUERY,
        meaning: "no query lists a filter control's members: it lists those its states name",
    },
    CodeInfo {
        code: ACTION_REFUSED,
        meaning: "an action the app does not answer on a source: a selection there is refused",
    },
    CodeInfo {
        code: OPENING_REFUSED,
        meaning: "a parameter's opening query cannot be sent: it opens refused",
    },
    CodeInfo {
        code: CONTROL_NOT_WIRED,
        meaning: "a filter control is drawn but sets no input: why, by key",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_sorted_and_asm() {
        for pair in CODES.windows(2) {
            assert!(pair[0].code < pair[1].code, "{:?}", pair[1].code);
        }
        assert!(CODES.iter().all(|c| c.code.prefix() == "ASM"));
    }
}
