//! A per-zone visual similarity score between Tableau's screenshot and the app's, and a picture
//! for the reviewer. For reviewers and the scorecard page only: **never a gate**
//! (`docs/validation.md`, "Style is not a gate").
//!
//! # The measure
//!
//! The app's zone is resampled (bilinear) onto the size of Tableau's zone, then scored as
//! `structure × colour`, each in [0, 1]:
//!
//! - **Structure of a text zone** is its *line structure*. Ink rows (pixels far from the zone's
//!   background luminance) are cut into lines, ignoring a two-pixel margin at the zone's edge.
//!   The lines of the two sides are aligned in order by dynamic programming, and an unmatched
//!   line scores zero. Each aligned pair scores the product of four ratios: width, height, ink
//!   density, and an offset factor. The offset is the horizontal distance between the lines'
//!   centres plus the change in vertical displacement since the previous aligned pair (for the
//!   first pair, its vertical displacement), against twice the line height. Pairs are weighted
//!   by their area. This reads what a reader reads: how many lines, how long, how tall, how
//!   heavy, and where. A face 1% narrower costs about 1%, losing bold halves the density term,
//!   and a heading that wraps onto two lines costs at that heading and once for the lines it
//!   pushes down, not again on every line below. A plain SSIM compares glyph pixels instead, so
//!   a faithful line in a slightly different face scored like a different text.
//! - **Structure of every other zone** is SSIM (Wang et al. 2004; 8 × 8 windows, stride 4) of
//!   the luminance, after a Gaussian blur of σ = [`BLUR_SIGMA`] px and averaging over cells of
//!   [`CELL`] px (more on large zones, so that the longer side stays within [`MAX_CELLS`]
//!   cells). The blur makes a shift of a pixel or two nearly free; on a pixel grid, SSIM scored
//!   a two-pixel shift like another chart.
//! - **Colour** compares the two zones' hue histograms, independent of where the colours are.
//!   There are 12 bins of 30° of CIELAB hue, soft-assigned and weighted by chroma, over pixels
//!   whose chroma is at least [`MIN_CHROMA`]. Each histogram is taken as a share of the zone's
//!   pixels, and the term is `1 − L1 / (total_a + total_b + 1)`. The floor of 1 keeps a faint
//!   tint in a grey zone from swinging it. The luminance structure cannot see a palette swap;
//!   this term can.
//!
//! # What the number means
//!
//! Calibrated on the eight samples (the record has the table, `docs/spikes/oracle-evidence.md`).
//!
//! - **Ceiling.** Two captures of Tableau score 1.0 on every zone; Tableau's screenshots are
//!   identical across captures.
//! - **Small differences** stay high:
//!
//!   | Change | Text zones (10th percentile) | Charts (10th percentile) |
//!   |---|---|---|
//!   | Shifted by 1 px | 0.89 | 0.97 |
//!   | Shifted by 2 px | 0.78 | 0.91 |
//!   | Scaled by 1% | 0.70 | 0.82 |
//!
//! - **Real differences** score low (medians): another zone of the same kind, 0.02 for text and
//!   0.18 for charts; a chart's hues turned by 120°, 0.32; text in a serif fallback, 0.33.
//!
//! Above [`LOOK_BELOW`], a reviewer need not look. Benign changes fall below that line for 10%
//! of text zones scaled by 1%, 4% of text zones shifted by 2 px, and at most 3% of charts and
//! controls. Real differences reach it for about 5% of text and chart zones. A hue turn reaches
//! it on 22% of charts (the grey ones, which have no hue to turn). Two controls of the same
//! kind look alike and reach it 23% of the time.
//!
//! The number still moves when nothing meaningful changed. A face of other widths shortens or
//! lengthens every line, a heading placed a few pixels lower in its zone costs through the
//! offset factor, and anti-aliasing shifts the edges of lines by a pixel. Rank zones by the
//! score and look at the worst ones; never pass or fail on it.

use std::cmp::Ordering;

use rfm_ir::oracle::Rect;
use serde::Serialize;

use super::Rgb;

/// Above this score a reviewer need not look at the zone.
pub const LOOK_BELOW: f64 = 0.7;
/// The Gaussian blur, in pixels, before the structural comparison of a non-text zone.
pub const BLUR_SIGMA: f64 = 4.0;
/// The side of the cells the blurred luminance is averaged over, in pixels (at least).
pub const CELL: usize = 4;
/// The most cells on the longer side of the grid; larger zones get larger cells.
pub const MAX_CELLS: usize = 320;
/// The least chroma (CIELAB) for a pixel to count as coloured.
pub const MIN_CHROMA: f64 = 8.0;
/// The SSIM window side.
const WINDOW: usize = 8;
/// The SSIM window stride.
const STRIDE: usize = 4;
/// SSIM's stabilising constants for 8-bit luminance.
const C1: f64 = (0.01 * 255.0) * (0.01 * 255.0);
const C2: f64 = (0.03 * 255.0) * (0.03 * 255.0);
/// Pixels at the edge of a text zone that do not count as ink (a border, a neighbour's edge).
const MARGIN: usize = 2;
/// How far from the background a pixel's luminance must be, as a share of 128, to be ink.
const INK: f64 = 0.2;

/// Errors decoding or encoding an image.
#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    /// The PNG could not be decoded.
    #[error("cannot decode the PNG: {0}")]
    Decode(#[from] png::DecodingError),
    /// The PNG could not be encoded.
    #[error("cannot encode the PNG: {0}")]
    Encode(#[from] png::EncodingError),
    /// The PNG uses a pixel layout this reader does not handle.
    #[error("unsupported PNG layout: {0}")]
    Unsupported(String),
}

/// An 8-bit RGBA image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// Row-major RGBA bytes, `width * height * 4` of them.
    pub rgba: Vec<u8>,
}

