import { Fragment, useEffect, useRef, type CSSProperties, type ReactElement, type ReactNode } from 'react';
import { fontStack, PT_TO_PX } from './fonts.js';
import { defaultFormat, plainText, type Formatter } from './format.js';
import { useZoneId, useZoneSize } from './layout.js';
import { registerComponent, type ProbeImageContent, type ProbeKpiContent, type ProbeTextContent, type ProbeTextRun } from './probe.js';

/** Character formatting of a run; unset properties inherit from the block. */
export interface RunStyle {
  readonly bold?: boolean | undefined;
  readonly italic?: boolean | undefined;
  readonly underline?: boolean | undefined;
  readonly fontFamily?: string | undefined;
  /** In points, as Tableau stores it (1pt = 4/3 px). */
  readonly fontSize?: number | undefined;
  readonly color?: string | undefined;
}

/** A run of literal text. A `\n` inside it is a line break. */
export interface TextRun extends RunStyle {
  readonly text: string;
}

/** A placeholder run: the value of `values[value]`, formatted (Tableau's `<Field>` or `<Parameters.X>` in a text object). */
export interface ValueRun extends RunStyle {
  readonly value: string;
  /** Default: the value's type default (text, number, date). */
  readonly format?: Formatter | undefined;
}

export type Run = TextRun | ValueRun;

/**
 * Tableau's style for text the workbook leaves unstyled, by kind of text, as its rendered views show
 * it (default workbook theme; `docs/spikes/oracle-evidence.md`, "Default styles Tableau renders").
 */
export const TEXT_DEFAULTS = {
  /** A text object: `#666666` on 41 of 41 unstyled runs (3 workbooks), 12 px on 29 of 29 (4 workbooks), Tableau Book on 59 of 59. */
  text: { fontFamily: 'Tableau Book', fontSize: 9, color: '#666666' },
  /** A worksheet's title on a dashboard: `#333333` on 22 of 22 unstyled runs (2 workbooks), 20 px on the 2 that set no size (1 workbook), the size a standalone sheet's title always has. */
  worksheetTitle: { fontFamily: 'Tableau Book', fontSize: 15, color: '#333333' },
  /** A legend's title: 12 px Tableau Medium `#333333`. */
  legendTitle: { fontFamily: 'Tableau Medium', fontSize: 9, color: '#333333' },
  /** A tooltip's text: 13 px Tableau Book `#333333`, as the values of Tableau's default tooltip. */
  tooltip: { fontFamily: 'Tableau Book', fontSize: 9.75, color: '#333333' },
} as const satisfies Record<string, RunStyle>;

export interface Paragraph {
  /** Default `left`. */
  readonly align?: 'left' | 'center' | 'right' | undefined;
  readonly runs: readonly Run[];
}

export interface TextBlockProps {
  /** Stable id; the probe reports the block under it. */
  id: string;
  paragraphs: readonly Paragraph[];
  /** Placeholder values by name. A missing value renders as empty text. */
  values?: Readonly<Record<string, unknown>> | undefined;
  /** Style every run starts from. Default a text object's, {@link TEXT_DEFAULTS}`.text`. */
  base?: RunStyle | undefined;
  /** Vertical placement in the zone. Default `top`. */
  verticalAlign?: 'top' | 'middle' | 'bottom' | undefined;
  background?: string | undefined;
  /** Size in pixels; default the enclosing zone's inner size, else the content's size. */
  width?: number | undefined;
  height?: number | undefined;
  className?: string | undefined;
}


function isValueRun(run: Run): run is ValueRun {
  return 'value' in run;
}

function formatValue(value: unknown, format: Formatter | undefined): string {
  if (format) return format.format(value);
  if (typeof value === 'number') return defaultFormat('number').format(value);
  if (value instanceof Date) return defaultFormat('date').format(value);
  return plainText(value);
}

/** The runs of a text block with placeholders filled and styles resolved. */
export function resolveRuns(paragraphs: readonly Paragraph[], values: Readonly<Record<string, unknown>>, base: RunStyle = {}): ProbeTextRun[][] {
  return paragraphs.map((p) =>
    p.runs.map((run) => ({
      text: isValueRun(run) ? formatValue(values[run.value], run.format) : run.text,
      bold: run.bold ?? base.bold ?? false,
      italic: run.italic ?? base.italic ?? false,
      underline: run.underline ?? base.underline ?? false,
      fontFamily: run.fontFamily ?? base.fontFamily ?? null,
      fontSize: run.fontSize ?? base.fontSize ?? null,
      color: run.color ?? base.color ?? null,
    })),
  );
}

/** What the probe reports for resolved runs. */
export function textContent(resolved: ProbeTextRun[][]): ProbeTextContent {
  return { text: resolved.map((p) => p.map((r) => r.text).join('')).join('\n'), runs: resolved.flat() };
}

