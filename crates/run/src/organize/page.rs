//! The page a migration lead reads (`organize.html`): totals and the plan first, then what
//! repeats, what shares data, how much reuse to expect and what blocks the rest. No script, as
//! the portfolio page; built from its parts.

use std::fmt::Write as _;

use super::Organized;
use crate::page::{STYLE, esc};
use crate::portfolio::{ON_PAGE, PAGE_STYLE, constructs, head};

/// Rows of each long table on the page; the rest are in `organize.json`.
const ROWS: usize = 25;

/// The page.
pub fn render(r: &Organized) -> String {
    let style = format!("{STYLE}{PAGE_STYLE}");
    let origin = match &r.origin {
        rfm_ir::organize::Origin::Directory { .. } => "a directory of workbooks".to_owned(),
        rfm_ir::organize::Origin::Site { server, site } => format!("{server} site {site}"),
    };
    let mut h = head(&format!("Portfolio: {origin}"), &style);
    clock(&mut h, r);
    let t = &r.totals;
    let _ = writeln!(
        h,
        "<p>{} workbooks: {} profiled, {} not ({} below). {} are exact copies of another; the \
         {} others hold {} worksheets on {} dashboards, <strong>{} of them ({}) ready</strong>: \
         planned, queried and drawn by the tool today, as far as the workbook shows without its \
         data (a run can still block a worksheet on what staging counts, such as text that \
         differs only in case). Tool {} at <code>{}</code>.</p>",
        t.workbooks,
        t.profiled,
        t.failed,
        if t.failed == 0 { "none" } else { "listed" },
        t.copies,
        t.distinct,
        t.worksheets,
        t.dashboards,
        t.ready,
        percent(t.ready, t.worksheets),
        esc(&r.tool.version),
        esc(&r.tool.commit),
    );
    waves(&mut h, r);
    duplicates(&mut h, r);
    shared(&mut h, r);
    coverage(&mut h, r);
    index(&mut h, r);
    let blockers = &r.blockers[..r.blockers.len().min(ON_PAGE)];
    constructs(
        &mut h,
        "Work plan: what blocks the most worksheets",
        "Worksheets",
        blockers,
        "Nothing blocks a worksheet.",
        false,
    );
    if r.blockers.len() > ON_PAGE {
        let _ = writeln!(
            h,
            "<p class=\"muted\">{} more constructs are in <code>organize.json</code>.</p>",
            r.blockers.len() - ON_PAGE
        );
    }
    failures(&mut h, r);
    let _ = writeln!(
        h,
        "<p class=\"muted small\">Times (s): {}. Index cache: {} files, {} bytes; {} catalog \
         entries parsed, the others reused.</p>",
        r.seconds
            .iter()
            .map(|(k, v)| format!("{} {v:.1}", esc(k)))
            .collect::<Vec<_>>()
            .join(", "),
        r.cache.files,
        r.cache.bytes,
        r.cache.parsed
    );
    h.push_str("</body>\n</html>\n");
    h
}

/// The first line: the clock the plans were made under, or that none was given and what that
/// blocks (a worksheet reading `TODAY()` or `NOW()` is planned only under a clock).
fn clock(h: &mut String, r: &Organized) {
    if let Some(a) = &r.as_of {
        let _ = writeln!(
            h,
            "<p><strong>Plans made as of {}</strong> (<code>--as-of</code>): a worksheet that \
             reads <code>TODAY()</code> or <code>NOW()</code> is planned under that clock; a \
             run takes its capture's time instead.</p>",
            esc(a)
        );
        return;
    }
    let blocked = r
        .blockers
        .iter()
        .find(|b| b.construct == CLOCK_AS_OF)
        .map_or((0, 0), |b| (b.count, b.workbooks));
    let _ = writeln!(
        h,
        "<p><strong>Plans made without a clock</strong> (no <code>--as-of</code>): {} in {} \
         read <code>TODAY()</code> or <code>NOW()</code> and are blocked here as \
         <code>{CLOCK_AS_OF}</code>; a run takes its capture's time. Give \
         <code>--as-of</code> to plan them.</p>",
        count(blocked.0, "worksheet", "worksheets"),
        count(blocked.1, "workbook", "workbooks"),
    );
}