impl Image {
    /// A white, opaque image.
    #[must_use]
    pub fn blank(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            rgba: vec![255; width * height * 4],
        }
    }

    /// Decodes a PNG (8-bit grey, grey with alpha, RGB, RGBA or indexed).
    ///
    /// # Errors
    ///
    /// When the bytes are not a PNG or use a 16-bit layout.
    pub fn decode_png(bytes: &[u8]) -> Result<Self, ImageError> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND);
        let mut reader = decoder.read_info()?;
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| ImageError::Unsupported("image too large".to_owned()))?;
        let mut buffer = vec![0; size];
        let info = reader.next_frame(&mut buffer)?;
        if info.bit_depth != png::BitDepth::Eight {
            return Err(ImageError::Unsupported(format!(
                "{:?} bits",
                info.bit_depth
            )));
        }
        let (width, height) = (info.width as usize, info.height as usize);
        let channels = match info.color_type {
            png::ColorType::Grayscale => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            png::ColorType::Indexed => {
                return Err(ImageError::Unsupported(
                    "indexed after expansion".to_owned(),
                ));
            }
        };
        let mut rgba = Vec::with_capacity(width * height * 4);
        for pixel in buffer[..info.buffer_size()].chunks_exact(channels) {
            match channels {
                1 => rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], 255]),
                2 => rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]),
                3 => rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]),
                _ => rgba.extend_from_slice(pixel),
            }
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// Encodes the image as an 8-bit RGBA PNG.
    ///
    /// # Errors
    ///
    /// When the image is larger than PNG allows or its buffer does not match its size.
    pub fn encode_png(&self) -> Result<Vec<u8>, ImageError> {
        let side = |value: usize| {
            u32::try_from(value).map_err(|_| ImageError::Unsupported("image too large".to_owned()))
        };
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, side(self.width)?, side(self.height)?);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&self.rgba)?;
        }
        Ok(bytes)
    }

    /// The pixel at (x, y) as RGBA; transparent black outside the image.
    #[must_use]
    pub fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        let at = (y * self.width + x) * 4;
        [
            self.rgba[at],
            self.rgba[at + 1],
            self.rgba[at + 2],
            self.rgba[at + 3],
        ]
    }

    /// The whole image as a rectangle.
    #[must_use]
    pub fn rect(&self) -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            width: to_f64(self.width),
            height: to_f64(self.height),
        }
    }

    /// The pixel bounds of `rect` clipped to the image: (x0, y0, x1, y1), exclusive ends.
    pub(crate) fn clip(&self, rect: &Rect) -> Option<(usize, usize, usize, usize)> {
        let clamp = |value: f64, max: usize| -> usize {
            if value.is_nan() || value <= 0.0 {
                0
            } else {
                // Values are clamped to the image size, so the cast is exact.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let value = value.round() as usize;
                value.min(max)
            }
        };
        let x0 = clamp(rect.x, self.width);
        let y0 = clamp(rect.y, self.height);
        let x1 = clamp(rect.x + rect.width, self.width);
        let y1 = clamp(rect.y + rect.height, self.height);
        (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
    }

    fn put(&mut self, x: usize, y: usize, colour: [u8; 3]) {
        if x < self.width && y < self.height {
            let at = (y * self.width + x) * 4;
            self.rgba[at..at + 4].copy_from_slice(&[colour[0], colour[1], colour[2], 255]);
        }
    }

    /// The opaque pixel at (x, y): transparency composited on white.
    fn opaque(&self, x: usize, y: usize) -> [f64; 3] {
        let pixel = self.pixel(x, y);
        let alpha = f64::from(pixel[3]) / 255.0;
        let channel = |value: u8| f64::from(value).mul_add(alpha, 255.0 * (1.0 - alpha));
        [channel(pixel[0]), channel(pixel[1]), channel(pixel[2])]
    }
}

/// What a zone shows, which decides how its structure is compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ZoneKind {
    /// A text object or a title: compared by line structure.
    Text,
    /// A worksheet.
    Viz,
    /// A filter, parameter, legend, highlighter or button.
    Control,
    /// An image or a web page.
    Image,
}

impl ZoneKind {
    /// The kind of a dashboard object from its type as the evidence capture reports it
    /// (`DashboardZone::kind`); `None` for layout containers and blanks, which are not scored.
    #[must_use]
    pub fn of(zone_type: &str) -> Option<Self> {
        match zone_type {
            "text" | "title" => Some(Self::Text),
            "viz" => Some(Self::Viz),
            "bitmap" | "web" => Some(Self::Image),
            "layout-flow" | "layout-basic" | "empty" | "" => None,
            _ => Some(Self::Control),
        }
    }
}

/// One zone to score: its rectangle in each screenshot's pixel coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct ZonePair {
    /// What the reviewer sees (the zone's name or id).
    pub name: String,
    /// The zone in Tableau's screenshot.
    pub tableau: Rect,
    /// The zone in the app's screenshot.
    pub app: Rect,
    /// What the zone shows ([`ZoneKind::of`] Tableau's zone type).
    pub kind: ZoneKind,
    /// The zone draws its marks over a background that is not compared (a map's basemap):
    /// it is scored on the two marks renders, where the background is hidden, or not at all.
    pub marks_only: bool,
}

/// The score of one zone.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoneScore {
    /// The zone's name.
    pub name: String,
    /// What the zone shows.
    pub kind: ZoneKind,
    /// `structure × colour` in [0, 1] (1 is identical); absent when a rectangle is empty or
    /// Tableau's is smaller than 8 pixels on a side.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    /// The structural term: line structure for text, blurred SSIM (clamped at 0) otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structure: Option<f64>,
    /// The hue-set term.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colour: Option<f64>,
    /// Whether the score is below [`LOOK_BELOW`]: the reviewer should look at this zone.
    pub look: bool,
    /// The zone's rank, worst first, from 1; 0 when it could not be scored.
    pub rank: usize,
    /// The zone's position in the input to [`score`].
    #[serde(skip)]
    pub index: usize,
}