function runStyle(r: ProbeTextRun): CSSProperties {
  const s: CSSProperties = {};
  if (r.bold) s.fontWeight = 'bold';
  if (r.italic) s.fontStyle = 'italic';
  if (r.underline) s.textDecoration = 'underline';
  if (r.fontFamily !== null) s.fontFamily = fontStack(r.fontFamily);
  if (r.fontSize !== null) s.fontSize = r.fontSize * PT_TO_PX;
  if (r.color !== null) s.color = r.color;
  return s;
}

function withBreaks(text: string): ReactNode[] {
  const out: ReactNode[] = [];
  text.split('\n').forEach((line, i) => {
    if (i > 0) out.push(<br key={`br${i}`} />);
    out.push(line);
  });
  return out;
}

interface TextBlockViewProps extends Omit<TextBlockProps, 'id' | 'values' | 'base'> {
  base: RunStyle;
  resolved: ProbeTextRun[][];
  innerRef?: React.Ref<HTMLDivElement> | undefined;
  dataAttrs?: Readonly<Record<string, string>> | undefined;
}

/** The block's own style: the base run style, paragraphs stacked. */
function blockStyle(base: RunStyle): CSSProperties {
  return {
    display: 'flex',
    flexDirection: 'column',
    boxSizing: 'border-box',
    overflow: 'hidden',
    fontFamily: fontStack(base.fontFamily),
    fontSize: (base.fontSize ?? TEXT_DEFAULTS.text.fontSize) * PT_TO_PX,
    color: base.color ?? TEXT_DEFAULTS.text.color,
    lineHeight: 1.25,
  };
}

function paragraphViews(paragraphs: readonly Paragraph[], resolved: ProbeTextRun[][]): ReactNode {
  return resolved.map((runs, i) => (
    <div key={i} style={{ textAlign: paragraphs[i]?.align ?? 'left', minHeight: '1.25em' }}>
      {runs.map((r, k) => (
        <span key={k} style={runStyle(r)}>
          {withBreaks(r.text)}
        </span>
      ))}
    </div>
  ));
}

/** Renders resolved runs; shared by {@link TextBlock} and {@link KpiCard}. */
function TextBlockView({ paragraphs, resolved, base, verticalAlign, background, width, height, className, innerRef, dataAttrs }: TextBlockViewProps): ReactElement {
  const zoneSize = useZoneSize();
  const w = width ?? zoneSize?.width;
  const h = height ?? zoneSize?.height;
  const style = blockStyle(base);
  style.justifyContent = verticalAlign === 'middle' ? 'center' : verticalAlign === 'bottom' ? 'flex-end' : 'flex-start';
  if (w !== undefined) style.width = w;
  if (h !== undefined) style.height = h;
  if (background !== undefined) style.background = background;
  return (
    <div ref={innerRef} className={className} style={style} {...dataAttrs}>
      {paragraphViews(paragraphs, resolved)}
    </div>
  );
}

/** A chart's title: its paragraphs in the text block's base style, as tall as its lines. */
export function TitleView({ paragraphs, resolved, innerRef }: { paragraphs: readonly Paragraph[]; resolved: ProbeTextRun[][]; innerRef: React.Ref<HTMLDivElement> }): ReactElement {
  return (
    <div ref={innerRef} style={blockStyle(TEXT_DEFAULTS.worksheetTitle)} data-rfm-chart-title="">
      {paragraphViews(paragraphs, resolved)}
    </div>
  );
}

/** Paragraphs of literal runs over `base`, for a title drawn inside another component (a legend's). */
export function TitleParagraphs({ paragraphs, base }: { paragraphs: readonly Paragraph[]; base: RunStyle }): ReactElement {
  return <>{paragraphViews(paragraphs, resolveRuns(paragraphs, {}, base))}</>;
}

/** A line of resolved runs. */
export interface StyledLine {
  readonly align?: 'left' | 'center' | 'right' | undefined;
  readonly runs: ProbeTextRun[];
}

function tabbed(line: StyledLine): boolean {
  return line.runs.some((r) => r.text.includes('\t'));
}

/** A tabbed line's columns: the runs between its tabs. */
function columnsOf(runs: readonly ProbeTextRun[]): ProbeTextRun[][] {
  const columns: ProbeTextRun[][] = [[]];
  for (const r of runs) {
    r.text.split('\t').forEach((piece, k) => {
      if (k > 0) columns.push([]);
      if (piece !== '') columns[columns.length - 1]!.push({ ...r, text: piece });
    });
  }
  return columns;
}

/** The space between two columns: Tableau's page draws a cell holding one 12 px space; the padding is the library's. */
const GUTTER_STYLE: CSSProperties = { padding: '0 2px', fontSize: 12 };
const CELL_STYLE: CSSProperties = { padding: 0, verticalAlign: 'top' };