/// The blocker of a worksheet that reads the clock in a plan made without one.
const CLOCK_AS_OF: &str = "clock:asOf";

/// `1 wave`, `2 waves`.
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn percent(part: usize, whole: usize) -> String {
    if whole == 0 {
        "0%".to_owned()
    } else {
        format!("{:.0}%", part as f64 * 100.0 / whole as f64)
    }
}

fn waves(h: &mut String, r: &Organized) {
    let _ = writeln!(
        h,
        "<h2>Plan: {}</h2>",
        count(r.waves.len(), "wave", "waves")
    );
    let _ = writeln!(
        h,
        "<p>A wave is what a team reviews in a week: at most {} workbooks (each a pull request) \
         and {} worksheets (each compared with Tableau). Workbooks that share data or are \
         near-duplicates go in one wave; ready workbooks come first, then those mostly ready, \
         then the blocked, each in order of their ready share. Each wave is a manifest \
         <code>fleet run</code> accepts, under <code>waves/</code>; a later wave names the \
         constructs that keep it from being ready.</p>",
        r.limits.workbooks, r.limits.worksheets
    );
    if r.totals.without_view > 0 {
        let _ = writeln!(
            h,
            "<p class=\"muted\">{} workbooks have no known published view: their manifests say \
             <code>{}</code> and must be given one before a run.</p>",
            r.totals.without_view,
            super::UNKNOWN_VIEW
        );
    }
    if r.waves.is_empty() {
        let _ = writeln!(h, "<p>No workbook to plan.</p>");
        return;
    }
    let _ = writeln!(
        h,
        "<table><thead><tr><th>Wave</th><th>Tier</th><th>Workbooks</th><th>Worksheets</th>\
         <th>Ready</th><th>Blocked by</th><th>Manifest</th></tr></thead><tbody>"
    );
    for (wave, manifest) in r.waves.iter().zip(&r.manifests).take(ROWS * 2) {
        let gates: Vec<String> = wave
            .gates
            .iter()
            .take(3)
            .map(|g| {
                format!(
                    "<code>{}</code> {} ({})",
                    esc(&g.construct),
                    esc(&g.lane),
                    g.count
                )
            })
            .collect();
        let _ = writeln!(
            h,
            "<tr><td class=\"n\">{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>\
             <td class=\"n\">{}</td><td class=\"small\">{}</td><td><code>{}</code></td></tr>",
            wave.number,
            wave.tier.label(),
            wave.workbooks.len(),
            wave.worksheets,
            wave.ready,
            if gates.is_empty() {
                "nothing".to_owned()
            } else {
                gates.join(", ")
            },
            esc(&manifest.file)
        );
    }
    let _ = writeln!(h, "</tbody></table>");
    if r.waves.len() > ROWS * 2 {
        let _ = writeln!(
            h,
            "<p class=\"muted\">{} more waves are in <code>organize.json</code>.</p>",
            r.waves.len() - ROWS * 2
        );
    }
}

