// Font families as Tableau names them, and how the library asks the browser for them. The faces
// that draw them are declared by the app (`theme/fonts.css`, written from `fonts/faces.json`).
//
// Tableau serves each of its families as a single face at normal weight ("Tableau Semibold" is a
// family, not a weight of one) and asks for `bold` on a bold run, which the browser then emboldens.
// The library asks the same way, and the app declares its substitutes the same way, so a run is
// drawn as Tableau draws it.

/** The family a run takes when neither it nor its block names one: Tableau's text face. */
export const DEFAULT_FAMILY = 'Tableau Book';

/** Pixels in a point. Tableau states font sizes in points; the browser and Vega draw in pixels. */
export const PT_TO_PX = 4 / 3;

const SERIF = new Set(['georgia', 'times new roman', 'times', 'cambria', 'garamond', 'book antiqua', 'palatino linotype', 'constantia']);
const MONOSPACE = new Set(['courier new', 'courier', 'consolas', 'lucida console']);

/** The CSS font stack for a family: the family itself, then the generic family it belongs to. */
export function fontStack(family: string | null | undefined): string {
  const name = family ?? DEFAULT_FAMILY;
  const key = name.toLowerCase();
  const generic = SERIF.has(key) ? 'serif' : MONOSPACE.has(key) ? 'monospace' : 'sans-serif';
  return `${/^[\w-]+$/.test(name) ? name : `"${name.replace(/["\\]/g, '\\$&')}"`}, ${generic}`;
}

// A chart is laid out with its text measured: Vega sizes an axis by the width of its labels and
// places titles and label runs by theirs, on a canvas, once, when the chart is laid out. A canvas
// measures with the face loaded at that moment and does not wait for a declared one, so a chart
// laid out before the app's faces arrive would keep the fallback's widths after they do, and the
// same app would render two ways. Charts are therefore laid out once the faces the document
// declares have loaded.

/** How long a chart waits for the document's faces before it is laid out with the fallback. */
export const FONT_WAIT_MS = 3000;

/** The document's faces at the end of the wait. */
export interface FontsReady {
  /** The families with a face that had not loaded (it failed, or was still loading), sorted. */
  readonly missing: readonly string[];
  /**
   * Settles once the faces still loading at the end of the wait have loaded or failed: with the
   * families still missing then, or with null when none of them loaded. Null when none was loading.
   */
  readonly late: Promise<readonly string[] | null> | null;
}

/**
 * Loads every face the document declares and resolves when all have loaded or failed, or after
 * `waitMs`. Resolves at once where there is no font loading API (Node, jsdom).
 */
export async function fontsReady(waitMs = FONT_WAIT_MS): Promise<FontsReady> {
  const set = typeof document === 'undefined' ? undefined : (document as { fonts?: FontFaceSet }).fonts;
  if (set === undefined) return { missing: [], late: null };
  const faces: FontFace[] = [];
  set.forEach((face) => faces.push(face));
  const loads = Promise.allSettled(faces.map((face) => face.load()));
  let timer: ReturnType<typeof setTimeout> | undefined;
  await Promise.race([loads, new Promise((resolve) => (timer = setTimeout(resolve, waitMs)))]);
  clearTimeout(timer);
  const missing = missingFamilies(faces);
  if (!faces.some((face) => face.status === 'loading')) return { missing, late: null };
  const late = loads.then(() => {
    const still = missingFamilies(faces);
    return still.length < missing.length ? still : null;
  });
  return { missing, late };
}

/** The chart warning for a layout made without the faces of `missing`. */
export function fontWarning(missing: readonly string[], waitMs = FONT_WAIT_MS): string {
  return `fonts failed to load or not loaded within ${waitMs} ms, text measured with the fallback: ${missing.join(', ')}`;
}

/**
 * Lays a chart out once the document's faces are ready ({@link fontsReady}): `draw`, with the
 * families that were not; and when some were still loading then, as soon as they arrive,
 * `redrawing` (synchronously, so that the chart withdraws its first layout from the probe before
 * anything reads it) and `draw` again. Stops once `live` says the chart is gone.
 */
export async function drawWithFonts(draw: (missing: readonly string[]) => Promise<void>, redrawing: () => void, live: () => boolean): Promise<void> {
  const fonts = await fontsReady();
  if (!live()) return;
  await draw(fonts.missing);
  const missing = fonts.late === null ? null : await fonts.late;
  if (missing === null || !live()) return;
  redrawing();
  await draw(missing);
}

function missingFamilies(faces: readonly FontFace[]): string[] {
  const families = faces.filter((face) => face.status !== 'loaded').map((face) => face.family.replace(/^(["'])(.*)\1$/, '$2'));
  return [...new Set(families)].sort();
}