/**
 * Lines with tabs, as Tableau's page draws them: a table whose rows are the lines and whose cells are
 * the text between tabs, a gutter cell between each two, so that columns align from line to line. An
 * empty line between two tabbed lines stays in the table.
 */
function TabbedLines({ lines }: { lines: readonly StyledLine[] }): ReactElement {
  const rows = lines.map((l) => columnsOf(l.runs));
  const span = Math.max(...rows.map((r) => r.length)) * 2 - 1;
  return (
    <table style={{ borderCollapse: 'collapse', borderSpacing: 0 }}>
      <tbody>
        {rows.map((columns, i) =>
          tabbed(lines[i]!) ? (
            <tr key={i} style={{ textAlign: lines[i]!.align ?? 'left' }}>
              {columns.flatMap((runs, k) => [
                ...(k > 0
                  ? [
                      <td key={`g${k}`} style={GUTTER_STYLE}>
                        {' '}
                      </td>,
                    ]
                  : []),
                <td key={`c${k}`} style={CELL_STYLE}>
                  {runs.map((r, n) => (
                    <span key={n} style={runStyle(r)}>
                      {withBreaks(r.text)}
                    </span>
                  ))}
                </td>,
              ])}
            </tr>
          ) : (
            <tr key={i}>
              <td colSpan={span} style={{ ...CELL_STYLE, height: '1.25em' }} />
            </tr>
          ),
        )}
      </tbody>
    </table>
  );
}

/** Groups lines into runs of tabbed lines (with the empty lines between two of them) and other lines. */
function lineGroups(lines: readonly StyledLine[]): { tabbed: boolean; lines: StyledLine[] }[] {
  const kinds = lines.map((l) => (tabbed(l) ? 'tabbed' : l.runs.every((r) => r.text === '') ? 'empty' : 'other'));
  const groups: { tabbed: boolean; lines: StyledLine[] }[] = [];
  lines.forEach((line, i) => {
    const next = kinds.slice(i + 1).find((k) => k !== 'empty');
    const inTable = kinds[i] === 'tabbed' || (kinds[i] === 'empty' && groups.at(-1)?.tabbed === true && next === 'tabbed');
    const last = groups.at(-1);
    if (last?.tabbed === inTable) last.lines.push(line);
    else groups.push({ tabbed: inTable, lines: [line] });
  });
  return groups;
}

/** Lines of resolved runs in a tooltip's base style; a chart's tooltip draws its text with it. Lines with tabs are drawn in aligned columns. */
export function StyledLines({ lines }: { lines: readonly StyledLine[] }): ReactElement {
  return (
    <div style={blockStyle(TEXT_DEFAULTS.tooltip)}>
      {lineGroups(lines).map((g, i) =>
        g.tabbed ? (
          <TabbedLines key={i} lines={g.lines} />
        ) : (
          <Fragment key={i}>
            {paragraphViews(
              g.lines.map((l) => ({ align: l.align, runs: [] })),
              g.lines.map((l) => l.runs),
            )}
          </Fragment>
        ),
      )}
    </div>
  );
}

/** Formatted text as a Tableau text object stores it: paragraphs of styled runs, with placeholders filled from `values`. */
export function TextBlock(props: TextBlockProps): ReactElement {
  const { id, paragraphs, values = {}, base = TEXT_DEFAULTS.text } = props;
  const zone = useZoneId();
  const ref = useRef<HTMLDivElement>(null);
  const resolved = resolveRuns(paragraphs, values, base);
  const content = useRef<ProbeTextContent>(textContent(resolved));
  content.current = textContent(resolved);
  useEffect(() => registerComponent('text', id, zone, () => ref.current, () => content.current), [id, zone]);
  return <TextBlockView {...props} base={base} resolved={resolved} innerRef={ref} dataAttrs={{ 'data-rfm-text': id }} />;
}

export interface ImageZoneProps {
  /** Stable id; the probe reports the image under it. */
  id: string;
  src: string;
  alt: string;
  /** `fit`: scaled to fit, aspect kept (Tableau's "Fit Image"); `stretch`: fills the zone; `none`: natural size. Default `fit`. */
  fit?: 'fit' | 'stretch' | 'none' | undefined;
  /** Centred in the zone (Tableau's "Center Image"); otherwise at the top left. Default false. */
  center?: boolean | undefined;
  /** Where to place the image within its zone. Takes precedence over `center`. */
  alignment?: 'topLeft' | 'topRight' | 'center' | 'bottomLeft' | 'bottomRight' | undefined;
  width?: number | undefined;
  height?: number | undefined;
  className?: string | undefined;
}