fn duplicates(h: &mut String, r: &Organized) {
    let _ = writeln!(h, "<h2>Duplicates</h2>");
    let copies: usize = r.copies.iter().map(|c| c.copies.len()).sum();
    let _ = writeln!(
        h,
        "<p>{} (the same content, whatever the file) of {} others: \
         migrate the one kept (the most viewed, then the most recently updated) and send the \
         copies' users to it.</p>",
        count(
            copies,
            "workbook is an exact copy",
            "workbooks are exact copies"
        ),
        r.copies.len()
    );
    if !r.copies.is_empty() {
        let _ = writeln!(
            h,
            "<table><thead><tr><th>Kept</th><th>Copies</th></tr></thead><tbody>"
        );
        for c in r.copies.iter().take(ROWS) {
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td class=\"small\">{}</td></tr>",
                esc(&c.keep),
                esc(&c.copies.join(", "))
            );
        }
        let _ = writeln!(h, "</tbody></table>");
    }
    let _ = writeln!(
        h,
        "<p>{} of near-duplicates ({} workbooks). The rule: {}.</p>",
        count(r.near.families.len(), "family", "families"),
        r.near
            .families
            .iter()
            .map(|f| f.workbooks.len())
            .sum::<usize>(),
        esc(&r.near.rule)
    );
    if !r.near.families.is_empty() {
        let _ = writeln!(
            h,
            "<table><thead><tr><th>Workbooks</th><th>Most alike</th><th>Decide</th></tr>\
             </thead><tbody>"
        );
        for f in r.near.families.iter().take(ROWS) {
            let best = f
                .pairs
                .iter()
                .map(|p| p.structure)
                .max()
                .unwrap_or_default();
            let _ = writeln!(
                h,
                "<tr><td class=\"small\">{}</td><td class=\"n\">{best}%</td><td>{}</td></tr>",
                esc(&f.workbooks.join(", ")),
                esc(&f.decision)
            );
        }
        let _ = writeln!(h, "</tbody></table>");
    }
    if !r.near.review.is_empty() {
        let _ = writeln!(
            h,
            "<p>{} alike but below the rule: look at each (an edition of another year, a variant \
             in another theme) and treat it as a family by hand if it is one.</p>",
            count(r.near.review.len(), "pair is", "pairs are")
        );
        let _ = writeln!(
            h,
            "<table><thead><tr><th>Workbooks</th><th>Alike</th><th>Names in common</th></tr>\
             </thead><tbody>"
        );
        for p in r.near.review.iter().take(ROWS) {
            let _ = writeln!(
                h,
                "<tr><td class=\"small\">{}, {}</td><td class=\"n\">{}%</td>\
                 <td class=\"n\">{}%</td></tr>",
                esc(&p.a),
                esc(&p.b),
                p.structure,
                p.names
            );
        }
        let _ = writeln!(h, "</tbody></table>");
    }
}

fn shared(h: &mut String, r: &Organized) {
    let s = &r.shared_data;
    let _ = writeln!(h, "<h2>Shared data</h2>");
    let _ = writeln!(
        h,
        "<p>The distinct workbooks' worksheets read {} data sources ({} with nothing to match \
         on). {} of workbooks are joined by reading the same data (the same packaged extract, \
         the same connection and columns, or the same published data source). Shared, they need \
         <strong>{} staged copies instead of {}</strong> and <strong>{} semantic models instead \
         of {}</strong> (one per set of workbooks joined by shared data), and stage {} of extract \
         instead of {}. {} the same columns over different data: one \
         model over a parameterised source is possible; they are not merged.</p>",
        s.sources,
        s.unidentified,
        count(s.clusters.len(), "cluster", "clusters"),
        s.staging.with,
        s.staging.without,
        s.models.with,
        s.models.without,
        bytes(s.extract_bytes.with),
        bytes(s.extract_bytes.without),
        count(
            s.same_schema_only,
            "group of data sources has",
            "groups of data sources have"
        )
    );
    if !s.clusters.is_empty() {
        let _ = writeln!(
            h,
            "<table><thead><tr><th>Workbooks</th><th>Shared data</th><th>Data sources</th>\
             <th>Matched by</th><th>Extract</th></tr></thead><tbody>"
        );
        for c in s.clusters.iter().take(ROWS) {
            let _ = writeln!(
                h,
                "<tr><td class=\"small\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>\
                 <td>{}</td><td class=\"n\">{}</td></tr>",
                esc(&c.workbooks.join(", ")),
                c.shared,
                c.sources,
                esc(&c.by.join(", ")),
                bytes(c.extract_bytes)
            );
        }
        let _ = writeln!(h, "</tbody></table>");
    }
}