/// Scores for one dashboard.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimilarityReport {
    /// The whole screenshots against each other (the app's resampled onto Tableau's size),
    /// scored as a chart zone.
    pub whole: Option<f64>,
    /// One score per zone, worst first; unscorable zones last, in input order.
    pub zones: Vec<ZoneScore>,
}

/// The two terms of a zone's score.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Parts {
    /// The structural term in [0, 1].
    pub structure: f64,
    /// The colour term in [0, 1].
    pub colour: f64,
}

impl Parts {
    /// `structure × colour`.
    #[must_use]
    pub fn score(self) -> f64 {
        self.structure * self.colour
    }
}

/// Scores the whole dashboard and each zone, worst zone first. A zone that is scored on the
/// marks renders only ([`ZonePair::marks_only`]) is not scored here; see [`score_layers`].
#[must_use]
pub fn score(tableau: &Image, app: &Image, zones: &[ZonePair]) -> SimilarityReport {
    score_layers(tableau, app, None, zones)
}

/// [`score`], with the two marks renders (Tableau's, the app's: the same frames with everything
/// but the marks and guides hidden), on which the zones marked [`ZonePair::marks_only`] are
/// scored. Without them those zones are not scored: a basemap is not compared.
#[must_use]
pub fn score_layers(
    tableau: &Image,
    app: &Image,
    marks: Option<(&Image, &Image)>,
    zones: &[ZonePair],
) -> SimilarityReport {
    let whole =
        zone_parts(tableau, &tableau.rect(), app, &app.rect(), ZoneKind::Viz).map(Parts::score);
    let mut scored: Vec<ZoneScore> = zones
        .iter()
        .enumerate()
        .map(|(index, pair)| {
            let parts = match (pair.marks_only, marks) {
                (false, _) => zone_parts(tableau, &pair.tableau, app, &pair.app, pair.kind),
                (true, Some((ours, theirs))) => {
                    zone_parts(ours, &pair.tableau, theirs, &pair.app, pair.kind)
                }
                (true, None) => None,
            };
            let score = parts.map(Parts::score);
            ZoneScore {
                name: pair.name.clone(),
                kind: pair.kind,
                score,
                structure: parts.map(|parts| parts.structure),
                colour: parts.map(|parts| parts.colour),
                look: score.is_some_and(|score| score < LOOK_BELOW),
                rank: 0,
                index,
            }
        })
        .collect();
    scored.sort_by(|a, b| match (a.score, b.score) {
        (Some(a), Some(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    });
    for (rank, zone) in scored.iter_mut().enumerate() {
        if zone.score.is_some() {
            zone.rank = rank + 1;
        }
    }
    SimilarityReport {
        whole,
        zones: scored,
    }
}

/// The two terms for one zone: Tableau's crop against the app's crop resampled onto its size.
/// `None` when either rectangle is empty or Tableau's crop is smaller than 8 pixels on a side.
#[must_use]
pub fn zone_parts(
    tableau: &Image,
    tableau_rect: &Rect,
    app: &Image,
    app_rect: &Rect,
    kind: ZoneKind,
) -> Option<Parts> {
    let ours = crop(tableau, tableau_rect)?;
    if ours.width < WINDOW || ours.height < WINDOW {
        return None;
    }
    let theirs = resize(&crop(app, app_rect)?, ours.width, ours.height);
    let structure = match kind {
        ZoneKind::Text => text_lines(&ours, &theirs).or_else(|| blur_ssim(&ours, &theirs)),
        _ => blur_ssim(&ours, &theirs),
    }?;
    Some(Parts {
        structure: structure.clamp(0.0, 1.0),
        colour: colour_set(&ours, &theirs),
    })
}

/// The reviewer's picture of one dashboard: Tableau, the app, and where they differ, side by
/// side, left to right. Every scored zone is outlined in all three panels and labelled with its
/// rank (1 is the worst). The outline is red when the zone is below [`LOOK_BELOW`], green when
/// it is not, and grey when it could not be scored. The difference panel is drawn on
/// Tableau's frame. Each zone shows its own difference, with the app's zone resampled onto
/// Tableau's. Outside the zones, it shows the whole app resampled onto Tableau's size. A faint
/// copy of Tableau's screenshot is drawn underneath for orientation, and differences are red,
/// stronger where larger.
#[must_use]
pub fn picture(
    tableau: &Image,
    app: &Image,
    zones: &[ZonePair],
    report: &SimilarityReport,
) -> Image {
    const GAP: usize = 12;
    let (tw, th) = (tableau.width, tableau.height);
    let height = th.max(app.height);
    let mut out = Image::blank(tw + GAP + app.width + GAP + tw, height);
    for x in 0..out.width {
        for y in 0..height {
            out.put(x, y, [224, 224, 224]);
        }
    }
    let app_left = tw + GAP;
    let diff_left = app_left + app.width + GAP;
    paste(&mut out, tableau, 0);
    paste(&mut out, app, app_left);
    let whole = resize(app, tw, th);
    difference(&mut out, tableau, &whole, (0, 0, tw, th), diff_left);
    for pair in zones {
        let (Some(bounds), Some(theirs)) = (tableau.clip(&pair.tableau), crop(app, &pair.app))
        else {
            continue;
        };
        let (x0, y0, x1, y1) = bounds;
        let theirs = resize(&theirs, x1 - x0, y1 - y0);
        let mut placed = Image::blank(tw, th);
        for y in y0..y1 {
            for x in x0..x1 {
                let at = (y * tw + x) * 4;
                let from = ((y - y0) * theirs.width + (x - x0)) * 4;
                placed.rgba[at..at + 4].copy_from_slice(&theirs.rgba[from..from + 4]);
            }
        }
        difference(&mut out, tableau, &placed, bounds, diff_left);
    }
    for zone in report.zones.iter().rev() {
        let Some(pair) = zones.get(zone.index) else {
            continue;
        };
        let colour = match zone.score {
            None => [150, 150, 150],
            Some(_) if zone.look => [214, 39, 40],
            Some(_) => [44, 160, 44],
        };
        for (image, rect, left) in [
            (tableau, &pair.tableau, 0),
            (app, &pair.app, app_left),
            (tableau, &pair.tableau, diff_left),
        ] {
            if let Some(bounds) = image.clip(rect) {
                outline(&mut out, bounds, left, colour);
                if zone.rank > 0 {
                    label(&mut out, zone.rank, bounds.0 + left, bounds.1, colour);
                }
            }
        }
    }
    out
}

fn paste(out: &mut Image, image: &Image, left: usize) {
    for y in 0..image.height {
        for x in 0..image.width {
            let [r, g, b] = image.opaque(x, y).map(byte);
            out.put(left + x, y, [r, g, b]);
        }
    }
}

/// Paints the difference of `a` and `b` (same size) inside `bounds` onto `out` at `left`.
fn difference(
    out: &mut Image,
    a: &Image,
    b: &Image,
    bounds: (usize, usize, usize, usize),
    left: usize,
) {
    let (x0, y0, x1, y1) = bounds;
    for y in y0..y1 {
        for x in x0..x1 {
            let (p, q) = (a.opaque(x, y), b.opaque(x, y));
            let delta = (0..3).map(|k| (p[k] - q[k]).abs()).fold(0.0, f64::max);
            let colour = if delta < 24.0 {
                let ghost = byte(255.0 - (255.0 - luma(p)) / 4.0);
                [ghost, ghost, ghost]
            } else {
                let fade = byte(255.0 * (1.0 - (delta / 128.0).min(1.0)) * 0.8);
                [255, fade, fade]
            };
            out.put(left + x, y, colour);
        }
    }
}

fn outline(out: &mut Image, bounds: (usize, usize, usize, usize), left: usize, colour: [u8; 3]) {
    let (x0, y0, x1, y1) = bounds;
    for thickness in 0..2 {
        for x in x0..x1 {
            out.put(left + x, y0 + thickness, colour);
            out.put(left + x, (y1 - 1).saturating_sub(thickness), colour);
        }
        for y in y0..y1 {
            out.put(left + x0 + thickness, y, colour);
            out.put(left + (x1 - 1).saturating_sub(thickness), y, colour);
        }
    }
}

/// A rank number in white on a box of `colour`, drawn with a 3 × 5 pixel font at twice its size.
fn label(out: &mut Image, rank: usize, x: usize, y: usize, colour: [u8; 3]) {
    const DIGITS: [[u8; 5]; 10] = [
        [7, 5, 5, 5, 7],
        [2, 6, 2, 2, 7],
        [7, 1, 7, 4, 7],
        [7, 1, 7, 1, 7],
        [5, 5, 7, 1, 1],
        [7, 4, 7, 1, 7],
        [7, 4, 7, 5, 7],
        [7, 1, 1, 1, 1],
        [7, 5, 7, 5, 7],
        [7, 5, 7, 1, 7],
    ];
    let text = rank.to_string();
    let (width, height) = (text.len() * 8 + 2, 14);
    for dy in 0..height {
        for dx in 0..width {
            out.put(x + dx, y + dy, colour);
        }
    }
    for (position, digit) in text.bytes().enumerate() {
        let glyph = DIGITS[usize::from(digit - b'0')];
        for (row, bits) in glyph.iter().enumerate() {
            for column in 0..3 {
                if (bits >> (2 - column)) & 1 == 1 {
                    for (sx, sy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        out.put(
                            x + 2 + position * 8 + column * 2 + sx,
                            y + 2 + row * 2 + sy,
                            [255, 255, 255],
                        );
                    }
                }
            }
        }
    }
}

/// The opaque crop of `rect` (transparency composited on white).
fn crop(image: &Image, rect: &Rect) -> Option<Image> {
    let (x0, y0, x1, y1) = image.clip(rect)?;
    let mut out = Image::blank(x1 - x0, y1 - y0);
    for y in y0..y1 {
        for x in x0..x1 {
            let [r, g, b] = image.opaque(x, y).map(byte);
            out.put(x - x0, y - y0, [r, g, b]);
        }
    }
    Some(out)
}

/// `image` resampled onto `width` × `height` (bilinear on pixel centres).
fn resize(image: &Image, width: usize, height: usize) -> Image {
    if image.width == width && image.height == height {
        return image.clone();
    }
    let mut out = Image::blank(width, height);
    if image.width == 0 || image.height == 0 {
        return out;
    }
    let sx = to_f64(image.width) / to_f64(width);
    let sy = to_f64(image.height) / to_f64(height);
    for y in 0..height {
        for x in 0..width {
            let fx = ((to_f64(x) + 0.5) * sx - 0.5).max(0.0);
            let fy = ((to_f64(y) + 0.5) * sy - 0.5).max(0.0);
            let (x0, y0) = (floor(fx), floor(fy));
            let (tx, ty) = (fx - to_f64(x0), fy - to_f64(y0));
            let mut colour = [0.0; 3];
            for (dx, dy, weight) in [
                (0, 0, (1.0 - tx) * (1.0 - ty)),
                (1, 0, tx * (1.0 - ty)),
                (0, 1, (1.0 - tx) * ty),
                (1, 1, tx * ty),
            ] {
                let pixel = image.opaque(
                    (x0 + dx).min(image.width - 1),
                    (y0 + dy).min(image.height - 1),
                );
                for (sum, value) in colour.iter_mut().zip(pixel) {
                    *sum += weight * value;
                }
            }
            out.put(x, y, colour.map(byte));
        }
    }
    out
}

fn luma(pixel: [f64; 3]) -> f64 {
    0.299 * pixel[0] + 0.587 * pixel[1] + 0.114 * pixel[2]
}

fn luminance(image: &Image) -> Vec<f64> {
    let mut out = Vec::with_capacity(image.width * image.height);
    for y in 0..image.height {
        for x in 0..image.width {
            out.push(luma(image.opaque(x, y)));
        }
    }
    out
}

/// A separable Gaussian blur; the kernel is renormalised at the edges.
fn blur(values: &[f64], width: usize, height: usize, sigma: f64) -> Vec<f64> {
    let radius = floor((3.0 * sigma).ceil());
    let kernel: Vec<f64> = (0..=2 * radius)
        .map(|i| {
            let d = to_f64(i) - to_f64(radius);
            (-(d * d) / (2.0 * sigma * sigma)).exp()
        })
        .collect();
    let pass = |source: &[f64], horizontal: bool| -> Vec<f64> {
        let mut out = vec![0.0; source.len()];
        for y in 0..height {
            for x in 0..width {
                let (mut sum, mut weight) = (0.0, 0.0);
                for (i, k) in kernel.iter().enumerate() {
                    let (sx, sy) = if horizontal {
                        ((x + i).checked_sub(radius), Some(y))
                    } else {
                        (Some(x), (y + i).checked_sub(radius))
                    };
                    let (Some(sx), Some(sy)) = (sx, sy) else {
                        continue;
                    };
                    if sx >= width || sy >= height {
                        continue;
                    }
                    sum += k * source[sy * width + sx];
                    weight += k;
                }
                out[y * width + x] = sum / weight;
            }
        }
        out
    };
    pass(&pass(values, true), false)
}

/// Averages `values` over cells of `cell` × `cell`.
fn cells(values: &[f64], width: usize, height: usize, cell: usize) -> (Vec<f64>, usize, usize) {
    let (gw, gh) = (width.div_ceil(cell), height.div_ceil(cell));
    let mut sums = vec![0.0; gw * gh];
    let mut counts = vec![0.0; gw * gh];
    for y in 0..height {
        for x in 0..width {
            sums[(y / cell) * gw + x / cell] += values[y * width + x];
            counts[(y / cell) * gw + x / cell] += 1.0;
        }
    }
    for (sum, count) in sums.iter_mut().zip(&counts) {
        *sum /= count;
    }
    (sums, gw, gh)
}

/// SSIM of the blurred luminance over cells; thin strips that leave fewer than [`WINDOW`]
/// cells on a side are compared at one pixel per cell instead.
fn blur_ssim(a: &Image, b: &Image) -> Option<f64> {
    let (width, height) = (a.width, a.height);
    let (la, lb) = (
        blur(&luminance(a), width, height, BLUR_SIGMA),
        blur(&luminance(b), width, height, BLUR_SIGMA),
    );
    let cell = CELL.max(width.max(height).div_ceil(MAX_CELLS));
    let (ga, gw, gh) = cells(&la, width, height, cell);
    if gw < WINDOW || gh < WINDOW {
        return ssim(&la, &lb, width, height);
    }
    let (gb, _, _) = cells(&lb, width, height, cell);
    ssim(&ga, &gb, gw, gh)
}

/// Mean SSIM of two grids of the same size; `None` when smaller than a window.
fn ssim(a: &[f64], b: &[f64], width: usize, height: usize) -> Option<f64> {
    if width < WINDOW || height < WINDOW {
        return None;
    }
    let starts = |side: usize| -> Vec<usize> {
        let mut starts: Vec<usize> = (0..=side - WINDOW).step_by(STRIDE).collect();
        if starts.last() != Some(&(side - WINDOW)) {
            starts.push(side - WINDOW);
        }
        starts
    };
    let n = to_f64(WINDOW * WINDOW);
    let (mut total, mut windows) = (0.0, 0.0);
    for &wy in &starts(height) {
        for &wx in &starts(width) {
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for y in wy..wy + WINDOW {
                for x in wx..wx + WINDOW {
                    let (va, vb) = (a[y * width + x], b[y * width + x]);
                    sa += va;
                    sb += vb;
                    saa += va * va;
                    sbb += vb * vb;
                    sab += va * vb;
                }
            }
            let (ma, mb) = (sa / n, sb / n);
            let var_a = (saa / n - ma * ma).max(0.0);
            let var_b = (sbb / n - mb * mb).max(0.0);
            let cov = sab / n - ma * mb;
            total += ((2.0 * ma * mb + C1) * (2.0 * cov + C2))
                / ((ma * ma + mb * mb + C1) * (var_a + var_b + C2));
            windows += 1.0;
        }
    }
    Some(total / windows)
}

/// A line of text: its ink box and the sum of its ink.
#[derive(Debug, Clone, Copy)]
struct Line {
    top: f64,
    bottom: f64,
    left: f64,
    right: f64,
    ink: f64,
}

impl Line {
    fn area(&self) -> f64 {
        (self.right - self.left) * (self.bottom - self.top)
    }
}

/// The lines of ink in a text zone, top to bottom. The background is the most common luminance
/// (in steps of 4); runs of ink rows separated by a single empty row are one line.
fn lines(image: &Image) -> Vec<Line> {
    let (width, height) = (image.width, image.height);
    if width <= 2 * MARGIN || height <= 2 * MARGIN {
        return Vec::new();
    }
    let values = luminance(image);
    let mut histogram = [0_u32; 64];
    for value in &values {
        histogram[floor(value / 4.0).min(63)] += 1;
    }
    let background = histogram
        .iter()
        .enumerate()
        .max_by_key(|(_, count)| **count)
        .map_or(255.0, |(bin, _)| to_f64(bin) * 4.0 + 2.0);
    let ink = |x: usize, y: usize| -> f64 {
        if x < MARGIN || y < MARGIN || x >= width - MARGIN || y >= height - MARGIN {
            0.0
        } else {
            ((values[y * width + x] - background).abs() / 128.0).min(1.0)
        }
    };
    let inked: Vec<bool> = (0..height)
        .map(|y| (0..width).any(|x| ink(x, y) > INK))
        .collect();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut y = 0;
    while y < height {
        if !inked[y] {
            y += 1;
            continue;
        }
        let start = y;
        while y < height && inked[y] {
            y += 1;
        }
        if let Some(last) = runs.last_mut()
            && start - last.1 <= 1
        {
            last.1 = y;
            continue;
        }
        runs.push((start, y));
    }
    runs.into_iter()
        .filter_map(|(top, bottom)| {
            let (mut left, mut right, mut sum) = (usize::MAX, 0, 0.0);
            for y in top..bottom {
                for x in 0..width {
                    let value = ink(x, y);
                    if value > INK {
                        left = left.min(x);
                        right = right.max(x + 1);
                    }
                    sum += value;
                }
            }
            (right > left && sum >= 3.0).then(|| Line {
                top: to_f64(top),
                bottom: to_f64(bottom),
                left: to_f64(left),
                right: to_f64(right),
                ink: sum,
            })
        })
        .collect()
}

/// The line-structure similarity of two text crops of the same size; `None` when neither has
/// a line of ink.
fn text_lines(a: &Image, b: &Image) -> Option<f64> {
    let (ours, theirs) = (lines(a), lines(b));
    if ours.is_empty() && theirs.is_empty() {
        return None;
    }
    let ratio = |p: f64, q: f64| {
        if p.max(q) <= 0.0 {
            1.0
        } else {
            p.min(q) / p.max(q)
        }
    };
    let pair = |p: &Line, q: &Line, drop: f64| {
        let size =
            ratio(p.right - p.left, q.right - q.left) * ratio(p.bottom - p.top, q.bottom - q.top);
        let density = ratio(p.ink / p.area(), q.ink / q.area());
        let height = (p.bottom - p.top).max(q.bottom - q.top);
        let distance =
            ((p.left + p.right) - (q.left + q.right)).abs() / 2.0 + (drop_of(p, q) - drop).abs();
        let offset = (1.0 - distance / (2.0 * height)).max(0.0);
        size * density * offset * (p.area() + q.area()) / 2.0
    };
    // `ending[i][j]`: the best alignment whose last aligned pair is (i, j). The vertical part of
    // a pair's offset is measured against the previous pair's, so text that reflows from one
    // line on costs once, at that line, rather than on every line below it.
    let (n, m) = (ours.len(), theirs.len());
    let mut ending = vec![vec![0.0_f64; m]; n];
    let mut best = 0.0_f64;
    for i in 0..n {
        for j in 0..m {
            let mut value = pair(&ours[i], &theirs[j], 0.0);
            for (k, row) in ending.iter().enumerate().take(i) {
                for (l, before) in row.iter().enumerate().take(j) {
                    let drop = drop_of(&ours[k], &theirs[l]);
                    value = value.max(before + pair(&ours[i], &theirs[j], drop));
                }
            }
            ending[i][j] = value;
            best = best.max(value);
        }
    }
    let total = (ours.iter().map(Line::area).sum::<f64>()
        + theirs.iter().map(Line::area).sum::<f64>())
        / 2.0;
    Some(if total > 0.0 { best / total } else { 1.0 })
}

/// How far below `p` its aligned line `q` sits (centre to centre).
fn drop_of(p: &Line, q: &Line) -> f64 {
    ((q.top + q.bottom) - (p.top + p.bottom)) / 2.0
}

/// The hue-set similarity of two crops of the same size (see the module documentation).
fn colour_set(a: &Image, b: &Image) -> f64 {
    let histogram = |image: &Image| -> ([f64; 12], f64) {
        let mut bins = [0.0; 12];
        let pixels = to_f64(image.width * image.height).max(1.0);
        for pixel in image.rgba.chunks_exact(4) {
            let [_, a, b] = Rgb(pixel[0], pixel[1], pixel[2]).lab();
            let chroma = a.hypot(b);
            if chroma < MIN_CHROMA {
                continue;
            }
            let hue = b.atan2(a).to_degrees().rem_euclid(360.0) / 30.0;
            let (bin, t) = (floor(hue) % 12, hue.fract());
            bins[bin] += (1.0 - t) * chroma / pixels;
            bins[(bin + 1) % 12] += t * chroma / pixels;
        }
        (bins, bins.iter().sum())
    };
    let ((ha, ta), (hb, tb)) = (histogram(a), histogram(b));
    let distance: f64 = ha.iter().zip(&hb).map(|(p, q)| (p - q).abs()).sum();
    (1.0 - distance / (ta + tb + 1.0)).clamp(0.0, 1.0)
}

fn byte(value: f64) -> u8 {
    // Clamped to the byte range first.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let value = value.round().clamp(0.0, 255.0) as u8;
    value
}

fn to_f64(value: usize) -> f64 {
    // Image sides are far below 2^52.
    #[allow(clippy::cast_precision_loss)]
    let value = value as f64;
    value
}

fn floor(value: f64) -> usize {
    // Only called on non-negative values bounded by the image size.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let value = value.floor().max(0.0) as usize;
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: usize, height: usize, paint: impl Fn(usize, usize) -> [u8; 3]) -> Image {
        let mut out = Image::blank(width, height);
        for y in 0..height {
            for x in 0..width {
                out.put(x, y, paint(x, y));
            }
        }
        out
    }

    fn bars(offset: usize, colour: [u8; 3]) -> impl Fn(usize, usize) -> [u8; 3] {
        move |x, y| {
            let x = x + 40 - offset;
            if y > 20 && x % 40 < 18 && y < 20 + (x / 40) * 12 {
                colour
            } else {
                [255, 255, 255]
            }
        }
    }

    /// A text-like zone: each line is a run of vertical strokes `stroke` px wide every 4 px.
    fn text(
        width: usize,
        height: usize,
        lines: &[(usize, usize, usize, usize)],
        stroke: usize,
    ) -> Image {
        image(width, height, |x, y| {
            let inked = lines.iter().any(|&(top, left, right, tall)| {
                y >= top && y < top + tall && x >= left && x < right && (x - left) % 4 < stroke
            });
            if inked { [51, 51, 51] } else { [255, 255, 255] }
        })
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn parts(a: &Image, b: &Image, kind: ZoneKind) -> Parts {
        zone_parts(a, &a.rect(), b, &b.rect(), kind).unwrap()
    }

    const BLUE: [u8; 3] = [31, 119, 180];
    const ORANGE: [u8; 3] = [255, 127, 14];

    #[test]
    fn identical_zones_score_one() {
        let chart = image(200, 120, bars(0, BLUE));
        assert!((parts(&chart, &chart, ZoneKind::Viz).score() - 1.0).abs() < 1e-9);
        let words = text(200, 40, &[(10, 10, 150, 12)], 2);
        assert!((parts(&words, &words, ZoneKind::Text).score() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_shift_of_a_pixel_or_two_stays_above_the_review_line() {
        let chart = image(200, 120, bars(0, BLUE));
        for offset in [1, 2] {
            let shifted = image(200, 120, bars(offset, BLUE));
            let score = parts(&chart, &shifted, ZoneKind::Viz).score();
            assert!(score > 0.9, "chart shifted {offset}: {score}");
        }
        let words = text(300, 60, &[(10, 10, 250, 12), (30, 10, 180, 12)], 2);
        let shifted = text(300, 60, &[(11, 11, 251, 12), (31, 11, 181, 12)], 2);
        let score = parts(&words, &shifted, ZoneKind::Text).score();
        assert!(score > 0.85, "text shifted: {score}");
    }

    #[test]
    fn text_in_a_face_one_percent_narrower_passes_but_lost_bold_does_not() {
        let bold = text(300, 40, &[(10, 10, 250, 12)], 3);
        let narrower = text(300, 40, &[(10, 10, 248, 12)], 3);
        let light = text(300, 40, &[(10, 10, 250, 12)], 1);
        let narrow = parts(&bold, &narrower, ZoneKind::Text).score();
        let lost = parts(&bold, &light, ZoneKind::Text).score();
        assert!(narrow > 0.9, "{narrow}");
        assert!(lost < LOOK_BELOW, "{lost}");
    }

    #[test]
    fn a_line_wrapped_differently_is_seen() {
        let one = text(300, 60, &[(10, 10, 280, 12)], 2);
        let two = text(300, 60, &[(10, 10, 200, 12), (26, 10, 90, 12)], 2);
        let score = parts(&one, &two, ZoneKind::Text).score();
        assert!(score < LOOK_BELOW, "{score}");
    }

    #[test]
    fn a_wrapped_heading_costs_once_not_on_every_line_below() {
        let body = |top: usize| (top, 10, 210, 12);
        let tableau = text(
            300,
            140,
            &[(5, 10, 250, 12), body(25), body(45), body(65), body(85)],
            2,
        );
        let app = text(
            300,
            140,
            &[
                (5, 10, 120, 12),
                (25, 10, 130, 12),
                body(45),
                body(65),
                body(85),
                body(105),
            ],
            2,
        );
        let score = parts(&tableau, &app, ZoneKind::Text).score();
        assert!(score > 0.55 && score < 0.9, "{score}");
    }

    #[test]
    fn a_palette_swap_is_seen_through_the_colour_term() {
        let chart = image(200, 120, bars(0, BLUE));
        let swapped = image(200, 120, bars(0, ORANGE));
        let parts = parts(&chart, &swapped, ZoneKind::Viz);
        assert!(parts.colour < 0.5, "{parts:?}");
        assert!(parts.score() < LOOK_BELOW, "{parts:?}");
        // The luminance structure alone barely sees it: the same bars in the same places.
        assert!(parts.structure > 0.8, "{parts:?}");
    }

    #[test]
    fn a_zone_drawn_larger_in_the_app_is_resampled_onto_tableaus() {
        let small = image(200, 120, bars(0, BLUE));
        let large = image(400, 240, |x, y| bars(0, BLUE)(x / 2, y / 2));
        let score = parts(&small, &large, ZoneKind::Viz).score();
        assert!(score > 0.9, "{score}");
    }

    #[test]
    fn a_thin_title_strip_is_scored() {
        let title = text(1100, 26, &[(7, 20, 400, 12)], 2);
        let other = text(1100, 26, &[(7, 20, 200, 12)], 2);
        assert!((parts(&title, &title, ZoneKind::Text).score() - 1.0).abs() < 1e-9);
        assert!(parts(&title, &other, ZoneKind::Text).score() < LOOK_BELOW);
        let strip = image(1100, 10, bars(0, BLUE));
        assert!(zone_parts(&strip, &strip.rect(), &strip, &strip.rect(), ZoneKind::Viz).is_some());
    }

    fn dashboard() -> (Image, Image, Vec<ZonePair>) {
        let tableau = image(300, 100, |x, y| {
            if x < 150 {
                bars(0, BLUE)(x, y)
            } else {
                [200, 200, 200]
            }
        });
        let app = image(300, 100, |x, y| {
            if x < 150 {
                bars(0, BLUE)(x, y)
            } else if (x / 10 + y / 10) % 2 == 0 {
                [0, 0, 0]
            } else {
                [255, 255, 255]
            }
        });
        let pair = |name: &str, r: Rect| ZonePair {
            name: name.to_owned(),
            tableau: r,
            app: r,
            kind: ZoneKind::Viz,
            marks_only: false,
        };
        let pairs = vec![
            pair("chart", rect(0.0, 0.0, 150.0, 100.0)),
            pair("tiny", rect(10.0, 10.0, 4.0, 4.0)),
            pair("panel", rect(150.0, 0.0, 150.0, 100.0)),
        ];
        (tableau, app, pairs)
    }

    #[test]
    fn the_report_ranks_worst_first_and_flags_zones_to_look_at() {
        let (tableau, app, pairs) = dashboard();
        let report = score(&tableau, &app, &pairs);
        let names: Vec<_> = report.zones.iter().map(|zone| zone.name.as_str()).collect();
        assert_eq!(names, ["panel", "chart", "tiny"]);
        let ranks: Vec<_> = report.zones.iter().map(|zone| zone.rank).collect();
        assert_eq!(ranks, [1, 2, 0]);
        assert!(report.zones[0].look);
        assert!(!report.zones[1].look);
        assert!(report.zones[2].score.is_none() && !report.zones[2].look);
        assert!((report.zones[1].score.unwrap() - 1.0).abs() < 1e-9);
        assert!(report.whole.unwrap() < 1.0);
        let json = serde_json::to_value(&report.zones[0]).unwrap();
        assert_eq!(json["kind"], "viz");
        assert_eq!(json["rank"], 1);
        assert!(json.get("index").is_none());
    }

    #[test]
    fn a_zone_over_a_basemap_is_scored_on_the_marks_renders_or_not_at_all() {
        let (tableau, app, mut pairs) = dashboard();
        // The panel's pages differ (a checkerboard basemap in the app); its marks do not.
        pairs[2].marks_only = true;
        let panel = |report: &SimilarityReport| {
            report
                .zones
                .iter()
                .find(|zone| zone.name == "panel")
                .and_then(|zone| zone.score)
        };
        assert!(panel(&score(&tableau, &tableau, &pairs)).is_none());
        let marks = score_layers(&tableau, &app, Some((&tableau, &tableau)), &pairs);
        assert!((panel(&marks).unwrap() - 1.0).abs() < 1e-9);
        assert!(
            panel(&score_layers(
                &tableau,
                &app,
                Some((&tableau, &app)),
                &pairs
            ))
            .unwrap()
                < 0.7
        );
    }

    #[test]
    fn the_picture_shows_both_sides_and_their_difference_with_ranked_outlines() {
        let (tableau, app, pairs) = dashboard();
        let report = score(&tableau, &app, &pairs);
        let picture = picture(&tableau, &app, &pairs, &report);
        assert_eq!((picture.width, picture.height), (300 * 3 + 24, 100));
        let red = [214, 39, 40, 255];
        let green = [44, 160, 44, 255];
        // The panel (worst) is outlined red on all three panels, the chart green.
        for left in [0, 312, 624] {
            assert_eq!(picture.pixel(left + 299, 50), red, "panel at {left}");
            assert_eq!(picture.pixel(left, 50), green, "chart at {left}");
        }
        // Its rank label (1) sits in its top-left corner.
        assert_eq!(picture.pixel(150, 0), red);
        assert_eq!(picture.pixel(150 + 4, 2), [255, 255, 255, 255]);
        // The difference panel is red where the app's panel is black on Tableau's grey.
        let inside = picture.pixel(624 + 150 + 21, 50);
        assert_eq!(inside[0], 255);
        assert!(inside[1] < 100, "{inside:?}");
        // And a faint grey where the chart matches.
        let same = picture.pixel(624 + 75, 5);
        assert_eq!(same[0], same[1]);
        assert!(same[0] > 180, "{same:?}");
    }

    #[test]
    fn zone_kinds_come_from_the_capture() {
        assert_eq!(ZoneKind::of("title"), Some(ZoneKind::Text));
        assert_eq!(ZoneKind::of("viz"), Some(ZoneKind::Viz));
        assert_eq!(ZoneKind::of("bitmap"), Some(ZoneKind::Image));
        assert_eq!(ZoneKind::of("filter"), Some(ZoneKind::Control));
        assert_eq!(ZoneKind::of("layout-basic"), None);
    }

    #[test]
    fn rectangles_are_clipped_to_the_image() {
        let a = image(50, 50, |_, _| [0, 0, 0]);
        assert_eq!(
            a.clip(&rect(-10.0, 40.0, 30.0, 30.0)),
            Some((0, 40, 20, 50))
        );
        assert_eq!(a.clip(&rect(60.0, 0.0, 10.0, 10.0)), None);
    }

    #[test]
    fn png_round_trips() {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[255, 0, 0, 0, 0, 255]).unwrap();
        }
        let decoded = Image::decode_png(&bytes).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 1));
        assert_eq!(decoded.pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(decoded.pixel(1, 0), [0, 0, 255, 255]);
        assert!(Image::decode_png(b"not a png").is_err());
        let again = Image::decode_png(&decoded.encode_png().unwrap()).unwrap();
        assert_eq!(again, decoded);
    }
}