// The first signature is the published one; the implementation also reads `alignment`.
/** An image placed as Tableau's image objects are: fitted, stretched or at its natural size, centred or at the top left. */
export function ImageZone({ id, src, alt, fit, center, width, height, className }: ImageZoneProps): ReactElement;
export function ImageZone({ id, src, alt, fit = 'fit', center = false, alignment, width, height, className }: ImageZoneProps): ReactElement {
  const zone = useZoneId();
  const zoneSize = useZoneSize();
  const ref = useRef<HTMLDivElement>(null);
  const aligned = alignment ?? (center ? 'center' : 'topLeft');
  const centered = aligned === 'center';
  const content = useRef<ProbeImageContent>({ src, alt, fit, center: centered });
  content.current = { src, alt, fit, center: centered };
  useEffect(() => registerComponent('image', id, zone, () => ref.current, () => content.current), [id, zone]);
  const w = width ?? zoneSize?.width;
  const h = height ?? zoneSize?.height;
  const box: CSSProperties = { overflow: 'hidden', position: 'relative' };
  if (w !== undefined) box.width = w;
  if (h !== undefined) box.height = h;
  const horizontal = aligned.endsWith('Right') ? 'right' : 'left';
  const vertical = aligned.startsWith('bottom') ? 'bottom' : 'top';
  const img: CSSProperties = { display: 'block', objectPosition: centered ? 'center' : `${horizontal} ${vertical}` };
  if (fit === 'none') {
    if (centered) Object.assign(img, { position: 'absolute', left: '50%', top: '50%', transform: 'translate(-50%, -50%)' });
    else if (aligned !== 'topLeft') Object.assign(img, { position: 'absolute', [horizontal]: 0, [vertical]: 0 });
  } else {
    Object.assign(img, { width: '100%', height: '100%', objectFit: fit === 'fit' ? 'contain' : 'fill' });
  }
  return (
    <div ref={ref} className={className} style={box} data-rfm-image={id}>
      <img src={src} alt={alt} style={img} />
    </div>
  );
}

export interface KpiCardProps {
  /** Stable id; the probe reports the card under it. */
  id: string;
  label: string;
  /** The big number (or any value). `null` shows the format's empty text. */
  value: unknown;
  /** Default: the value's type default. */
  format?: Formatter | undefined;
  /** A second, smaller value under the big one. */
  secondary?: { readonly label: string; readonly value: unknown; readonly format?: Formatter | undefined } | undefined;
  /** Default `left`. */
  align?: 'left' | 'center' | 'right' | undefined;
  /** Big number size in points. Default: 40% of the card height in px, converted, at most 36pt. */
  valueSize?: number | undefined;
  /** Big number color. Default `#1a1a1a`. */
  color?: string | undefined;
  background?: string | undefined;
  width?: number | undefined;
  height?: number | undefined;
  className?: string | undefined;
}

/** A big number with a label and an optional secondary value; a composite of text runs. */
export function KpiCard(props: KpiCardProps): ReactElement {
  const { id, label, value, format, secondary, align = 'left', color = '#1a1a1a', background, width, height, className } = props;
  const zone = useZoneId();
  const zoneSize = useZoneSize();
  const ref = useRef<HTMLDivElement>(null);
  const h = height ?? zoneSize?.height ?? 120;
  const valueSize = props.valueSize ?? Math.min(36, Math.round(((h * 0.4) / PT_TO_PX) * 10) / 10);
  const paragraphs: Paragraph[] = [
    { align, runs: [{ text: label, fontSize: 10, color: '#595959' }] },
    { align, runs: [{ value: 'value', format, fontSize: valueSize, bold: true, color }] },
  ];
  if (secondary) {
    paragraphs.push({ align, runs: [{ text: `${secondary.label}: `, fontSize: 10, color: '#595959' }, { value: 'secondary', format: secondary.format, fontSize: 10, bold: true, color: '#333333' }] });
  }
  const values = { value, secondary: secondary?.value };
  const resolved = resolveRuns(paragraphs, values);
  const kpi: ProbeKpiContent = {
    label,
    value: resolved[1]?.[0]?.text ?? '',
    secondary: secondary ? { label: secondary.label, value: resolved[2]?.[1]?.text ?? '' } : null,
  };
  const content = useRef(kpi);
  content.current = kpi;
  useEffect(() => registerComponent('kpi', id, zone, () => ref.current, () => content.current), [id, zone]);
  return (
    <TextBlockView
      paragraphs={paragraphs}
      base={TEXT_DEFAULTS.text}
      resolved={resolved}
      verticalAlign="middle"
      background={background}
      width={width}
      height={height ?? zoneSize?.height}
      className={className}
      innerRef={ref}
      dataAttrs={{ 'data-rfm-kpi': id }}
    />
  );
}