fn bytes(n: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if n as f64 >= MB {
        format!("{:.1} MB", n as f64 / MB)
    } else {
        format!("{n} bytes")
    }
}

fn coverage(h: &mut String, r: &Organized) {
    let _ = writeln!(h, "<h2>How much reuse to expect</h2>");
    let _ = writeln!(
        h,
        "<p>If the N most frequent worksheet shapes were components of the library, the share \
         of worksheets they would draw: of every worksheet, and of those the tool draws today \
         (a placeholder's shape is not counted as a shape).</p>"
    );
    let _ = writeln!(
        h,
        "<table><thead><tr><th>Fingerprint</th><th>Worksheets</th><th>Drawn</th><th>Shapes</th>{}\
         </tr></thead><tbody>",
        r.coverage
            .first()
            .map(|c| c
                .points
                .iter()
                .map(|p| format!("<th>N = {}</th>", p.n))
                .collect::<String>())
            .unwrap_or_default()
    );
    for c in &r.coverage {
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>{}</tr>",
            c.kind.as_str(),
            c.worksheets,
            c.drawable,
            c.shapes,
            c.points
                .iter()
                .map(|p| format!(
                    "<td class=\"n\">{:.1}% <span class=\"muted small\">({:.1}%)</span></td>",
                    p.share, p.drawable_share
                ))
                .collect::<String>()
        );
    }
    let _ = writeln!(h, "</tbody></table>");
}

fn index(h: &mut String, r: &Organized) {
    let _ = writeln!(h, "<h2>Repetition by level</h2>");
    let f = &r.fingerprints;
    let _ = writeln!(
        h,
        "<p class=\"muted\">Fingerprints of scheme {} and vocabulary {}. {}</p>",
        f.scheme,
        f.vocabulary,
        if f.set_aside == 0 {
            "No entry was written under another.".to_owned()
        } else {
            format!(
                "{} written under another are set aside, not comparable with these: profile \
                 them again with <code>fleet index --workbooks</code>.",
                count(f.set_aside, "entry", "entries")
            )
        }
    );
    let _ = writeln!(
        h,
        "<table><thead><tr><th>Level</th><th>Items</th><th>Distinct</th><th>Shared</th>\
         <th>In two or more workbooks</th><th>In the ten largest clusters</th></tr></thead><tbody>"
    );
    for (kind, s) in &r.index {
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>\
             <td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
            kind.as_str(),
            s.items,
            s.distinct,
            s.shared,
            s.cross_app,
            s.top10
        );
    }
    let _ = writeln!(h, "</tbody></table>");
    if r.candidates.is_empty() {
        return;
    }
    let _ = writeln!(
        h,
        "<h3>Promotion candidates</h3>\n<table><thead><tr><th>Level</th><th>Shape</th>\
         <th>Instances</th><th>Workbooks</th></tr></thead><tbody>"
    );
    for c in r.candidates.iter().take(ROWS / 2) {
        let text: String = c.text.chars().take(160).collect();
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td class=\"small\"><code>{}</code></td><td class=\"n\">{}</td>\
             <td class=\"n\">{}</td></tr>",
            c.kind.as_str(),
            esc(&text),
            c.instances,
            c.workbooks
        );
    }
    let _ = writeln!(h, "</tbody></table>");
}

fn failures(h: &mut String, r: &Organized) {
    let _ = writeln!(h, "<h2>Not profiled</h2>");
    if r.failures.is_empty() {
        let _ = writeln!(h, "<p>Every workbook was profiled.</p>");
        return;
    }
    let _ = writeln!(
        h,
        "<table><thead><tr><th>Workbook</th><th>Why</th></tr></thead><tbody>"
    );
    for f in r.failures.iter().take(ROWS * 2) {
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td class=\"small\">{}</td></tr>",
            esc(&f.id),
            esc(&f.error)
        );
    }
    let _ = writeln!(h, "</tbody></table>");
}
