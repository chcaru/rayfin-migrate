// The oracle's highlight reader: runs inside Tableau's own frame and reads which marks Tableau
// highlights on the dashboard's zones, from Tableau's application model (`tab.ApplicationModel`).
// The Embedding API has no call for it.
//
// The harness evaluates this file as a function expression and calls it with
// `{ zones: [<dashboard object id>, ...] }`. It returns plain JSON and never throws:
// `{ missing: <why> }` when the model is not found, or when a zone drawn in the browser lists
// highlighted tuples and the data dictionary is not found (a view holds none while no zone has
// data in the browser: every zone drawn on the server, or no marks at all), otherwise
// `{ zones: { <id>: <zone> } }` with, per requested zone, `null` when the zone has no selection
// model, or:
// - `serverRendered`: whether the zone is drawn as image tiles from Tableau's server. Tableau
//   then draws the highlighting into the images and its model's lists can be empty while marks
//   are highlighted (seen after a second selection through the Embedding API), so the harness
//   does not take an empty list from such a zone to mean that nothing is highlighted;
// - `tuples`: the tuple ids Tableau lists as highlighted (the brushing entry of type `tuples`);
// - `others`: the other kinds of highlighting that are not empty (for example `nodes`, a header);
// - `columns`: the zone's dimension columns, `{ fn, caption, dataType }`;
// - `panes`: per pane of the zone, `{ columns, rows, ids, axes }`: the indices (into `columns`) of
//   the dimensions the pane carries; the highlighted tuples found in it, `{ tupleId, cells }`,
//   one cell per column the pane carries: `['v', value]` a value of the data dictionary
//   (`['n', 'NaN']` and so on for a non-finite number), `['a', value]` a value reached through
//   an alias index into the dictionary's strings, `['f', text]` a display alias only (no native
//   value), `['x']` nothing (an index points outside the dictionary); every tuple id the pane
//   draws, in the pane's order (highlighted or not); and the fields on its axes (the pane
//   descriptor's `xFields` and `yFields`), which tell a highlighted tuple no pane draws apart.
// The harness decides what decodes: the rules are in `highlights.rs`.
//
// What this relies on (observed on Tableau Public; none of it is a public API), found by the
// data's own names, not by the minified path:
// - `zonesModel` holds the zones keyed `z_<N>`, N the Embedding API's dashboard object id;
// - a zone's selection model has `brushingSelectionList: [{ selectionType, objectIds }]`;
// - a zone's `vizData.paneColumnsData` has `vizDataColumns` (`fn`, `fieldCaption`, `dataType`,
//   `fieldRole`, and per pane its `paneIndices` and `columnIndices`) and `paneColumnsList`, whose
//   `vizPaneColumns` hold per column `tupleIds`, `valueIndices` and `aliasIndices`, and whose
//   `paneDescriptor` names the fields on the pane's axes (`xFields`, `yFields`);
// - `pm.dataDictionary.dataSegments` holds the values, per data type, in segment order.
(function highlights({ zones }) {
  // The first object under `root` (breadth first, at most `depth` levels down) that has an own
  // property `key`, or null.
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

  // Whether the zone with dashboard object id `id` shows image tiles drawn on Tableau's server
  // (the same test as the evidence reader's).
  function imageTiles(id) {
    const element = document.getElementById(`tabZoneId${id}`);
    if (!element) return false;
    return [...element.querySelectorAll('.tab-tvView img, .tab-tvXLabel img, .tab-tvYLabel img, .tab-tvTLSpacer img')]
      .some((img) => {
        const box = img.getBoundingClientRect();
        return box.width > 0 && box.height > 0 && !img.closest('.tvBackgroundContainer')
          && /^blob:|^data:|tile|image/i.test(img.getAttribute('src') || '');
      });
  }

  // Non-finite numbers do not survive JSON.
  function value(v) {
    if (typeof v === 'number' && !Number.isFinite(v)) return ['n', String(v)];
    return v === undefined ? ['x'] : ['v', v];
  }

  try {
    const model = window.tab && tab.ApplicationModel && tab.ApplicationModel.get_instance();
    if (!model) return { missing: "Tableau's application model was not found" };
    const holder = findKeyed(model, 'zonesModel', 6);
    if (!holder) return { missing: "Tableau's zones model was not found" };
    // The dictionary is needed only to decode highlighted tuples. A view holds none while no zone
    // has data in the browser (every zone drawn on the server, or no marks at all).
    const segments = model.pm && model.pm.dataDictionary && model.pm.dataDictionary.dataSegments;

    // The dictionary's values per data type: each segment's columns, in segment order.
    const dictionary = {};
    for (const key of Object.keys(segments || {}).map(Number).sort((a, b) => a - b)) {
      for (const column of segments[key].dataColumns || []) {
        (dictionary[column.dataType] = dictionary[column.dataType] || []).push(...column.dataValues);
      }
    }
    const strings = dictionary.cstring || [];

    const byKey = {};
    for (const group of Object.values(holder.zonesModel || {})) {
      if (group && typeof group === 'object') Object.assign(byKey, group);
    }

    const out = {};
    for (const id of zones) {
      const zone = byKey[`z_${id}`];
      const selection = zone && findKeyed(zone, 'brushingSelectionList', 4);
      if (!selection) {
        out[id] = null;
        continue;
      }
      const list = selection.brushingSelectionList || [];
      const entry = list.find((e) => e && e.selectionType === 'tuples');
      const tuples = entry ? [...new Set(entry.objectIds || [])] : [];
      const others = list
        .filter((e) => e && e.selectionType !== 'tuples')
        .filter((e) => (e.objectIds || []).length || (e.selectedNodes || []).length)
        .map((e) => e.selectionType);
      const result = { serverRendered: imageTiles(id), tuples, others, columns: [], panes: [] };
      out[id] = result;
      if (!tuples.length || result.serverRendered) continue;
      if (!segments) return { missing: "Tableau's data dictionary was not found" };

      const holderData = findKeyed(zone, 'vizData', 4);
      const data = holderData && holderData.vizData && holderData.vizData.paneColumnsData;
      if (!data) continue;
      const wanted = new Set(tuples);
      const all = data.vizDataColumns || [];
      const tupleColumn = all.find((c) => c.fn === '[system:visual].[tuple_id]');
      const dimensions = all.filter((c) => c !== tupleColumn && c.fieldRole === 'dimension');
      result.columns = dimensions.map((c) => ({ fn: c.fn, caption: c.fieldCaption, dataType: c.dataType }));
      (data.paneColumnsList || []).forEach((pane, index) => {
        // A column's data in this pane, or undefined when the pane lacks the column.
        const of = (c) => {
          const k = (c.paneIndices || []).indexOf(index);
          return k < 0 ? undefined : pane.vizPaneColumns[c.columnIndices[k]];
        };
        const present = dimensions.map((c, i) => (of(c) ? i : -1)).filter((i) => i >= 0);
        const ids = (tupleColumn && of(tupleColumn) && of(tupleColumn).tupleIds) || [];
        // The fields on the pane's axes, as its descriptor names them.
        const descriptor = pane.paneDescriptor || {};
        const axes = [...(descriptor.xFields || []), ...(descriptor.yFields || [])]
          .filter((f) => typeof f === 'string');
        const rows = [];
        ids.forEach((tupleId, row) => {
          if (!wanted.has(tupleId)) return;
          const cells = present.map((i) => {
            const c = dimensions[i];
            const column = of(c);
            const vi = (column.valueIndices || [])[row];
            if (vi !== undefined) return value((dictionary[c.dataType] || [])[vi]);
            const ai = (column.aliasIndices || [])[row];
            if (ai === undefined) return ['x'];
            if (ai < 0) return strings[-ai - 1] === undefined ? ['x'] : ['f', strings[-ai - 1]];
            return strings[ai] === undefined ? ['x'] : ['a', strings[ai]];
          });
          rows.push({ tupleId, cells });
        });
        result.panes.push({ columns: present, rows, ids, axes });
      });
    }
    return { zones: out };
  } catch (error) {
    return { missing: `reading Tableau's model: ${String((error && error.message) || error)}` };
  }
})
