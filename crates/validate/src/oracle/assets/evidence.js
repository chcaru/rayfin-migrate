// The oracle's evidence reader: runs inside Tableau's own frame (the view's document, not the
// host page) and reads what Tableau rendered for the sheet on screen, from its DOM and canvases.
//
// The harness evaluates this file in the frame, which defines `window.__rfmEvidence`, then calls
// its functions with `Runtime.evaluate`. Every function returns plain JSON. `read` never throws:
// each section it returns is either `{ status: 'captured', value }` or
// `{ status: 'failed', value: { reason, message } }`, so that one section Tableau renders
// differently does not hide the others.
//
// What this relies on (Tableau's DOM, observed on Tableau Public; none of it is a public API):
// - every dashboard zone is a `.tab-zone` element with `id="tabZoneId<N>"`, where N is the
//   Embedding API's dashboard object id, and a `tabZone-<kind>` class;
// - formatted text (text objects, titles, legend and filter titles, tooltips) is spans with
//   inline styles inside one block element per line;
// - axis tick labels, axis titles and headers are DOM text; marks are drawn on canvases;
// - a zone's custom shape images are in Tableau's application model (`tab.ApplicationModel`),
//   found by the data's own names (`zonesModel`, `markShapeList`), not by the minified path.
(() => {
  if (window.__rfmEvidence) return;

  // ---- small helpers -----------------------------------------------------------------------

  function section(read) {
    try {
      return { status: 'captured', value: read() };
    } catch (error) {
      return {
        status: 'failed',
        value: { reason: 'invalidResult', message: String((error && error.message) || error) },
      };
    }
  }

  function round(n) {
    return Math.round(n * 100) / 100;
  }

  function hex(css) {
    const m = /rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:[,\s/]+([\d.]+))?/.exec(css || '');
    if (!m) return null;
    if (m[4] !== undefined && Number(m[4]) === 0) return null;
    return '#' + [m[1], m[2], m[3]].map((c) => Math.round(Number(c)).toString(16).padStart(2, '0')).join('');
  }

  function rgbHex(r, g, b) {
    return '#' + [r, g, b].map((c) => c.toString(16).padStart(2, '0')).join('');
  }

  function visible(element) {
    const r = element.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const style = getComputedStyle(element);
    return style.visibility !== 'hidden' && style.display !== 'none';
  }

  function zoneOf(element) {
    const zone = element.closest('.tab-zone');
    const m = zone && /^tabZoneId(\d+)$/.exec(zone.id);
    return m ? Number(m[1]) : null;
  }

  function kindOf(zone) {
    const cls = [...zone.classList].find((c) => c.startsWith('tabZone-'));
    return cls ? cls.slice('tabZone-'.length) : 'unknown';
  }

  // The rendered sheet's rectangle: the union of every visible zone. Every other rectangle is
  // relative to its top-left corner, like the Embedding API's dashboard object positions.
  function bounds() {
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    for (const zone of document.querySelectorAll('.tab-zone')) {
      const r = zone.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) continue;
      x0 = Math.min(x0, r.left); y0 = Math.min(y0, r.top);
      x1 = Math.max(x1, r.right); y1 = Math.max(y1, r.bottom);
    }
    if (x0 === Infinity) return null;
    return { x: round(x0), y: round(y0), width: round(x1 - x0), height: round(y1 - y0) };
  }

  function relative(element, origin) {
    const r = element.getBoundingClientRect();
    return { x: round(r.left - origin.x), y: round(r.top - origin.y), width: round(r.width), height: round(r.height) };
  }

  // Tableau names the weight in the family ("Tableau Bold"); CSS font-weight stays 400.
  function weight(family, cssWeight) {
    if (/semi-?bold/i.test(family)) return 600;
    if (/bold/i.test(family)) return 700;
    if (/medium/i.test(family)) return 500;
    if (/light/i.test(family)) return 300;
    if (cssWeight === 'bold') return 700;
    const n = parseInt(cssWeight, 10);
    return Number.isFinite(n) ? n : 400;
  }

  function firstFamily(css) {
    return (css || '').split(',')[0].trim().replace(/^["']|["']$/g, '');
  }

  // ---- formatted text ----------------------------------------------------------------------

  const BLOCK = 'div, p, li, tr, h1, h2, h3, h4, h5, h6';
  const VIZ_IN_TOOLTIP = '[data-tableau="VizInTooltip"]';

  // Formatted text as lines of styled runs. A line is one block element (or one `<br>`-separated
  // part of it); a run is one text node with the computed style of its element. Table cells
  // (tooltips lay out "label: value" lines as tables) are numbered in `cell`.
  // `found.vizLine` receives the index of the line at which a viz in the tooltip sits, when
  // `root` holds one: it has no text, so the blank lines above it are kept as inner lines.
  function rich(root, found = {}) {
    const lines = [];
    let line = null;
    let container = null;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        const element = node.nodeType === 1 ? node : node.parentElement;
        if (element && element.closest('.sr-only, script, style, svg')) return NodeFilter.FILTER_REJECT;
        return NodeFilter.FILTER_ACCEPT;
      },
    });
    const open = (block) => {
      const align = block ? getComputedStyle(block).textAlign : null;
      line = { align: align || null, runs: [] };
      lines.push(line);
      container = block;
    };
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (node.nodeType === 1) {
        if (node.matches(VIZ_IN_TOOLTIP) && found.vizLine === undefined) found.vizLine = lines.length;
        if (node.tagName === 'BR') {
          const block = node.parentElement.closest(BLOCK);
          if (!line || block !== container) open(block);
          else if (line.runs.length) open(block);
          else line.breaks = (line.breaks || 0) + 1;
        }
        continue;
      }
      const text = node.nodeValue.replace(/\u00a0/g, ' ');
      if (!text) continue;
      const element = node.parentElement;
      const block = element.closest(BLOCK);
      if (!line || block !== container) open(block && root.contains(block) ? block : root);
      const style = getComputedStyle(element);
      const family = firstFamily(style.fontFamily);
      const cell = element.closest('td');
      (line.nodes = line.nodes || []).push(node);
      line.runs.push({
        text,
        fontFamily: family,
        fontSizePx: round(parseFloat(style.fontSize)),
        fontWeight: weight(family, style.fontWeight),
        italic: style.fontStyle === 'italic' || style.fontStyle === 'oblique',
        underline: (style.textDecorationLine || '').includes('underline'),
        color: hex(style.color) || '#000000',
        cell: cell && root.contains(cell) ? cell.cellIndex : null,
      });
    }
    for (const l of lines) delete l.breaks;
    // Drop empty trailing lines; keep inner empty lines (they are vertical spacing).
    const keep = found.vizLine || 0;
    while (lines.length > keep && !lines[lines.length - 1].runs.length) lines.pop();
    for (const l of lines) {
      const r = rowsOf(l.nodes || []);
      if (r) l.rows = r;
      delete l.nodes;
    }
    return lines;
  }

  // How many rows of text a line's text nodes take on screen: the distinct line boxes of their
  // client rectangles, told apart by vertical centre. More than one when the line wraps.
  function rowsOf(nodes) {
    const rects = [];
    for (const node of nodes) {
      const range = document.createRange();
      range.selectNodeContents(node);
      for (const r of range.getClientRects()) if (r.width > 0 && r.height > 0) rects.push(r);
    }
    if (!rects.length) return 0;
    rects.sort((a, b) => a.top + a.height / 2 - (b.top + b.height / 2));
    let rows = 0, bottom = -Infinity;
    for (const r of rects) {
      const centre = r.top + r.height / 2;
      if (centre > bottom) { rows++; bottom = r.bottom; } else bottom = Math.max(bottom, r.bottom);
    }
    return rows;
  }

  function plain(root) {
    return rich(root)
      .map((l) => l.runs.map((r) => r.text).join(''))
      .join('\n')
      .trim();
  }

  function texts(origin) {
    const out = [];
    const push = (role, zone, element, shown) => {
      if (zone === null) return;
      out.push({ zone, role, shown, rect: shown ? relative(element, origin) : null, lines: shown ? rich(element) : [] });
    };
    for (const zone of document.querySelectorAll('.tab-zone.tabZone-text, .tab-zone.tabZone-title')) {
      const region = zone.querySelector('.tab-textRegion-content') || zone;
      push(kindOf(zone) === 'title' ? 'dashboardTitle' : 'text', zoneOf(zone), region, visible(zone));
    }
    for (const title of document.querySelectorAll('.tab-tvTitle')) {
      const region = title.querySelector('.tab-textRegion-content');
      push('worksheetTitle', zoneOf(title), region || title, !!region && visible(title));
    }
    for (const title of document.querySelectorAll('.tabLegendTitle')) {
      push('legendTitle', zoneOf(title), title, visible(title));
    }
    for (const title of document.querySelectorAll('.FilterTitle, .ParamTitle, .QFTitle')) {
      push('controlTitle', zoneOf(title), title, visible(title));
    }
    return out;
  }

  // ---- legends -----------------------------------------------------------------------------

  function rampStops(canvas) {
    const w = canvas.width, h = canvas.height;
    if (!w || !h) return [];
    const data = canvas.getContext('2d').getImageData(0, Math.floor(h / 2), w, 1).data;
    const opaque = [];
    for (let x = 0; x < w; x++) if (data[x * 4 + 3] > 200) opaque.push(x);
    if (!opaque.length) return [];
    const first = opaque[0], last = opaque[opaque.length - 1];
    return [0, 0.25, 0.5, 0.75, 1].map((t) => {
      const x = Math.round(first + (last - first) * t);
      return rgbHex(data[x * 4], data[x * 4 + 1], data[x * 4 + 2]);
    });
  }

  function legends() {
    const out = [];
    for (const panel of document.querySelectorAll('.tabLegendPanel')) {
      const zoneElement = panel.closest('.tab-zone');
      const zone = zoneOf(panel);
      if (zone === null || !visible(panel)) continue;
      const source = panel.querySelector('[id^="tableau_base_legend_"]') || (panel.id.startsWith('tableau_base_legend_') ? panel : null);
      const title = panel.querySelector('.tabLegendTitle');
      const legend = {
        zone,
        kind: kindOf(zoneElement),
        sourceId: source ? source.id : null,
        title: title ? plain(title) : null,
      };
      const ramp = panel.querySelector('.tabLegendRampAndLabels');
      const items = [...panel.querySelectorAll('.tabLegendItem')];
      if (ramp) {
        const min = ramp.querySelector('.tabLegendMinLabel');
        const max = ramp.querySelector('.tabLegendMaxLabel');
        const canvas = ramp.querySelector('canvas');
        legend.content = {
          type: 'quantitative',
          minLabel: min ? min.textContent.trim() : null,
          maxLabel: max ? max.textContent.trim() : null,
          centerMark: !!ramp.querySelector('.tabLegendCenterMark'),
          description: ramp.getAttribute('aria-label'),
          stops: canvas ? rampStops(canvas) : [],
        };
      } else if (items.length) {
        const holder = panel.querySelector('.tabLegendContentHolder') || panel;
        legend.content = {
          type: 'categorical',
          // A legend that grew after a filter change keeps spare item elements with no label and no
          // swatch colour; they are not entries.
          entries: items.map((item) => {
            const swatch = item.querySelector('.tabLegendItemSwatch');
            const label = item.querySelector('.tabLegendItemLabel');
            const fromId = swatch && /^rgba?\(/.test(swatch.id) ? hex(swatch.id) : null;
            return {
              label: label ? label.textContent.replace(/\u00a0/g, ' ').trim() : item.textContent.trim(),
              color: fromId || (swatch ? hex(getComputedStyle(swatch).backgroundColor) : null),
              image: !!(swatch && swatch.querySelector('img, svg, canvas')),
              selected: item.getAttribute('aria-selected') === 'true',
            };
          }).filter((entry) => entry.label !== '' || entry.color !== null || entry.image),
          // A legend that scrolls may not have every entry in the DOM.
          scrollable: holder.scrollHeight > holder.clientHeight + 1 || visible(panel.querySelector('.tabCatLegendScroll') || document.createElement('i')),
        };
      } else {
        legend.content = { type: 'unknown', classes: [...panel.querySelectorAll('[class]')].slice(0, 12).map((e) => String(e.className)) };
      }
      out.push(legend);
    }
    return out;
  }

  // ---- filter and parameter controls -------------------------------------------------------

  // Tableau draws a categorical filter as `.CategoricalFilter` (a drop-down `.tabComboBox`, a list
  // of `.FIItem`s, or a single-value slider whose readout is `.sliderText`), a range of numbers or
  // dates as `.QuantitativeFilter` (its bounds in `.QFReadout .readoutText`, each with a text box
  // that only opens for editing), and a parameter as `.ParameterControl`. A categorical filter's
  // search box (`.SmallSearch`) is in the DOM before it is opened, and so is its search button
  // (`.CFSearchButton`), hidden with `.CFButtonHide` when the filter offers no search. Those text
  // boxes are not the control's own text box. A type-in parameter's own box is a `textarea` that
  // Tableau also marks `role="searchbox"`, so the role does not tell them apart: the containers do.
  // A relative-date filter (`.RelativeDateFilter`) is a drop-down button that names the period
  // ("Last 3 months"); the dates it spans are only in its picker's preview (`.preview`), which is
  // on the page when the picker is shown inline and otherwise only once the button is opened.
  const EDIT_BOXES = '.SmallSearch, .QFReadout';
  const TITLES = '.FilterTitle, .ParamTitle, .QFTitle';
  const READOUTS = '.sliderText, .QFReadout .readoutText';

  // A categorical filter's domain as its widget holds it: one tuple per member in the order the
  // control lists them, `{ s: selected, t: [{ t: type, v: value }] }`, with a Null member's value
  // `null`. "(All)" is not a member. The widget is Tableau's (a Dojo widget found by the
  // control's `widgetid`); null when it, or a single-column domain, cannot be found.
  function domainOf(zoneElement) {
    const element = zoneElement.querySelector('.CategoricalFilter[widgetid]');
    const registry = window.dijit;
    if (!element || !registry || typeof registry.byId !== 'function') return null;
    let tuples;
    try {
      tuples = registry.byId(element.getAttribute('widgetid'))?.oFilter?.table?.tuples;
    } catch {
      return null;
    }
    if (!Array.isArray(tuples)) return null;
    const out = [];
    for (const tuple of tuples) {
      if (!tuple || !Array.isArray(tuple.t) || tuple.t.length !== 1) return null;
      const value = nativeOf(tuple.t[0]);
      if (value === undefined) return null;
      out.push({ value, selected: tuple.s === true });
    }
    return out;
  }

  // A domain cell's value as the capture writes native values (see `NativeValue`).
  function nativeOf(cell) {
    const v = cell ? cell.v : undefined;
    if (v === null || typeof v === 'boolean') return v;
    if (typeof v === 'number') return Number.isFinite(v) ? v : { nonFinite: String(v) };
    if (typeof v !== 'string') return undefined;
    if (cell.t !== 's' && /^\d{4}-\d{2}-\d{2}$/.test(v)) return { date: v };
    if (cell.t !== 's' && /^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(\.\d+)?$/.test(v)) return { dateTime: v.replace(' ', 'T') };
    return v;
  }

  // A list or drop-down item as displayed: its label, whether it is selected, and whether it is
  // the "(All)" entry (which Tableau marks `.all-item`).
  function memberOf(item) {
    const box = item.querySelector('input') || (item.tagName === 'INPUT' ? item : null);
    const checked = box ? box.checked : item.getAttribute('aria-checked') === 'true' || item.getAttribute('aria-selected') === 'true';
    const label = item.querySelector('.FIText, [class*="Label"], label') || item;
    const member = { label: label.textContent.replace(/\u00a0/g, ' ').trim(), selected: !!checked };
    if (item.classList.contains('all-item')) member.all = true;
    return member;
  }

  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

  // A drop-down filter lists its members only while it is open. Opens the one in `zone`, reads
  // its list in displayed order (scrolling a long list, whose items Tableau renders in tiles as
  // they come into view), then closes it without choosing anything and checks the control
  // still shows what it showed. Resolves to `{ members, complete }` or `{ error }`; `{}` when
  // the zone has no drop-down list (a relative-date filter's picker is not one).
  async function listMembers({ zone }) {
    const zoneElement = document.getElementById('tabZoneId' + zone);
    const combo = zoneElement && zoneElement.querySelector('.tabComboBox');
    if (!combo) return {};
    const shown = combo.textContent.trim();
    const before = new Set(document.body.children);
    const r = combo.getBoundingClientRect();
    const at = { bubbles: true, cancelable: true, button: 0, clientX: r.x + Math.min(8, r.width / 2), clientY: r.y + r.height / 2 };
    for (const type of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click']) {
      combo.dispatchEvent(type.startsWith('pointer') ? new PointerEvent(type, at) : new MouseEvent(type, at));
    }
    const popup = () => [...document.body.children].find((c) => !before.has(c) && (c.matches('[role="listbox"]') || c.querySelector('[role="option"]')));
    let list = null;
    for (let waited = 0; waited < 4000 && !list; waited += 100) {
      await sleep(100);
      list = popup();
      if (list && !list.querySelector('.FIItem')) list = null;
    }
    const result = list ? await readPopup(list) : { error: 'the drop-down did not open' };
    // Close it as a user dismisses a menu: Escape, then a click on the glass Tableau lays
    // over the page while a menu is open.
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', keyCode: 27, bubbles: true }));
    for (const glass of [...document.body.children].filter((c) => !before.has(c) && c.classList.contains('tab-glass'))) {
      for (const type of ['mousedown', 'mouseup', 'click']) glass.dispatchEvent(new MouseEvent(type, { bubbles: true }));
    }
    for (let waited = 0; waited < 3000 && popup(); waited += 100) await sleep(100);
    if (popup()) return { error: 'the drop-down did not close' };
    if (combo.textContent.trim() !== shown) return { error: 'the drop-down shows another value after closing' };
    return result;
  }

  // The items of an open drop-down list, in order. A long list renders only the tiles in view,
  // so the list is scrolled a page at a time; each item is keyed by its tile's offset and its
  // place in the tile, which also orders them.
  async function readPopup(list) {
    const scroller = list.querySelector('.CFInnerContainer') || list;
    const seen = new Map();
    const collect = () => {
      const counts = new Map();
      for (const item of list.querySelectorAll('.FIItem')) {
        const tile = item.closest('.tile');
        const top = tile ? parseFloat(tile.style.top) || 0 : 0;
        const i = counts.get(tile) || 0;
        counts.set(tile, i + 1);
        seen.set(top * 100000 + i, memberOf(item));
      }
    };
    collect();
    const start = scroller.scrollTop;
    let complete = scroller.scrollHeight <= scroller.clientHeight + 1;
    for (let pages = 0; !complete && pages < 200; pages++) {
      scroller.scrollTop += Math.max(1, scroller.clientHeight - 4);
      await sleep(150);
      collect();
      complete = scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 1;
    }
    if (complete) {
      await sleep(150);
      collect();
    }
    scroller.scrollTop = start;
    const members = [...seen.entries()].sort((a, b) => a[0] - b[0]).map((entry) => entry[1]);
    return { members, complete };
  }

  function controls() {
    const out = [];
    for (const zoneElement of document.querySelectorAll('.tab-zone.tabZone-filter, .tab-zone.tabZone-paramctrl')) {
      const zone = zoneOf(zoneElement);
      if (zone === null || !visible(zoneElement)) continue;
      const parameter = kindOf(zoneElement) === 'paramctrl';
      // A title switched off is an empty heading (its text is only in the `title` attribute).
      const titleElement = zoneElement.querySelector(TITLES);
      const title = titleElement && visible(titleElement) ? plain(titleElement) : '';
      const inner = zoneElement.querySelector('.CategoricalFilter, .QuantitativeFilter, .RelativeDateFilter, .ParameterControl, [class*="Filter"][role="group"]');
      const combo = zoneElement.querySelector('.tabComboBox');
      const relative = zoneElement.querySelector('.RelativeDateFilter .dijitDropDownButton');
      const slider = zoneElement.querySelector('[role="slider"], [class*="Slider"], [class*="slider"]');
      const typeIn = [...zoneElement.querySelectorAll('input[type="text"], input:not([type]), textarea')].find((e) => !e.closest(EDIT_BOXES)) || null;
      const searchButton = zoneElement.querySelector('.CFSearchButton');
      const items = [...zoneElement.querySelectorAll('.FIItem, [role="radio"], [role="checkbox"], [role="option"]')]
        .filter((e) => !e.parentElement.closest('.FIItem, [role="radio"], [role="checkbox"], [role="option"]'));
      let mode = 'unknown';
      if (combo || relative) mode = 'dropdown';
      else if (items.length) mode = 'list';
      else if (slider) mode = 'slider';
      else if (typeIn) mode = 'typeIn';
      const input = (item) => item.querySelector('input') || (item.tagName === 'INPUT' ? item : null);
      const members = items.map(memberOf);
      const kinds = items.map((item) => {
        const box = input(item);
        return box ? box.type : item.getAttribute('role');
      });
      const multiple = kinds.length ? kinds.some((k) => k === 'checkbox') : null;
      const scroller = items.length ? items[0].parentElement : null;
      // A slider's readouts: the value it is on, or a range's two bounds, as displayed.
      const readouts = mode === 'slider'
        ? [...zoneElement.querySelectorAll(READOUTS)].map((e) => e.textContent.replace(/\u00a0/g, ' ').trim()).filter(Boolean)
        : [...zoneElement.querySelectorAll('.RelativeDateFilter .preview')].filter(visible).map((e) => plain(e)).filter(Boolean);
      // A single-value slider's handle names the value it is on (`aria-valuetext`), also when the
      // author hides the readout and the page prints nothing. A range has two handles: skipped.
      const handles = mode === 'slider' ? [...zoneElement.querySelectorAll('[role="slider"]')] : [];
      const sliderValue = handles.length === 1
        ? handles[0].getAttribute('aria-valuetext') ?? handles[0].getAttribute('aria-valuenow')
        : null;
      const domain = parameter ? null : domainOf(zoneElement);
      // A slider over members has one stop per member, plus a first stop for "(All)" when it
      // offers one: its handle's range (`aria-valuemin` to `aria-valuemax`) counts the stops.
      let allStop = null;
      if (mode === 'slider' && handles.length === 1 && domain) {
        const stops = Number(handles[0].getAttribute('aria-valuemax')) - Number(handles[0].getAttribute('aria-valuemin')) + 1;
        if (stops === domain.length + 1) allStop = true;
        else if (stops === domain.length) allStop = false;
      }
      let shownValue = null;
      if (combo) shownValue = (combo.querySelector('.tabComboBoxName') || combo).textContent.trim();
      else if (relative) shownValue = plain(relative.querySelector('.dijitButtonText') || relative);
      else if (mode === 'typeIn') shownValue = typeIn.value;
      out.push({
        zone,
        kind: parameter ? 'parameter' : 'filter',
        title: title || null,
        mode,
        multiple,
        shownValue,
        members,
        membersComplete: !scroller || scroller.scrollHeight <= scroller.clientHeight + 1,
        readouts,
        sliderValue,
        domain: domain || [],
        allStop,
        search: searchButton ? !searchButton.classList.contains('CFButtonHide') : null,
        classes: inner ? String(inner.className).split(/\s+/).filter(Boolean) : [],
      });
    }
    return out;
  }

  // ---- slider stops ------------------------------------------------------------------------

  // A single-value slider over a categorical filter's members moves one stop per arrow key, and
  // each stop applies the filter. The harness focuses the handle (`focus`), presses the keys
  // through the browser, and reads the slider after each: the stop it is on (`aria-valuenow`,
  // from `aria-valuemin` to `aria-valuemax`), the label its handle names (`aria-valuetext`), the
  // printed readout (null when there is none), whether the handle has the keyboard's focus, and
  // whether Tableau is still applying a change (the glass it lays over the view meanwhile).
  // Null when the zone has no single categorical slider handle.
  function sliderAt({ zone, focus }) {
    const zoneElement = document.getElementById('tabZoneId' + zone);
    const handles = zoneElement ? [...zoneElement.querySelectorAll('.CategoricalFilter [role="slider"]')] : [];
    if (handles.length !== 1) return null;
    const handle = handles[0];
    if (focus) handle.focus();
    const readout = zoneElement.querySelector('.sliderText');
    return {
      now: Number(handle.getAttribute('aria-valuenow')),
      min: Number(handle.getAttribute('aria-valuemin')),
      max: Number(handle.getAttribute('aria-valuemax')),
      label: handle.getAttribute('aria-valuetext'),
      readout: readout && visible(readout) ? readout.textContent.replace(/\u00a0/g, ' ').trim() : null,
      focused: document.hasFocus() && document.activeElement === handle,
      busy: !!document.querySelector('.tab-glass, .wcGlassPane[style*="block"]'),
    };
  }

  // ---- axes and headers --------------------------------------------------------------------

  // The side of a viz an element sits on. Axes live in `tab-tv{Left,Right,Top,Bottom}Axis`;
  // column headers in `tab-tvXLabel` (above the marks) and row headers in `tab-tvYLabel` (left
  // of them). Discrete headers can also sit in an axis area (for example along the bottom).
  function position(element) {
    const holder = element.closest('[class*="tab-tvLeft"], [class*="tab-tvRight"], [class*="tab-tvTop"], [class*="tab-tvBottom"], .tab-tvXLabel, .tab-tvYLabel');
    if (!holder) return 'unknown';
    const cls = String(holder.className);
    if (/tab-tvLeft|tab-tvYLabel/.test(cls)) return 'left';
    if (/tab-tvRight/.test(cls)) return 'right';
    if (/tab-tvTop|tab-tvXLabel/.test(cls)) return 'top';
    return 'bottom';
  }

  const label = (element) => element.textContent.replace(/\u00a0/g, ' ').trim();

  // Groups the visible labels matching `selector` in a zone by side.
  function bySide(zoneElement, selector) {
    const groups = new Map();
    for (const element of zoneElement.querySelectorAll(selector)) {
      if (!visible(element)) continue;
      const text = label(element);
      if (!text) continue;
      const where = position(element);
      if (!groups.has(where)) groups.set(where, []);
      groups.get(where).push(text);
    }
    return [...groups];
  }

  // The union of the visible rectangles of `elements`, in viewport coordinates.
  function union(elements) {
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    for (const element of elements) {
      const r = element.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0 || !visible(element)) continue;
      x0 = Math.min(x0, r.left); y0 = Math.min(y0, r.top);
      x1 = Math.max(x1, r.right); y1 = Math.max(y1, r.bottom);
    }
    return x0 === Infinity ? null : { left: x0, top: y0, right: x1, bottom: y1 };
  }

  // The panes of a viz zone: where Tableau draws the marks (`tab-tvView`), clipped to the zone.
  function paneOf(zoneElement) {
    const pane = union(zoneElement.querySelectorAll('.tab-tvView'));
    if (!pane) return null;
    const z = zoneElement.getBoundingClientRect();
    const clipped = {
      left: Math.max(pane.left, z.left), top: Math.max(pane.top, z.top),
      right: Math.min(pane.right, z.right), bottom: Math.min(pane.bottom, z.bottom),
    };
    return clipped.right > clipped.left && clipped.bottom > clipped.top ? clipped : null;
  }

  function toRect(box, origin) {
    return { x: round(box.left - origin.x), y: round(box.top - origin.y), width: round(box.right - box.left), height: round(box.bottom - box.top) };
  }

  // One entry per axis Tableau draws (`tab-vizAxisWrapper`): an axis drawn once for several
  // panes is one axis. Ticks in screen order (DOM order is not: a vertical axis lists its ticks
  // bottom to top).
  function axisList(zoneElement, origin) {
    const out = [];
    for (const wrapper of zoneElement.querySelectorAll('.tab-vizAxisWrapper')) {
      if (!visible(wrapper)) continue;
      const where = position(wrapper);
      const vertical = where === 'left' || where === 'right';
      const ticks = [...wrapper.querySelectorAll('.tab-vizAxisTickLabelContent')]
        .filter((t) => visible(t) && label(t))
        .map((t) => {
          const r = t.getBoundingClientRect();
          return { text: label(t), at: vertical ? r.top + r.height / 2 : r.left + r.width / 2 };
        })
        .sort((a, b) => a.at - b.at)
        .map((t) => t.text);
      if (!ticks.length) continue;
      out.push({ position: where, ticks, rect: relative(wrapper, origin) });
    }
    const along = (a) => (a.position === 'left' || a.position === 'right' ? a.rect.y : a.rect.x);
    return out.sort((a, b) => a.position.localeCompare(b.position) || along(a) - along(b));
  }

  // Field labels (the names of the header fields), wherever Tableau draws them: column field
  // labels in the margin above (or below) the column headers, row field labels in the corner
  // above the row headers. The side is decided by where the label sits against the panes, so
  // that a row field label in the corner is `left` like the app's. Any text in the corner
  // spacer counts, in case it is drawn without the field label class.
  function fieldLabels(zoneElement, pane) {
    const found = new Set(zoneElement.querySelectorAll('.tab-vizHeaderFieldLabel'));
    for (const corner of zoneElement.querySelectorAll('.tab-tvTLSpacer, .tab-tvTRSpacer, .tab-tvBLSpacer, .tab-tvBRSpacer')) {
      for (const element of corner.querySelectorAll('*')) {
        if (!element.children.length && label(element) && !element.closest('.sr-only')) found.add(element);
      }
    }
    const groups = new Map();
    for (const element of found) {
      if (!visible(element)) continue;
      const text = label(element);
      if (!text) continue;
      let where = position(element);
      if (pane) {
        const r = element.getBoundingClientRect();
        const cx = r.left + r.width / 2, cy = r.top + r.height / 2;
        if (cy < pane.top) where = cx < pane.left ? 'left' : 'top';
        else if (cy > pane.bottom) where = 'bottom';
        else if (cx < pane.left) where = 'left';
        else if (cx > pane.right) where = 'right';
      }
      if (!groups.has(where)) groups.set(where, []);
      groups.get(where).push(text);
    }
    return [...groups].map(([where, labels]) => ({ position: where, labels }));
  }

  // Field labels with their boxes: each label's text box, and the row Tableau gives the field
  // labels (`tab-fieldLabelContainer`, the margin above or below the column headers), when it
  // has one.
  function fieldLabelBoxes(zoneElement, origin) {
    const out = [];
    for (const element of zoneElement.querySelectorAll('.tab-vizHeaderFieldLabel')) {
      const text = label(element);
      if (!text || !visible(element)) continue;
      const row = element.closest('.tab-fieldLabelContainer');
      out.push({
        position: position(element),
        text,
        rect: relative(element, origin),
        ...(row && visible(row) ? { row: relative(row, origin) } : {}),
      });
    }
    return out;
  }

  // How many lines a label's text takes where it is laid out: its line boxes at distinct
  // offsets across the text (tops for horizontal text, lefts for rotated text, whose line boxes
  // are taller than wide).
  function lineCount(element) {
    const range = document.createRange();
    range.selectNodeContents(element);
    const boxes = [...range.getClientRects()].filter((r) => r.width > 0 && r.height > 0);
    const rotated = boxes.length > 0 && boxes.every((r) => r.height > 2 * r.width);
    const starts = [];
    for (const r of boxes) {
      const at = rotated ? r.left : r.top;
      const size = rotated ? r.width : r.height;
      if (!starts.some((s) => Math.abs(s - at) < size / 2)) starts.push(at);
    }
    return Math.max(starts.length, 1);
  }

  // The header bands, per side: the band itself (the union of the header holders,
  // `tab-vizHeaderHolderWrapper`, clipped to the zone), one level per row (column headers) or
  // column (row headers) of header cells, outer level first, and each cell
  // (`tab-vizHeaderWrapper`) with its label's text box and line count. A level spans the band
  // along it and its cells across it.
  function headerBands(zoneElement, origin) {
    const z = zoneElement.getBoundingClientRect();
    const clip = (r) => {
      const c = { left: Math.max(r.left, z.left), top: Math.max(r.top, z.top), right: Math.min(r.right, z.right), bottom: Math.min(r.bottom, z.bottom) };
      return c.right > c.left && c.bottom > c.top ? c : null;
    };
    const sides = new Map();
    for (const holder of zoneElement.querySelectorAll('.tab-vizHeaderHolderWrapper')) {
      if (!visible(holder)) continue;
      const where = position(holder);
      if (!sides.has(where)) sides.set(where, { holders: [], cells: [] });
      sides.get(where).holders.push(holder);
      for (const cell of holder.querySelectorAll('.tab-vizHeaderWrapper')) {
        const box = visible(cell) ? clip(cell.getBoundingClientRect()) : null;
        if (box) sides.get(where).cells.push({ cell, box });
      }
    }
    const out = [];
    for (const [where, { holders, cells }] of sides) {
      const united = union(holders);
      const band = united && clip(united);
      if (!band) continue;
      const across = where === 'left' || where === 'right' ? ['left', 'right'] : ['top', 'bottom'];
      // The outer level is the one farthest from the panes.
      const outward = where === 'top' || where === 'left' ? 1 : -1;
      const levels = new Map();
      for (const c of cells) {
        const key = Math.round(c.box[across[0]] * 2) / 2;
        if (!levels.has(key)) levels.set(key, []);
        levels.get(key).push(c);
      }
      const ordered = [...levels].sort((a, b) => outward * (a[0] - b[0]));
      out.push({
        position: where,
        rect: toRect(band, origin),
        levels: ordered.map(([, members]) => {
          const lo = Math.min(...members.map((m) => m.box[across[0]]));
          const hi = Math.max(...members.map((m) => m.box[across[1]]));
          const rect = across[0] === 'top'
            ? { left: band.left, right: band.right, top: lo, bottom: hi }
            : { left: lo, right: hi, top: band.top, bottom: band.bottom };
          const along = across[0] === 'top' ? 'left' : 'top';
          return {
            rect: toRect(rect, origin),
            cells: members
              .sort((a, b) => a.box[along] - b.box[along])
              .map(({ cell, box }) => {
                const text = [...cell.querySelectorAll('.tab-vizHeader, .tab-vizHeaderNonSkippedLabelContainer')]
                  .find((t) => visible(t) && label(t));
                return {
                  rect: toRect(box, origin),
                  ...(text ? { label: { text: label(text), rect: relative(text, origin), lines: lineCount(text) } } : {}),
                };
              }),
          };
        }),
      });
    }
    return out.sort((a, b) => a.position.localeCompare(b.position));
  }

  // Whether the zone shows server-rendered image tiles where a client-rendered viz has
  // canvases and DOM text. Images in the background container (a map's basemap, a background
  // image) lie under the marks and are not the viz.
  function imageTiles(zoneElement) {
    return [...zoneElement.querySelectorAll('.tab-tvView img, .tab-tvXLabel img, .tab-tvYLabel img, .tab-tvTLSpacer img')]
      .some((img) => visible(img) && !img.closest('.tvBackgroundContainer') && /^blob:|^data:|tile|image/i.test(img.getAttribute('src') || ''));
  }

  // A map: whether a basemap is drawn under the marks (a Mapbox GL map, or images or a canvas
  // of its own in the background container), and the scale bar: its readout, its length (the
  // width Tableau gives the bar for that distance) and the accuracy it states in its title
  // ("Map scale accuracy: ±10000 mi"). Null when the zone shows no map. A server-rendered map
  // bakes its basemap into the image tiles with the marks, leaving the background container
  // empty: there the credit Tableau prints for the basemap's tiles is what shows one is drawn.
  function mapView(zoneElement) {
    const background = zoneElement.querySelector('.tvBackgroundContainer');
    const attribution = zoneElement.querySelector('.tabMapAttribution');
    const basemap = (!!background && [...background.querySelectorAll('.mapboxgl-map, img, canvas:not(.tabCanvas)')]
      .some((e) => { const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== 'hidden'; }))
      || (!!attribution && visible(attribution) && imageTiles(zoneElement));
    const bar = [...zoneElement.querySelectorAll('.tab-MapScale')].find(visible);
    if (!basemap && !bar && !attribution) return null;
    const readout = bar && bar.querySelector('.tab-MapScaleReadout');
    let scale = null;
    if (bar && readout && plain(readout)) {
      const length = parseFloat(bar.style.width) || bar.getBoundingClientRect().width;
      const accuracy = /accuracy:\s*(.+)$/i.exec(bar.getAttribute('title') || '');
      scale = { readout: plain(readout), length, ...(accuracy ? { accuracy: accuracy[1].trim() } : {}) };
    }
    return { basemap, ...(scale ? { scale } : {}) };
  }

  function axes(origin) {
    const out = [];
    for (const zoneElement of document.querySelectorAll('.tab-zone.tabZone-viz')) {
      const zone = zoneOf(zoneElement);
      if (zone === null || !visible(zoneElement)) continue;
      // A title is rendered twice (single-line and multi-line); only one is visible.
      const titles = [...zoneElement.querySelectorAll('.tab-singleLineAxisTitle, .tab-multiLineAxisTitle')]
        .filter(visible)
        .map((t) => ({ position: position(t), text: plain(t) }))
        .filter((t) => t.text);
      const pane = paneOf(zoneElement);
      out.push({
        zone,
        axes: axisList(zoneElement, origin),
        titles,
        // When the labels would overlap, Tableau leaves the headers empty and draws only every
        // n-th label, in a "non-skipped" container: those are the headers a viewer sees.
        headers: bySide(zoneElement, '.tab-vizHeader, .tab-vizHeaderNonSkippedLabelContainer').map(([where, labels]) => ({ position: where, labels })),
        fieldLabels: fieldLabels(zoneElement, pane),
        fieldLabelsRead: true,
        fieldLabelBoxes: fieldLabelBoxes(zoneElement, origin),
        headerBands: headerBands(zoneElement, origin),
        pane: pane ? toRect(pane, origin) : null,
        imageTiles: imageTiles(zoneElement),
        map: mapView(zoneElement),
      });
    }
    return out;
  }

  // ---- panes: what the marks screenshot counts, and hover points ---------------------------

  function canvases(zoneElement) {
    return [...zoneElement.querySelectorAll('canvas.tabCanvas')].filter((c) => c.width && c.height && visible(c));
  }

  // What each viz zone's panes hold, to judge whether the marks screenshot (taken by the
  // harness with `isolate(true)`) counted all of it: the panes' rectangle, how many canvases
  // paint anything, whether the panes scroll (part of the marks is off screen), whether they
  // are server-rendered tiles, and the main colours painted on the canvases (pixels at least
  // half opaque, grouped in 5-bit buckets, each with its mean colour) as a cross-check.
  function paneInventory(origin) {
    const out = [];
    for (const zoneElement of document.querySelectorAll('.tab-zone.tabZone-viz')) {
      const zone = zoneOf(zoneElement);
      if (zone === null || !visible(zoneElement)) continue;
      const pane = paneOf(zoneElement);
      const buckets = new Map();
      let counted = 0, painted = 0, clipped = false;
      for (const canvas of canvases(zoneElement)) {
        if (!canvas.closest('.tab-tvView')) continue;
        const data = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data;
        let any = false;
        for (let k = 0; k < data.length; k += 4) {
          if (data[k + 3] < 128) continue;
          any = true;
          counted++;
          const key = ((data[k] >> 3) << 10) | ((data[k + 1] >> 3) << 5) | (data[k + 2] >> 3);
          let b = buckets.get(key);
          if (!b) buckets.set(key, (b = [0, 0, 0, 0]));
          b[0] += data[k]; b[1] += data[k + 1]; b[2] += data[k + 2]; b[3]++;
        }
        if (!any) continue;
        painted++;
        const r = canvas.getBoundingClientRect();
        if (pane && (r.left < pane.left - 1 || r.top < pane.top - 1 || r.right > pane.right + 1 || r.bottom > pane.bottom + 1)) clipped = true;
      }
      const colours = [...buckets.values()]
        .filter((b) => counted && b[3] / counted >= 0.05)
        .sort((a, b) => b[3] - a[3])
        .map((b) => ({ color: rgbHex(...b.slice(0, 3).map((c) => Math.round(c / b[3]))), share: round(b[3] / counted) }));
      const scrolls = [...zoneElement.querySelectorAll('.tab-tvScrollX, .tab-tvScrollY')].some(visible);
      out.push({
        zone,
        pane: pane ? toRect(pane, origin) : null,
        painted,
        clipped,
        scrolls,
        imageTiles: imageTiles(zoneElement),
        colours,
      });
    }
    return out;
  }

  // Hides everything in the view but the panes' canvases, on a transparent page, so that a
  // screenshot shows only what the canvases paint: the marks and what Tableau draws with them
  // (gridlines, zero lines, reference lines and bands, mark labels, pane dividers). The app's
  // probe isolates its marks the same way.
  const ISOLATE_ID = 'rfm-isolate-marks';
  function isolate({ on }) {
    const old = document.getElementById(ISOLATE_ID);
    if (old) old.remove();
    if (!on) return true;
    const style = document.createElement('style');
    style.id = ISOLATE_ID;
    style.textContent = [
      'html, body, body * { visibility: hidden !important; background: transparent !important; border-color: transparent !important; box-shadow: none !important; outline: none !important; }',
      '.tab-tvView canvas.tabCanvas { visibility: visible !important; }',
    ].join('\n');
    document.head.appendChild(style);
    return true;
  }

  // The colour a canvas fills its pane with, if any: the commonest opaque colour of the grid,
  // when it covers at least 40% of the cells and three of the four corners (a dark or tinted
  // pane is painted on the canvas; a white one is transparent or light grey).
  function paneFill(data, w, gw, gh, step) {
    const at = (gx, gy) => ((gy * step) * w + gx * step) * 4;
    const key = (k) => data[k + 3] > 128 ? ((data[k] >> 3) << 10) | ((data[k + 1] >> 3) << 5) | (data[k + 2] >> 3) : -1;
    const counts = new Map();
    for (let gy = 0; gy < gh; gy++) {
      for (let gx = 0; gx < gw; gx++) {
        const c = key(at(gx, gy));
        if (c >= 0) counts.set(c, (counts.get(c) || 0) + 1);
      }
    }
    let fill = -1, most = 0;
    for (const [c, n] of counts) if (n > most) { fill = c; most = n; }
    if (fill < 0 || most < 0.4 * gw * gh) return null;
    const corners = [[0, 0], [gw - 1, 0], [0, gh - 1], [gw - 1, gh - 1]].filter(([x, y]) => key(at(x, y)) === fill).length;
    return corners >= 3 ? fill : null;
  }

  // Points worth hovering in a viz zone: one per connected blob of painted, non-grey-ish canvas
  // pixels (sampled on a grid of 3 CSS pixels, whatever the canvas's pixel ratio, so that the same
  // blobs are found at any device scale factor) other than the pane's own fill, largest blobs
  // first, in frame coordinates. When leaving the fill out leaves nothing (a chart of one colour that
  // fills its pane), the fill counts as marks. With `split`, a blob is also one colour, so that
  // touching marks of different colours (stacked bars, adjacent cells) are found one by one; with
  // `interior`, each point is as deep inside its blob as the blob allows (for clicks).
  function markPoints({ zone, budget, split, interior }) {
    const zoneElement = document.getElementById(`tabZoneId${zone}`);
    if (!zoneElement) return [];
    const blobs = [];
    for (const canvas of canvases(zoneElement)) {
      const r = canvas.getBoundingClientRect();
      const w = canvas.width, h = canvas.height;
      if (!r.width || !r.height) continue;
      const step = Math.max(1, Math.round(3 * w / r.width));
      const data = canvas.getContext('2d').getImageData(0, 0, w, h).data;
      const gw = Math.ceil(w / step), gh = Math.ceil(h / step);
      const fill = paneFill(data, w, gw, gh, step);
      const grid = (skipFill) => {
        const painted = new Uint8Array(gw * gh);
        let any = false;
        for (let gy = 0; gy < gh; gy++) {
          for (let gx = 0; gx < gw; gx++) {
            const k = ((gy * step) * w + gx * step) * 4;
            const [cr, cg, cb, ca] = [data[k], data[k + 1], data[k + 2], data[k + 3]];
            const spread = Math.max(cr, cg, cb) - Math.min(cr, cg, cb);
            // Skip transparent pixels and light greys (gridlines, zero lines, borders).
            if (ca <= 128 || (spread < 10 && cr > 170)) continue;
            if (skipFill && ((cr >> 3) << 10 | (cg >> 3) << 5 | cb >> 3) === fill) continue;
            painted[gy * gw + gx] = 1;
            any = true;
          }
        }
        return any ? painted : null;
      };
      const painted = (fill !== null && grid(true)) || grid(false);
      if (!painted) continue;
      const colourAt = (c) => {
        const k = ((Math.floor(c / gw) * step) * w + (c % gw) * step) * 4;
        return (data[k] >> 3) << 10 | (data[k + 1] >> 3) << 5 | data[k + 2] >> 3;
      };
      const seen = new Uint8Array(gw * gh);
      for (let i = 0; i < painted.length; i++) {
        if (!painted[i] || seen[i]) continue;
        const cells = [];
        const stack = [i];
        seen[i] = 1;
        while (stack.length) {
          const c = stack.pop();
          cells.push(c);
          const cx = c % gw, cy = (c - cx) / gw;
          for (const [nx, ny] of [[cx + 1, cy], [cx - 1, cy], [cx, cy + 1], [cx, cy - 1]]) {
            if (nx < 0 || ny < 0 || nx >= gw || ny >= gh) continue;
            const n = ny * gw + nx;
            if (split && colourAt(n) !== colourAt(c)) continue;
            if (painted[n] && !seen[n]) { seen[n] = 1; stack.push(n); }
          }
        }
        if (cells.length < 2) continue;
        let sx = 0, sy = 0;
        for (const c of cells) { sx += c % gw; sy += Math.floor(c / gw); }
        const mx = sx / cells.length, my = sy / cells.length;
        // The painted cell closest to the centroid, so that hollow or curved shapes are hit;
        // with `interior`, among the cells deepest inside the blob, so that a click lands on
        // the mark rather than on its anti-aliased edge (an arc's centroid is outside it).
        const depth = interior ? depths(cells, gw) : null;
        let deepest = 0;
        if (depth) for (const v of depth.values()) deepest = Math.max(deepest, v);
        let best = cells[0], bestD = Infinity;
        for (const c of cells) {
          if (depth && depth.get(c) < deepest) continue;
          const d = (c % gw - mx) ** 2 + (Math.floor(c / gw) - my) ** 2;
          if (d < bestD) { bestD = d; best = c; }
        }
        const px = (best % gw) * step + step / 2, py = Math.floor(best / gw) * step + step / 2;
        blobs.push({ size: cells.length, x: round(r.left + px * r.width / w), y: round(r.top + py * r.height / h) });
      }
    }
    blobs.sort((a, b) => b.size - a.size || a.y - b.y || a.x - b.x);
    return blobs.slice(0, budget).map(({ x, y }) => ({ x, y }));
  }

  // Whether a canvas pixel is painted as a mark (not transparent, not a light grey line).
  function paintedAt(data, k) {
    const [cr, cg, cb, ca] = [data[k], data[k + 1], data[k + 2], data[k + 3]];
    const spread = Math.max(cr, cg, cb) - Math.min(cr, cg, cb);
    return ca > 128 && !(spread < 10 && cr > 170);
  }

  // Donut holes at `centres` (frame coordinates: where Tableau's scene places every slice of a
  // pie, its centre). A hole is a disk of the centre's colour (painted, white or transparent)
  // ringed on every side by painted pixels of other colours, the slices: rays cast from the
  // centre all run through the centre's colour for at least 3 CSS pixels, about equally far, and
  // then meet a painted pixel of another colour that is not the pane's fill. A pie with no hole
  // fails it (rays into other slices change colour at once; rays into the centre's slice reach
  // the background), and so does a lone disk. Returns `{ x, y, radius }` per hole found, frame
  // coordinates and CSS pixels, the radius the shortest ray.
  const HOLE_RAYS = 16;
  function holes({ zone, centres }) {
    const zoneElement = document.getElementById(`tabZoneId${zone}`);
    if (!zoneElement) return [];
    const found = [];
    const read = new Map();
    for (const { x, y } of centres) {
      for (const canvas of canvases(zoneElement)) {
        const r = canvas.getBoundingClientRect();
        if (!r.width || !r.height || x < r.left || x >= r.right || y < r.top || y >= r.bottom) continue;
        const w = canvas.width, h = canvas.height;
        let entry = read.get(canvas);
        if (!entry) {
          const data = canvas.getContext('2d').getImageData(0, 0, w, h).data;
          const step = Math.max(1, Math.round(3 * w / r.width));
          entry = { data, fill: paneFill(data, w, Math.ceil(w / step), Math.ceil(h / step), step) };
          read.set(canvas, entry);
        }
        const { data, fill } = entry;
        const sx = w / r.width, sy = h / r.height;
        const cx = (x - r.left) * sx, cy = (y - r.top) * sy;
        // The pixel `d` CSS pixels from the centre along (dx, dy): its offset, or -1 off canvas.
        const at = (d, dx, dy) => {
          const ix = Math.floor(cx + dx * d * sx), iy = Math.floor(cy + dy * d * sy);
          return ix < 0 || iy < 0 || ix >= w || iy >= h ? -1 : (iy * w + ix) * 4;
        };
        const key = (k) => data[k + 3] <= 128 ? -1 : (data[k] >> 3) << 10 | (data[k + 1] >> 3) << 5 | data[k + 2] >> 3;
        const centre = key(at(0, 0, 0));
        const runs = [];
        for (let i = 0; i < HOLE_RAYS; i++) {
          const a = 2 * Math.PI * i / HOLE_RAYS, dx = Math.cos(a), dy = Math.sin(a);
          let d = 1, k;
          while ((k = at(d, dx, dy)) >= 0 && key(k) === centre) d++;
          if (k < 0) break;
          // The rim can be anti-aliased to a light grey: the slice may start 2 pixels further.
          let ring = false;
          for (let e = 0; e <= 2 && !ring; e++) {
            const q = at(d + e, dx, dy);
            ring = q >= 0 && paintedAt(data, q) && key(q) !== centre && key(q) !== fill;
          }
          if (!ring) break;
          runs.push(d);
        }
        if (runs.length === HOLE_RAYS) {
          const shortest = Math.min(...runs), longest = Math.max(...runs);
          if (shortest >= 3 && shortest >= 0.7 * longest) found.push({ x, y, radius: shortest });
        }
        break;
      }
    }
    return found;
  }

  // Points worth hovering on a zone's total cells: for every visible header labelled `Grand
  // Total` (or `Total`, a subtotal), the middle of each painted run of the panes' canvases
  // along the header's line (a row header's centre line across the panes, a column header's
  // down them), so that a bar, a text or a shape in the total row or column is hit. Where a
  // line crosses no painted pixel, the centres of the crossing headers are tried instead.
  // Frame coordinates, at most `budget`.
  function totalPoints({ zone, budget }) {
    const zoneElement = document.getElementById(`tabZoneId${zone}`);
    if (!zoneElement) return [];
    const pane = paneOf(zoneElement);
    if (!pane) return [];
    const points = [];
    const seen = new Set();
    const add = (x, y) => {
      const key = `${Math.round(x / 4)}:${Math.round(y / 4)}`;
      if (seen.has(key) || x < pane.left || x > pane.right || y < pane.top || y > pane.bottom) return;
      seen.add(key);
      points.push({ x: round(x), y: round(y) });
    };
    const headers = [...zoneElement.querySelectorAll('.tab-vizHeader')]
      .filter((h) => visible(h) && /^(Grand )?Total$/.test(label(h)));
    for (const header of headers) {
      const where = position(header);
      const across = where === 'left' || where === 'right';
      if (!across && where !== 'top' && where !== 'bottom') continue;
      const r = header.getBoundingClientRect();
      const at = across ? r.top + r.height / 2 : r.left + r.width / 2;
      let hits = 0;
      for (const canvas of canvases(zoneElement)) {
        if (!canvas.closest('.tab-tvView')) continue;
        const c = canvas.getBoundingClientRect();
        if (across ? at < c.top || at >= c.bottom : at < c.left || at >= c.right) continue;
        const w = canvas.width, h = canvas.height;
        const data = canvas.getContext('2d').getImageData(0, 0, w, h).data;
        const fixed = across ? Math.floor((at - c.top) * h / c.height) : Math.floor((at - c.left) * w / c.width);
        const length = across ? w : h;
        // Runs closer than `gap` pixels are one (the glyphs of a text mark are one run).
        const gap = 8;
        let start = -1, last = -1;
        const close = () => {
          if (start >= 0 && last - start >= 1) {
            const mid = (start + last + 1) / 2;
            if (across) add(c.left + mid * c.width / w, at);
            else add(at, c.top + mid * c.height / h);
            hits++;
          }
        };
        for (let i = 0; i < length; i++) {
          const k = across ? (fixed * w + i) * 4 : (i * w + fixed) * 4;
          if (!paintedAt(data, k)) continue;
          if (start < 0 || i - last > gap) { close(); start = i; }
          last = i;
        }
        close();
      }
      if (hits) continue;
      // Nothing painted on the line: try where it crosses the other side's headers.
      for (const other of zoneElement.querySelectorAll('.tab-vizHeader')) {
        if (!visible(other) || other === header) continue;
        const side = position(other);
        if (across ? side !== 'top' && side !== 'bottom' : side !== 'left' && side !== 'right') continue;
        const o = other.getBoundingClientRect();
        if (across) add(o.left + o.width / 2, at);
        else add(at, o.top + o.height / 2);
      }
    }
    return points.slice(0, budget);
  }

  // Each cell's city-block distance to the nearest cell outside the blob (`cells`, indices on a
  // grid `gw` wide), by the usual two passes over the blob's bounding box.
  function depths(cells, gw) {
    const inside = new Set(cells);
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    for (const c of cells) {
      const x = c % gw, y = Math.floor(c / gw);
      x0 = Math.min(x0, x); x1 = Math.max(x1, x); y0 = Math.min(y0, y); y1 = Math.max(y1, y);
    }
    const bw = x1 - x0 + 3, bh = y1 - y0 + 3;
    const d = new Int32Array(bw * bh);
    for (let y = 0; y < bh; y++) {
      for (let x = 0; x < bw; x++) {
        const gx = x0 + x - 1, gy = y0 + y - 1;
        d[y * bw + x] = gx >= x0 && gx <= x1 && gy >= y0 && gy <= y1 && inside.has(gy * gw + gx) ? 1e9 : 0;
      }
    }
    for (let y = 1; y < bh; y++) {
      for (let x = 1; x < bw; x++) {
        const i = y * bw + x;
        if (d[i]) d[i] = Math.min(d[i], d[i - 1] + 1, d[i - bw] + 1);
      }
    }
    for (let y = bh - 2; y >= 0; y--) {
      for (let x = bw - 2; x >= 0; x--) {
        const i = y * bw + x;
        if (d[i]) d[i] = Math.min(d[i], d[i + 1] + 1, d[i + bw] + 1);
      }
    }
    const out = new Map();
    for (const c of cells) out.set(c, d[(Math.floor(c / gw) - y0 + 1) * bw + (c % gw - x0 + 1)]);
    return out;
  }

  // The tooltip on screen, if any, in frame coordinates. Tableau keeps its command buttons
  // (Keep Only, Exclude, View Data…) in the tooltip while hovering but shows them only once it is
  // pinned; they are read here whether shown or not, by Tableau's own name (the class suffix
  // `tab-commandTooltip_<name>`), and are an empty list when the worksheet turns them off. A viz
  // in the tooltip (Viz in Tooltip) is an image Tableau's server renders.
  function tooltip() {
    const tip = [...document.querySelectorAll('.tab-tooltip')].find(visible);
    if (!tip) return null;
    const body = tip.querySelector('.tab-ubertipTooltip') || tip;
    const actions = [...tip.querySelectorAll('button, [role="button"], a')]
      .filter(visible)
      .map((b) => (b.getAttribute('aria-label') || b.textContent || '').trim())
      .filter(Boolean);
    const commands = tip.querySelector('.tab-ubertipCommands');
    let commandButtons = null;
    if (commands) {
      commandButtons = [...commands.querySelectorAll('[class*="tab-commandTooltip_"]')]
        .map((b) => {
          const name = [...b.classList].find((c) => c.startsWith('tab-commandTooltip_'));
          return name ? name.slice('tab-commandTooltip_'.length) : '';
        })
        .filter(Boolean);
    }
    const box = tip.getBoundingClientRect();
    // A viz in the tooltip is a slot that Tableau fills with a server-rendered image about half
    // a second after the tooltip opens: until the image has loaded, the tooltip is pending.
    const slot = body.querySelector(VIZ_IN_TOOLTIP);
    const image = slot ? slot.querySelector('img, canvas') : body.querySelector('img, canvas');
    const loaded = !!image && (image.tagName !== 'IMG' || (image.complete && image.naturalWidth > 0));
    const found = {};
    const lines = rich(body, found);
    let viz = null;
    if (loaded) {
      const r = image.getBoundingClientRect();
      if (r.width && r.height) {
        viz = {
          rect: { x: round(r.left - box.left), y: round(r.top - box.top), width: round(r.width), height: round(r.height) },
          element: image.tagName.toLowerCase(),
          line: found.vizLine === undefined ? null : found.vizLine,
        };
      }
    }
    return {
      lines,
      actions,
      embeddedViz: !!slot || !!viz || !!body.querySelector('iframe, .tab-zone'),
      vizPending: !!slot && !viz,
      commandButtons,
      rect: { x: round(box.left), y: round(box.top), width: round(box.width), height: round(box.height) },
      viz,
    };
  }

  // The visible part of a viz zone's view (the marks area, `.tab-tvView`, inside the zone) and
  // how far it is scrolled, in frame coordinates: Tableau's scene positions are relative to the
  // view's unscrolled top-left corner.
  function viewRect({ zone }) {
    const element = document.getElementById(`tabZoneId${zone}`);
    if (!element || !visible(element)) return null;
    const view = element.querySelector('.tab-tvView');
    if (!view) return null;
    const v = view.getBoundingClientRect();
    const z = element.getBoundingClientRect();
    const scroller = element.querySelector('.tvScrollContainer');
    const left = Math.max(v.left, z.left, 0), top = Math.max(v.top, z.top, 0);
    const right = Math.min(v.right, z.right, window.innerWidth), bottom = Math.min(v.bottom, z.bottom, window.innerHeight);
    return {
      x: round(v.left), y: round(v.top),
      scrollX: scroller ? scroller.scrollLeft : 0, scrollY: scroller ? scroller.scrollTop : 0,
      visible: { x: round(left), y: round(top), width: round(Math.max(0, right - left)), height: round(Math.max(0, bottom - top)) },
    };
  }

  // Closes Tableau's "Unexpected Server Error" dialogs. A request the server cannot answer (its
  // scene of some worksheets) opens one over the view, and while it is open no hover shows a
  // tooltip. Returns how many were closed.
  function dismissErrors() {
    const buttons = [...document.querySelectorAll('[data-tb-test-id="detailedErrorDialog-Dialog-CloseButton"]')];
    for (const button of buttons) button.click();
    return buttons.length;
  }

  // The cursor the page shows at a point, and the dashboard zone of the element on top there
  // (another zone's when a floating object covers the point).
  function cursorAt({ x, y }) {
    const element = document.elementFromPoint(x, y);
    if (!element) return { cursor: null, zone: null };
    return { cursor: getComputedStyle(element).cursor, zone: zoneOf(element) };
  }

  function fonts() {
    const families = new Set();
    for (const face of document.fonts) {
      if (face.status === 'loaded') families.add(face.family.replace(/^["']|["']$/g, ''));
    }
    return [...families].sort();
  }

  // A zone's rectangle in frame coordinates, or null when it is not on screen.
  function zoneRect({ zone }) {
    const element = document.getElementById(`tabZoneId${zone}`);
    if (!element || !visible(element)) return null;
    const r = element.getBoundingClientRect();
    return { x: round(r.left), y: round(r.top), width: round(r.width), height: round(r.height) };
  }

  // The ids of the visible zones that show a worksheet (`tabZone-viz`).
  function vizZones() {
    return [...document.querySelectorAll('.tab-zone')]
      .filter((zone) => kindOf(zone) === 'viz' && visible(zone))
      .map(zoneOf)
      .filter((id) => id !== null);
  }

  // Scrolls a zone into the middle of the screen (this frame's scrolling boxes and, through
  // the browser, the host page's), remembering where each box in the frame was, for `unreveal`.
  let revealed = [];
  function reveal({ zone }) {
    const element = document.getElementById(`tabZoneId${zone}`);
    if (!element) return null;
    revealed = [];
    for (let box = element.parentElement; box; box = box.parentElement) {
      if (box.scrollTop || box.scrollLeft || box.scrollHeight > box.clientHeight || box.scrollWidth > box.clientWidth) {
        revealed.push([box, box.scrollLeft, box.scrollTop]);
      }
    }
    element.scrollIntoView({ block: 'center', inline: 'center' });
    return zoneRect({ zone });
  }

  function unreveal() {
    for (const [box, left, top] of revealed) box.scrollTo(left, top);
    revealed = [];
    return true;
  }

  function zones(origin) {
    return [...document.querySelectorAll('.tab-zone')]
      .map((zone) => ({ id: zoneOf(zone), kind: kindOf(zone), element: zone }))
      .filter((z) => z.id !== null && visible(z.element))
      .map((z) => {
        const content = contentOf(z.element, origin);
        return { id: z.id, kind: z.kind, rect: relative(z.element, origin), ...(content ? { content } : {}) };
      })
      .sort((a, b) => a.id - b.id);
  }

  // A zone's content box: inside its outer padding (the `tab-zone-margin` box, inset by it),
  // its border, and its inner padding (the `tab-zone-padding` box, inset inside the border).
  // Null when the zone does not have that structure.
  function contentOf(zoneElement, origin) {
    const margin = zoneElement.querySelector(':scope > .tab-zone-margin');
    const padding = margin && margin.querySelector(':scope > .tab-zone-padding');
    if (!padding) return null;
    const r = padding.getBoundingClientRect();
    const s = getComputedStyle(padding);
    const px = (v) => parseFloat(v) || 0;
    const left = r.left + px(s.borderLeftWidth) + px(s.paddingLeft);
    const top = r.top + px(s.borderTopWidth) + px(s.paddingTop);
    const right = r.right - px(s.borderRightWidth) - px(s.paddingRight);
    const bottom = r.bottom - px(s.borderBottomWidth) - px(s.paddingBottom);
    return right > left && bottom > top ? toRect({ left, top, right, bottom }, origin) : null;
  }

  // ---- custom shapes ---------------------------------------------------------------------------

  // The first object under `root` (breadth first, at most `depth` levels down, DOM nodes skipped)
  // that has an own property `key`, or null.
  function findKeyed(root, key, depth) {
    const seen = new WeakSet();
    let level = [root];
    for (let d = 0; d <= depth && level.length; d++) {
      const next = [];
      for (const o of level) {
        if (!o || typeof o !== 'object' || seen.has(o) || o instanceof Node || o === window) continue;
        seen.add(o);
        let keys;
        try { keys = Object.keys(o); } catch { continue; }
        if (keys.includes(key)) return o;
        for (const k of keys) {
          let v;
          try { v = o[k]; } catch { continue; }
          if (v && typeof v === 'object' && !ArrayBuffer.isView(v)) next.push(v);
        }
      }
      level = next;
    }
    return null;
  }

  // Every zone of Tableau's zones models, by id: `Map<id, zone[]>`. A dashboard has one zones
  // model; a story has its own (the story point's frame) and, nested in the holder beside it,
  // the zones model of the dashboard its current story point shows, whose ids repeat the
  // story's (the story point's flipboard and the viz inside it share an id). So an id can name
  // several zones, and the caller picks the one holding what it reads. Arrays, typed arrays and
  // the zones themselves are not searched.
  function zoneModels(model) {
    const byId = new Map();
    const seen = new WeakSet();
    let level = [model];
    for (let d = 0; d <= 8 && level.length; d++) {
      const next = [];
      for (const o of level) {
        if (!o || typeof o !== 'object' || Array.isArray(o) || ArrayBuffer.isView(o)) continue;
        if (seen.has(o) || o instanceof Node || o === window) continue;
        seen.add(o);
        let keys;
        try { keys = Object.keys(o); } catch { continue; }
        for (const k of keys) {
          if (k === 'parent') continue;
          let v;
          try { v = o[k]; } catch { continue; }
          if (!v || typeof v !== 'object') continue;
          if (k !== 'zonesModel') {
            next.push(v);
            continue;
          }
          for (const group of Object.values(v)) {
            if (!group || typeof group !== 'object') continue;
            for (const [key, zone] of Object.entries(group)) {
              const m = /^z_(\d+)$/.exec(key);
              if (!m || !zone || typeof zone !== 'object') continue;
              const id = Number(m[1]);
              const list = byId.get(id) || [];
              if (!list.includes(zone)) list.push(zone);
              byId.set(id, list);
            }
          }
        }
      }
      level = next;
    }
    return byId;
  }

  // The images Tableau draws each visible viz zone's custom shape marks with: the shapes a
  // workbook brings in its own palette (icons). Tableau's built-in shapes are drawn as paths and
  // are not listed. Each zone's scene in Tableau's application model holds them as
  // `markShapeList: [{ shapeId, image }]`, `image` a base64 PNG; the model's own property names
  // are minified, so it is searched for the data's names (`zonesModel`, keyed `z_<zone id>`, then
  // `markShapeList`) rather than walked by path. Which mark uses which image is in a binary
  // scene store and is not read. Zones without custom shapes are left out.
  //
  // Tableau sends each image once per session: a zone whose images came with an earlier sheet
  // lists none. `loaded` is how many images Tableau's shape manager holds, so that the harness
  // can tell a complete list (nothing was loaded before this sheet) from one that may lack those.
  function customShapes() {
    const model = window.tab && tab.ApplicationModel && tab.ApplicationModel.get_instance();
    const holder = model && findKeyed(model, 'zonesModel', 6);
    if (!holder) throw new Error("Tableau's zones model was not found");
    const manager = typeof model.get_shapeManager === 'function' ? model.get_shapeManager() : null;
    const loaded = manager && typeof manager.get_imageKeys === 'function' ? manager.get_imageKeys() : null;
    if (!Array.isArray(loaded)) throw new Error("Tableau's shape manager was not found");
    const shown = new Set(
      [...document.querySelectorAll('.tab-zone')].filter(visible).map(zoneOf).filter((id) => id !== null),
    );
    const found = new Map();
    for (const [id, candidates] of zoneModels(model)) {
      if (!shown.has(id)) continue;
      const withShapes = candidates
        .map((zone) => {
          const scene = findKeyed(zone, 'markShapeList', 5);
          const list = scene && Array.isArray(scene.markShapeList) ? scene.markShapeList : [];
          return list
            .filter((s) => s && typeof s.image === 'string' && s.image.length > 0)
            .map((s) => ({ image: s.image }));
        })
        .filter((shapes) => shapes.length);
      if (withShapes.length > 1) throw new Error(`${withShapes.length} zones of the model with id ${id} hold shapes`);
      if (withShapes.length) found.set(id, withShapes[0]);
    }
    const zones = [...found].sort((a, b) => a[0] - b[0]).map(([zone, shapes]) => ({ zone, shapes }));
    return { zones, loaded: loaded.length };
  }

  // ---- mark labels -----------------------------------------------------------------------------

  // At most this many labelled marks are read per zone; a zone with more fails `tooMany`.
  const LABEL_CAP = 5000;

  // The text Tableau draws for each mark of each visible viz zone, as its scene in the
  // application model holds it: already formatted, laid out in runs (one per drawn line and
  // style, wrapping done), each run with its style and its baseline origin. Two layers carry text:
  // - `label`: mark labels, in the scene's label store (`LabelStore.PDMarks`). Tableau lays them
  //   out before sending them, so a label it hides for overlap is not there. The mark's anchor is
  //   the label box's bottom-left corner.
  // - `text`: the marks of a text mark type (text tables, KPI cards), in the zone's main scene
  //   (the `PDMarks` beside `AxisOutput`) with a `TextRunTable`. The anchor is the cell's centre.
  // A scene's mark tables are keyed by their pane's key (`Viewpoint.PerPaneExtents.PaneKey`);
  // a mark's `x`/`y` are in the pane's domain units and map linearly onto the pane's pixels.
  // Each mark is joined to its dimension values through the zone's pane data
  // (`vizData.paneColumnsData`), as the highlight reader does; the cells' forms are described in
  // `highlights.js` and decoded by the harness.
  //
  // Returns `{ status, value }` itself (the failure reasons are its own): `noModel` without the
  // application model; otherwise per visible viz zone `{ zone, status, message }` with status
  // `captured` (and `columns`, `styles`, `marks`), `notFound`, `serverRendered`, `tooMany` or
  // `inconsistent`; `ms` is how long the reading took.
  function labelSection(origin) {
    const started = performance.now();
    try {
      const model = window.tab && tab.ApplicationModel && tab.ApplicationModel.get_instance();
      const holder = model && findKeyed(model, 'zonesModel', 6);
      if (!holder) {
        return { status: 'failed', value: { reason: 'noModel', message: "Tableau's zones model was not found" } };
      }
      const byId = zoneModels(model);
      const segments = model.pm && model.pm.dataDictionary && model.pm.dataDictionary.dataSegments;
      const dictionary = {};
      for (const key of Object.keys(segments || {}).map(Number).sort((a, b) => a - b)) {
        for (const column of segments[key].dataColumns || []) {
          (dictionary[column.dataType] = dictionary[column.dataType] || []).push(...column.dataValues);
        }
      }
      const zones = [...document.querySelectorAll('.tab-zone')]
        .filter((element) => kindOf(element) === 'viz' && visible(element))
        .map((element) => ({ id: zoneOf(element), element }))
        .filter((z) => z.id !== null)
        .sort((a, b) => a.id - b.id)
        .map(({ id, element }) => {
          try {
            return { zone: id, ...zoneLabels(byId.get(id) || [], element, origin, dictionary) };
          } catch (error) {
            return { zone: id, status: 'inconsistent', message: String((error && error.message) || error) };
          }
        });
      return { status: 'captured', value: { zones, ms: Math.round(performance.now() - started) } };
    } catch (error) {
      return { status: 'failed', value: { reason: 'invalidResult', message: String((error && error.message) || error) } };
    }
  }

  // `candidates` are the model's zones with the zone's id (see `zoneModels`); the one holding a
  // scene is read, and more than one is `inconsistent`.
  function zoneLabels(candidates, element, origin, dictionary) {
    const failed = (status, message) => ({ status, message });
    if (!candidates.length) return failed('notFound', "Tableau's zones model has no such zone");
    const scenes = candidates
      .map((zone) => ({ zone, scene: findKeyed(zone, 'LabelStore', 4), main: findKeyed(zone, 'AxisOutput', 4) }))
      .filter((s) => s.scene || s.main);
    if (scenes.length > 1) return failed('inconsistent', `${scenes.length} zones of the model with this id hold a scene`);
    const { zone, scene, main } = scenes[0] || {};
    if (!scene && !main) {
      return imageTiles(element)
        ? failed('serverRendered', 'Tableau rendered the view on its server as images: the page holds no scene')
        : failed('notFound', 'the zone has no scene in the model');
    }
    const extents = main && main.Viewpoint && main.Viewpoint.PerPaneExtents;
    if (!extents || !extents.PaneKey) return failed('notFound', "the zone's scene has no pane extents");
    const view = element.querySelector('.tab-tvView');
    if (!view) return failed('notFound', 'the zone has no view element to place the labels in');
    const box = view.getBoundingClientRect();
    const scroller = element.querySelector('.tvScrollContainer');
    const left = box.left - (scroller ? scroller.scrollLeft : 0) - origin.x;
    const top = box.top - (scroller ? scroller.scrollTop : 0) - origin.y;

    const tables = [];
    for (const [key, pd] of Object.entries((scene && scene.LabelStore && scene.LabelStore.PDMarks) || {})) {
      tables.push(['label', key, pd]);
    }
    for (const [key, pd] of Object.entries(main.PDMarks || {})) {
      if (pd && pd.TextRunTable && pd.Encodings && pd.Encodings.text_run_offset) tables.push(['text', key, pd]);
    }
    let total = 0;
    for (const [, , pd] of tables) total += ((pd.Encodings && pd.Encodings.tuple_id) || []).length;
    if (total > LABEL_CAP) return failed('tooMany', `${total} labelled marks, more than the ${LABEL_CAP} read per zone`);

    const styles = [];
    const styleIndex = new Map();
    const marks = [];
    // A mark table is keyed by its panes' key, which every pane of a row or column of small
    // multiples shares; each mark then says which pane it is in (pane_row, pane_col).
    const paneKeys = Array.from(extents.PaneKey, String);
    const scales = new Map();
    const scale = (p) => {
      if (!scales.has(p)) {
        const x = (extents.pane_px_right[p] - extents.pane_px_left[p]) / (extents.DomainRight[p] - extents.DomainLeft[p]);
        const y = (extents.pane_px_bottom[p] - extents.pane_px_top[p]) / (extents.DomainBottom[p] - extents.DomainTop[p]);
        if (!Number.isFinite(x) || !Number.isFinite(y)) throw new Error(`pane ${p} has an empty domain`);
        scales.set(p, { x, y });
      }
      return scales.get(p);
    };
    for (const [layer, key, pd] of tables) {
      const panes = paneKeys.flatMap((k, p) => (k === key ? [p] : []));
      if (!panes.length) return failed('inconsistent', `a ${layer} table's pane key ${key} names no pane of the scene`);
      const e = pd.Encodings || {};
      // A label table does not say which pane a mark is in: the mark table of the same key does,
      // for the same tuple id.
      const marksOf = !e.pane_row && panes.length > 1 ? (main.PDMarks || {})[key] : null;
      const where = marksOf && marksOf.Encodings && marksOf.Encodings.pane_row ? marksOf.Encodings : e;
      const row = new Map();
      if (where !== e) {
        for (let j = 0; j < where.tuple_id.length; j++) {
          const at = `[${where.pane_row[j]}, ${where.pane_col[j]}]`;
          const before = row.get(where.tuple_id[j]);
          row.set(where.tuple_id[j], before === undefined || before === at ? at : null);
        }
      }
      const paneOf = (i) => {
        let r, c;
        if (where === e && e.pane_row && e.pane_col) {
          r = e.pane_row[i]; c = e.pane_col[i];
        } else if (where !== e) {
          const at = row.get(e.tuple_id[i]);
          if (!at) throw new Error(`a ${layer} mark's tuple ${e.tuple_id[i]} is ${at === null ? 'in several panes' : 'not a mark'} of its table`);
          [r, c] = JSON.parse(at);
        } else if (panes.length === 1) {
          return panes[0];
        } else {
          throw new Error(`a ${layer} table spans ${panes.length} panes and its marks do not say which`);
        }
        const found = panes.filter((p) => extents.pane_row[p] === r && extents.pane_col[p] === c);
        if (found.length !== 1) {
          throw new Error(`a ${layer} mark's pane [${r}, ${c}] is ${found.length ? 'ambiguous' : 'not'} a pane of its table`);
        }
        return found[0];
      };
      const runs = pd.TextRunTable;
      const table = pd.TextStyleTable;
      if (!runs || !table || !e.tuple_id || !e.text_run_offset) {
        return failed('inconsistent', `a ${layer} table lacks its runs, styles or tuple ids`);
      }
      const local = new Map();
      const style = (s) => {
        if (local.has(s)) return local.get(s);
        if (s >= table.font.length) throw new Error(`a run names style ${s} of ${table.font.length}`);
        const color = table.text_style_color[s] >>> 0;
        const entry = {
          fontFamily: table.font[s], fontSizePt: table.font_size[s],
          weight: table.font_weight[s], fontStyle: table.font_style[s],
          underline: !!(table.underline && table.underline[s]), strikethrough: !!(table.strikethrough && table.strikethrough[s]),
          color: rgbHex((color >>> 16) & 255, (color >>> 8) & 255, color & 255), alpha: color >>> 24,
          orientation: table.text_orientation ? table.text_orientation[s] : null,
        };
        const id = JSON.stringify(entry);
        if (!styleIndex.has(id)) { styleIndex.set(id, styles.length); styles.push(entry); }
        local.set(s, styleIndex.get(id));
        return styleIndex.get(id);
      };
      for (let i = 0; i < e.tuple_id.length; i++) {
        const offset = e.text_run_offset[i], count = e.text_run_count[i];
        if (!count) continue;
        const p = paneOf(i);
        const { x: scaleX, y: scaleY } = scale(p);
        const ax = left + extents.pane_px_left[p] + (e.x[i] - extents.DomainLeft[p]) * scaleX;
        const ay = top + extents.pane_px_top[p] + (e.y[i] - extents.DomainTop[p]) * scaleY;
        const w = e.width[i], h = e.height[i];
        const rect = layer === 'label'
          ? { x: round(ax), y: round(ay - h), width: round(w), height: round(h) }
          : { x: round(ax - w / 2), y: round(ay - h / 2), width: round(w), height: round(h) };
        const list = [];
        for (let j = offset; j < offset + count; j++) {
          if (j >= runs.text_run.length) throw new Error(`a mark names run ${j} of ${runs.text_run.length}`);
          list.push({ text: runs.text_run[j], x: round(ax + runs.text_run_x[j]), y: round(ay + runs.text_run_y[j]), style: style(runs.text_style_id[j]) });
        }
        if (list.every((run) => run.text === '')) continue;
        marks.push({ layer, tuple: e.tuple_id[i], pane: [extents.pane_row[p], extents.pane_col[p]], rect, runs: list });
      }
    }
    const { columns, cells } = labelCells(zone, marks, dictionary);
    for (const mark of marks) mark.cells = cells.get(mark.tuple) || null;
    return { status: 'captured', columns, styles, marks };
  }

  // The zone's dimension columns, and per tuple id of `marks` its cells in every pane that holds
  // it: `[{ columns, cells }]`, `columns` indices into the zone's columns.
  function labelCells(zone, marks, dictionary) {
    const cells = new Map();
    if (!marks.length) return { columns: [], cells };
    const holder = findKeyed(zone, 'vizData', 4);
    const data = holder && holder.vizData && holder.vizData.paneColumnsData;
    if (!data) return { columns: [], cells };
    const all = data.vizDataColumns || [];
    const tupleColumn = all.find((c) => c.fn === '[system:visual].[tuple_id]');
    const dimensions = all.filter((c) => c !== tupleColumn && c.fieldRole === 'dimension');
    const strings = dictionary.cstring || [];
    const value = (v) => (typeof v === 'number' && !Number.isFinite(v) ? ['n', String(v)] : v === undefined ? ['x'] : ['v', v]);
    const wanted = new Set(marks.map((m) => m.tuple));
    (data.paneColumnsList || []).forEach((pane, index) => {
      const of = (c) => {
        const k = (c.paneIndices || []).indexOf(index);
        return k < 0 ? undefined : pane.vizPaneColumns[c.columnIndices[k]];
      };
      const present = dimensions.map((c, i) => (of(c) ? i : -1)).filter((i) => i >= 0);
      const ids = (tupleColumn && of(tupleColumn) && of(tupleColumn).tupleIds) || [];
      ids.forEach((tupleId, row) => {
        if (!wanted.has(tupleId)) return;
        const rowCells = present.map((i) => {
          const c = dimensions[i];
          const column = of(c);
          const vi = (column.valueIndices || [])[row];
          if (vi !== undefined) return value((dictionary[c.dataType] || [])[vi]);
          const ai = (column.aliasIndices || [])[row];
          if (ai === undefined) return ['x'];
          if (ai < 0) return strings[-ai - 1] === undefined ? ['x'] : ['f', strings[-ai - 1]];
          return strings[ai] === undefined ? ['x'] : ['a', strings[ai]];
        });
        if (!cells.has(tupleId)) cells.set(tupleId, []);
        cells.get(tupleId).push({ columns: present, cells: rowCells });
      });
    });
    return { columns: dimensions.map((c) => ({ fn: c.fn, caption: c.fieldCaption, dataType: c.dataType })), cells };
  }

  // ---- display order --------------------------------------------------------------------------

  // At most this many header members are read per zone; a zone with more fails `tooMany`.
  const ORDER_CAP = 10000;

  // The order in which Tableau displays each visible viz zone's discrete headers, from the
  // header tree of the zone's main scene (`SceneMargin`, beside `AxisOutput`), per side (`Y` the
  // rows, `X` the columns):
  // - `{X,Y}Nodes.Level`: the tree's nodes in display order, depth first, the root (level -1)
  //   first. Its parent indices are not filled in (-1 throughout), so a node's parent is the
  //   nearest earlier node one level up.
  // - `Styles.{X,Y}FullNodeLabels`: each node's text, aliases applied; `Elided…` the text as
  //   drawn when Tableau shortened it. Absent when no level of the side is shown.
  // - `Layout.{X,Y}ElementsLayout`: each node's offset and length along the side, over the
  //   whole extent, members scrolled out of view included (the root spans all of it).
  // - `Layout.SceneMarginLayout`: the margin's fields; a discrete header has element type 2, and
  //   its depth is its tree level. Locations 0 and 1 (top, bottom) are the columns', 2 and 3
  //   (right, left) the rows'. Deeper tree levels without a header are an axis's panes. A header
  //   whose `PixelSize` (its band's thickness) is 0 is hidden; its members keep their text when
  //   the side has texts (a side with every level hidden has none).
  // The tree is the one on screen: re-read after a scenario step, it is that step's order.
  //
  // Returns `{ status, value }` itself, like `labelSection`: `noModel` without the application
  // model; otherwise per visible viz zone `{ zone, status, message }` with status `captured` (and
  // `rows`, `columns`), `notFound`, `serverRendered`, `tooMany` or `inconsistent`.
  function orderSection() {
    const started = performance.now();
    try {
      const model = window.tab && tab.ApplicationModel && tab.ApplicationModel.get_instance();
      const holder = model && findKeyed(model, 'zonesModel', 6);
      if (!holder) {
        return { status: 'failed', value: { reason: 'noModel', message: "Tableau's zones model was not found" } };
      }
      const byId = zoneModels(model);
      const zones = [...document.querySelectorAll('.tab-zone')]
        .filter((element) => kindOf(element) === 'viz' && visible(element))
        .map((element) => ({ id: zoneOf(element), element }))
        .filter((z) => z.id !== null)
        .sort((a, b) => a.id - b.id)
        .map(({ id, element }) => {
          try {
            return { zone: id, ...zoneOrder(byId.get(id) || [], element) };
          } catch (error) {
            return { zone: id, status: 'inconsistent', message: String((error && error.message) || error) };
          }
        });
      return { status: 'captured', value: { zones, ms: Math.round(performance.now() - started) } };
    } catch (error) {
      return { status: 'failed', value: { reason: 'invalidResult', message: String((error && error.message) || error) } };
    }
  }

  function zoneOrder(candidates, element) {
    const failed = (status, message) => ({ status, message });
    if (!candidates.length) return failed('notFound', "Tableau's zones model has no such zone");
    const scenes = candidates.map((zone) => findKeyed(zone, 'AxisOutput', 4)).filter(Boolean);
    if (scenes.length > 1) return failed('inconsistent', `${scenes.length} zones of the model with this id hold a scene`);
    if (!scenes.length) {
      return imageTiles(element)
        ? failed('serverRendered', 'Tableau rendered the view on its server as images: the page holds no scene')
        : failed('notFound', 'the zone has no scene in the model');
    }
    const margin = scenes[0].SceneMargin;
    if (!margin || !margin.Layout) return failed('notFound', "the zone's scene has no header tree");
    const fields = margin.Layout.SceneMarginLayout || {};
    const count = (side) => ((margin[`${side}Nodes`] || {}).Level || []).length;
    const total = count('X') + count('Y');
    if (total > ORDER_CAP) return failed('tooMany', `${total} header nodes, more than the ${ORDER_CAP} read per zone`);
    const LOCATIONS = ['top', 'bottom', 'right', 'left'];
    const side = (name, locations) => {
      const styles = margin.Styles || {};
      const full = styles[`${name}FullNodeLabels`];
      const thickness = fields.PixelSize || [];
      const levels = [];
      (fields.ElementType || []).forEach((type, i) => {
        const location = fields.SceneMarginLocation[i];
        if (type !== 2 || !locations.includes(location)) return;
        const depth = fields.HeaderDepth[i];
        if (levels[depth]) throw new Error(`two ${name} headers at depth ${depth}`);
        levels[depth] = {
          field: fields.FieldName[i], caption: fields.FieldNameText[i],
          hidden: !full || thickness[i] === 0,
          location: LOCATIONS[location],
        };
      });
      if (levels.length !== Object.keys(levels).length) throw new Error(`the ${name} headers skip a depth`);
      const nodes = margin[`${name}Nodes`] || {};
      const level = Array.from(nodes.Level || []);
      const layout = (margin.Layout[`${name}ElementsLayout`]) || {};
      const offset = Array.from(layout.AlongDirectionPixelOffset || []);
      const size = Array.from(layout.AlongDirectionPixelSize || []);
      const elided = styles[`Elided${name}NodeLabels`];
      if (!level.length) {
        if (levels.length) throw new Error(`the ${name} side has headers and no tree`);
        return { levels, members: [], extent: 0 };
      }
      if (offset.length !== level.length || size.length !== level.length) throw new Error(`the ${name} tree's layout does not match its nodes`);
      if (full && full.length !== level.length) throw new Error(`the ${name} tree has ${full.length} texts for ${level.length} nodes`);
      if (level[0] !== -1) throw new Error(`the ${name} tree does not start at its root`);
      const members = [];
      const open = []; // per level, the index in `members` of the last member seen at it
      for (let n = 1; n < level.length; n++) {
        const l = level[n];
        if (l < 0 || l > open.length) throw new Error(`the ${name} tree's node ${n} skips from level ${open.length - 1} to ${l}`);
        open.length = l;
        open.push(null);
        if (l >= levels.length) continue; // an axis's pane, not a header member
        const parent = l === 0 ? null : open[l - 1];
        const text = full ? String(full[n]) : null;
        const member = { level: l, parent, text, offset: round(offset[n]), size: round(size[n]) };
        if (text !== null && elided && elided.length === level.length && String(elided[n]) !== text) member.drawn = String(elided[n]);
        open[l] = members.length;
        members.push(member);
      }
      return { levels, members, extent: round(size[0]) };
    };
    return { status: 'captured', rows: side('Y', [2, 3]), columns: side('X', [0, 1]) };
  }

  // The text of an error Tableau shows in place of the view (an alert over the dashboard, for
  // example when a data source cannot be read: the views underneath are hidden), or null. The
  // data capture asks the same with view-error.js; keep the selectors together.
  function viewError() {
    for (const alert of document.querySelectorAll('#auth-overlay [role="alert"], .tb-data-source-error-container')) {
      const text = (alert.innerText || alert.textContent || '').replace(/\s+/g, ' ').trim();
      if (text && visible(alert)) return text.slice(0, 400);
    }
    return null;
  }

  // Everything about the sheet on screen except tooltips and the marks' pixels.
  function read() {
    const error = viewError();
    const origin = bounds();
    if (!origin) return { bounds: null, viewError: error };
    return {
      bounds: origin,
      viewError: error,
      zones: zones(origin),
      texts: section(() => texts(origin)),
      legends: section(legends),
      controls: section(controls),
      axes: section(() => axes(origin)),
      panes: section(() => paneInventory(origin)),
      fonts: section(fonts),
      customShapes: section(customShapes),
      labels: labelSection(origin),
      order: orderSection(),
    };
  }

  window.__rfmEvidence = { read, markPoints, totalPoints, holes, tooltip, viewRect, cursorAt, dismissErrors, bounds, isolate, customShapes, zoneRect, vizZones, reveal, unreveal, listMembers, sliderAt };
})();
