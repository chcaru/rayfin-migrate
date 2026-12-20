//! The shipped outlines meet: two neighbours' shared border is one line, drawn on the same
//! vertices by both, so a joined territory has no slivers inside it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_geo::outlines::Outlines;

type Point = (i64, i64);

fn edges(outlines: &Outlines, id: &str) -> BTreeSet<(Point, Point)> {
    #[allow(clippy::cast_possible_truncation)]
    let key = |p: [f64; 2]| -> Point { ((p[0] * 1e6).round() as i64, (p[1] * 1e6).round() as i64) };
    let mut out = BTreeSet::new();
    for rings in outlines
        .get(id)
        .unwrap_or_else(|| panic!("{id} is shipped"))
    {
        for ring in rings {
            for w in ring.windows(2) {
                let (a, b) = (key(w[0]), key(w[1]));
                if a != b {
                    out.insert(if a < b { (a, b) } else { (b, a) });
                }
            }
        }
    }
    out
}

/// The edges both areas draw, and whether they chain into one line with two ends.
fn shared_line(outlines: &Outlines, a: &str, b: &str) -> (usize, bool) {
    let shared: Vec<_> = edges(outlines, a)
        .intersection(&edges(outlines, b))
        .copied()
        .collect();
    let mut degree: BTreeMap<Point, usize> = BTreeMap::new();
    for (p, q) in &shared {
        *degree.entry(*p).or_default() += 1;
        *degree.entry(*q).or_default() += 1;
    }
    let ends = degree.values().filter(|&&d| d == 1).count();
    let one_line = !shared.is_empty()
        && ends == 2
        && degree.values().all(|&d| d <= 2)
        && degree.len() == shared.len() + 1;
    (shared.len(), one_line)
}

#[test]
fn neighbours_share_their_border_as_one_line() {
    let dir = Outlines::locate(Path::new(env!("CARGO_MANIFEST_DIR"))).expect("packages/kit/geo");
    let outlines = Outlines::read(&dir).expect("the shipped outlines read");
    // A river border (many vertices) and a straight one (few), each drawn by both sides.
    for (a, b, at_least) in [
        ("US-WA", "US-OR", 10),
        ("US-CO", "US-WY", 1),
        ("US-TX", "US-OK", 10),
    ] {
        let (count, one_line) = shared_line(&outlines, a, b);
        assert!(
            count >= at_least,
            "{a} and {b} draw {count} edges of their border on the same vertices"
        );
        assert!(one_line, "{a} and {b}'s shared edges form one line");
    }
}
