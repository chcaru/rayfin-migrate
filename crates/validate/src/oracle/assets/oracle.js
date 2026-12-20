// rayfin-migrate oracle: the page script that talks to Tableau.
//
// The harness (crates/validate/src/oracle) serves this script inline in a page that embeds one
// view with Tableau's Embedding API v3, then calls `window.rfmOracle.run(name, args)` through the
// DevTools protocol. Every function returns plain JSON (Tableau's objects expose their data
// through prototype getters, so nothing is returned as-is):
//
//   { ok: true,  value, ms }            on success
//   { ok: false, code, message, ms }    on failure
//
// `code` is one of the harness's failure reasons (`timeout`, `noColumns`, `storyContained`,
// `rowCountMismatch`, `rowCountLimited`, `noMatch`, `stepFailed`, `sheetNotFound`,
// `invalidResult`) or `apiError` for an error raised by Tableau, whose own error code then
// prefixes the message.
//
// Rules this script follows:
// - every Embedding API call is raced against a timer (`within`), so one stuck call cannot hang
//   the run;
// - a result without columns is a failure, never an empty table;
// - values are returned as [native, formatted] pairs with nulls as JSON null (Tableau itself
//   uses the string "%null%" for them), dates as {date}, date-times as {dateTime} and
//   non-finite numbers as {nonFinite}; anything else becomes {invalid}, which the harness turns
//   into a failure.
(() => {
  'use strict';

  const viz = document.getElementById('viz');

  // Load tracking. The listeners are registered before the Embedding API upgrades the element.
  const load = { interactiveMs: null, error: null };
  viz.addEventListener('firstinteractive', () => {
    load.interactiveMs = Math.round(performance.now());
  });
  viz.addEventListener('vizloaderror', (event) => {
    load.error = describe(event && event.detail) || 'vizloaderror';
  });

  // The story point most recently activated, in case `activeStoryPoint` lags behind.
  let lastStoryPoint = null;

  // Worksheets whose scene Tableau's server could not give, with its error: every failed request
  // opens an error dialog over the view, so a scene that failed once is not asked for again.
  const scenelessWorksheets = new Map();

  async function sceneOf(worksheet, timeoutMs) {
    const failed = scenelessWorksheets.get(worksheet.name);
    if (failed) throw failed;
    try {
      return await within(worksheet._worksheetImpl.getSceneInfoAsync(), timeoutMs, 'getSceneInfoAsync');
    } catch (error) {
      if (!(error instanceof OracleFailure && error.rfmCode === 'timeout')) scenelessWorksheets.set(worksheet.name, error);
      throw error;
    }
  }

  // Selections made in the page (a click on a mark), as Tableau announces them: a running count
  // and the recent events per worksheet. A selection step by click arms a count, clicks, and
  // then reads the events after it (`clickSelection`): the first that holds marks is the
  // click's, since an action of the mark may clear the selection again at once (a filter
  // action on the sheet itself, the "dummy highlight" idiom, announces an empty one next).
  const selectionEvents = { count: 0, recent: new Map() };
  // The parameters as clickArm read them, before a click.
  let clickParameters = [];
  viz.addEventListener('markselectionchanged', (event) => {
    const detail = event && event.detail;
    const worksheet = detail && detail.worksheet;
    if (!worksheet) return;
    selectionEvents.count += 1;
    const recent = selectionEvents.recent.get(worksheet.name) || [];
    recent.push({ seq: selectionEvents.count, detail });
    selectionEvents.recent.set(worksheet.name, recent.slice(-8));
  });

  class OracleFailure extends Error {
    constructor(code, message) {
      super(message);
      this.rfmCode = code;
    }
  }

  const fail = (code, message) => {
    throw new OracleFailure(code, message);
  };

  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

  const elapsed = (start) => Math.round(performance.now() - start);

  function describe(detail) {
    if (detail === null || detail === undefined) return '';
    if (typeof detail === 'string') return detail;
    const code = detail.errorCode || detail._errorCode;
    const message = detail.message || detail._message;
    if (code || message) return [code, message].filter(Boolean).join(': ');
    try {
      return JSON.stringify(detail);
    } catch {
      return String(detail);
    }
  }

  // Races an Embedding API promise against a timer.
  function within(promise, ms, label) {
    let timer;
    const timeout = new Promise((_, reject) => {
      timer = setTimeout(
        () => reject(new OracleFailure('timeout', `${label} did not complete within ${ms} ms`)),
        ms,
      );
    });
    return Promise.race([Promise.resolve(promise), timeout]).finally(() => clearTimeout(timer));
  }

  function errorInfo(error) {
    if (error instanceof OracleFailure) return { code: error.rfmCode, message: error.message };
    const message = String((error && error.message) || error);
    const code = error && typeof error.errorCode === 'string' ? error.errorCode : '';
    return {
      code: 'apiError',
      message: code && !message.startsWith(code) ? `${code}: ${message}` : message,
    };
  }

  // ---- values -------------------------------------------------------------------------------

  const DATE = /^(\d{4}-\d{2}-\d{2})$/;
  const DATE_TIME = /^(\d{4}-\d{2}-\d{2})[ T](\d{2}:\d{2}:\d{2}(?:\.\d+)?)/;
  const MIDNIGHT = /^00:00:00(?:\.0+)?$/;

  const isDateTimeType = (type) => type === 'date-time' || type === 'datetime';

  // The native value of a Tableau DataValue, typed by the column or parameter data type.
  function native(dataValue, dataType) {
    if (dataValue === null || dataValue === undefined) return { invalid: 'missing value' };
    const raw = dataValue.value;
    const nat = dataValue.nativeValue;
    if (raw === '%null%' || nat === null) return null;
    const value = nat === undefined ? raw : nat;
    if (value === null || value === undefined) return null;
    const type = String(dataType || '').toLowerCase();
    if (type === 'date' || isDateTimeType(type) || value instanceof Date) {
      return temporal(raw, value, type);
    }
    if (typeof value === 'number') {
      if (Number.isFinite(value)) return value;
      return { nonFinite: Number.isNaN(value) ? 'NaN' : value > 0 ? 'Infinity' : '-Infinity' };
    }
    if (typeof value === 'boolean' || typeof value === 'string') return value;
    return { invalid: `unsupported ${typeof value} value` };
  }

  // Dates: Tableau's raw value is the wall-clock text ("2024-01-31" or "2024-01-31 13:45:00");
  // its native Date object is that wall-clock time in UTC. The text is preferred.
  function temporal(raw, value, type) {
    const text = typeof raw === 'string' ? raw : typeof value === 'string' ? value : '';
    let match = DATE_TIME.exec(text);
    if (match) {
      if (type === 'date' && MIDNIGHT.test(match[2])) return { date: match[1] };
      return { dateTime: `${match[1]}T${match[2]}` };
    }
    match = DATE.exec(text);
    if (match) return isDateTimeType(type) ? { dateTime: `${match[1]}T00:00:00` } : { date: match[1] };
    if (value instanceof Date && !Number.isNaN(value.getTime())) {
      const iso = value.toISOString();
      if (type === 'date') return { date: iso.slice(0, 10) };
      return { dateTime: iso.slice(0, 23).replace(/\.000$/, '') };
    }
    return { invalid: `unrecognised ${type || 'date'} value ${JSON.stringify(text)}` };
  }

  function formatted(dataValue) {
    if (dataValue === null || dataValue === undefined) return '';
    const text = dataValue.formattedValue;
    if (typeof text === 'string') return text;
    return dataValue.value === undefined || dataValue.value === null ? '' : String(dataValue.value);
  }

  const cell = (dataValue, dataType) => [native(dataValue, dataType), formatted(dataValue)];

  // Converts a harness value ({date}, {dateTime} or a JSON scalar) for the Embedding API.
  function toTableau(value) {
    if (value && typeof value === 'object') {
      if (typeof value.date === 'string') return new Date(`${value.date}T00:00:00Z`);
      if (typeof value.dateTime === 'string') return new Date(`${value.dateTime}Z`);
      if (typeof value.nonFinite === 'string') return Number(value.nonFinite);
    }
    return value;
  }

  // Whether a parameter now holds the requested value.
  function holds(dataValue, requested, dataType) {
    const got = native(dataValue, dataType);
    if (requested === null) return got === null;
    if (typeof requested === 'object') return JSON.stringify(got) === JSON.stringify(requested);
    if (typeof requested === 'number') {
      return typeof got === 'number' && Math.abs(got - requested) <= 1e-9 * Math.max(1, Math.abs(requested));
    }
    if (typeof requested === 'boolean') return got === requested;
    // A string may name the raw value, the native value or the display string.
    return (
      dataValue.value === requested ||
      formatted(dataValue) === requested ||
      (got !== null && typeof got !== 'object' && String(got) === requested) ||
      (got !== null && typeof got === 'object' && (got.date === requested || got.dateTime === requested))
    );
  }

  // ---- sheets -------------------------------------------------------------------------------

  function workbook() {
    const book = viz.workbook;
    if (!book) fail('apiError', 'the view has no workbook yet');
    return book;
  }

  // The sheet whose worksheets are on screen: the active sheet, or for a story the sheet shown by
  // the active story point.
  function shown() {
    const sheet = workbook().activeSheet;
    if (sheet.sheetType !== 'story') return { sheet, story: null, point: null };
    const point = sheet.activeStoryPoint || lastStoryPoint;
    // A story point that holds no sheet (only its caption) reports a contained sheet with no
    // name: it shows nothing to read through the API.
    const contained = point ? point.containedSheet : null;
    return { sheet: contained && contained.name != null ? contained : null, story: sheet, point };
  }

  function worksheetsOf(sheet) {
    if (!sheet) return [];
    return sheet.sheetType === 'worksheet' ? [sheet] : sheet.worksheets || [];
  }

  function findWorksheet(name) {
    const { sheet } = shown();
    const found = worksheetsOf(sheet).find((worksheet) => worksheet.name === name);
    if (!found) {
      fail('sheetNotFound', `no worksheet ${JSON.stringify(name)} on ${JSON.stringify(sheet && sheet.name)}`);
    }
    return found;
  }

  const round = (number) => (typeof number === 'number' ? Math.round(number) : 0);
  const dims = (size) => (size ? { width: round(size.width), height: round(size.height) } : null);

  const column = (c) => ({ fieldName: c.fieldName, fieldId: c.fieldId || null, dataType: c.dataType });

  function parameter(p) {
    const allowable = p.allowableValues || {};
    return {
      name: p.name,
      id: p.id || null,
      dataType: p.dataType,
      current: cell(p.currentValue, p.dataType),
      allowable: {
        type: allowable.type,
        values: (allowable.allowableValues || []).map((v) => cell(v, p.dataType)),
        min: allowable.minValue ? cell(allowable.minValue, p.dataType) : null,
        max: allowable.maxValue ? cell(allowable.maxValue, p.dataType) : null,
        stepSize: typeof allowable.stepSize === 'number' ? allowable.stepSize : null,
        dateStepPeriod: allowable.dateStepPeriod || null,
      },
    };
  }

  function field(f) {
    let format = null;
    if (f.dataFormat && typeof f.dataFormat === 'object') {
      // Kept as plain JSON; the harness picks the keys it knows and reports the others.
      const { defaultOptions, ...others } = f.dataFormat;
      format = {
        options: defaultOptions ? JSON.parse(JSON.stringify(defaultOptions)) : null,
        otherKeys: Object.keys(others),
      };
    }
    return {
      name: f.name,
      fieldId: f.fieldId || null,
      aggregation: f.aggregation || null,
      role: f.role || null,
      columnType: f.columnType || null,
      dataType: f.dataType || null,
      calculated: typeof f.isCalculatedField === 'boolean' ? f.isCalculatedField : null,
      format,
    };
  }

  function filter(f) {
    return {
      fieldName: f.fieldName,
      fieldId: f.fieldId || null,
      filterType: f.filterType,
      allSelected: typeof f.isAllSelected === 'boolean' ? f.isAllSelected : null,
      exclude: typeof f.isExcludeMode === 'boolean' ? f.isExcludeMode : null,
      appliedValues: Array.isArray(f.appliedValues) ? f.appliedValues.map((v) => cell(v)) : null,
      min: f.minValue ? cell(f.minValue) : null,
      max: f.maxValue ? cell(f.maxValue) : null,
      includeNulls: typeof f.includeNullValues === 'boolean' ? f.includeNullValues : null,
      // A relative-date filter: the period and range Tableau reports, verbatim.
      relativeDate:
        f.filterType === 'relative-date' && f.periodType && f.rangeType
          ? {
              // A DataValue in the Embedding API; anything else is left out rather than guessed.
              anchorDate: f.anchorDate && typeof f.anchorDate === 'object' && 'value' in f.anchorDate ? cell(f.anchorDate) : null,
              periodType: f.periodType,
              rangeType: f.rangeType,
              rangeN: typeof f.rangeN === 'number' ? f.rangeN : null,
            }
          : null,
    };
  }

  function table(t) {
    const columns = t.columns || [];
    return {
      columns: columns.map(column),
      rows: (t.data || []).map((row) => row.map((c, j) => cell(c, columns[j] && columns[j].dataType))),
    };
  }

  // A filter's domain of one type (`database` or `relevant`): the members a categorical
  // filter lists, or a range filter's bounds; failures are kept per type.
  async function domain(f, type, timeoutMs) {
    try {
      const d = await within(f.getDomainAsync(type), timeoutMs, 'getDomainAsync');
      if (Array.isArray(d.values)) return { values: d.values.map((v) => cell(v)) };
      return { min: d.min ? cell(d.min) : null, max: d.max ? cell(d.max) : null };
    } catch (error) {
      return { error: errorInfo(error) };
    }
  }

  async function filterWithDomains(f, timeoutMs) {
    const out = filter(f);
    if (typeof f.getDomainAsync !== 'function') return out;
    out.domains = {
      database: await domain(f, 'database', timeoutMs),
      relevant: await domain(f, 'relevant', timeoutMs),
    };
    return out;
  }

  // One worksheet's filters (with their domains when asked), or why they could not be read;
  // `left()` is the time the read has left.
  async function filtersOf(worksheet, left, domains) {
    try {
      const list = await within(worksheet.getFiltersAsync(), left(), 'getFiltersAsync');
      const read = [];
      for (const f of list) read.push(domains ? await filterWithDomains(f, Math.max(1, left())) : filter(f));
      return { worksheet: worksheet.name, filters: read };
    } catch (error) {
      return { worksheet: worksheet.name, error: errorInfo(error) };
    }
  }

  // A read that keeps to `deadlineMs` (each call to `timeoutMs` as well), and the entry it
  // records for a worksheet it had no time left to read.
  function deadline(timeoutMs, deadlineMs) {
    const start = performance.now();
    const left = () => (deadlineMs === undefined ? timeoutMs : Math.min(timeoutMs, deadlineMs - (performance.now() - start)));
    const late = (worksheet) => ({
      worksheet: worksheet.name,
      error: { code: 'timeout', message: `not read: the state's read deadline of ${deadlineMs} ms had passed` },
    });
    return { left, late };
  }

  const countMarks = (marks) => (marks.data || []).reduce((sum, t) => sum + (t.data || []).length, 0);

  const SHOWN_TEXT =
    'a selection matches the text Tableau shows for a member (an alias, a month name), not its native value';

  // The values of a selection step that no selected mark holds in `field`, compared as a
  // parameter's value is (native, raw or shown text); undefined when no marks table has the field.
  function unmatchedValues(marks, field, values) {
    const cells = [];
    for (const t of marks.data || []) {
      const j = (t.columns || []).findIndex((c) => c.fieldName === field);
      if (j < 0) continue;
      for (const row of t.data || []) cells.push([row[j], t.columns[j].dataType]);
    }
    if (!cells.length) return undefined;
    return values.filter((value) => !cells.some(([dataValue, dataType]) => holds(dataValue, value, dataType)));
  }

  // ---- functions called by the harness ------------------------------------------------------

  const functions = {
    // Waits for Tableau's firstinteractive event; returns its time since navigation started.
    async waitReady({ timeoutMs }) {
      const start = performance.now();
      while (load.interactiveMs === null) {
        if (load.error) fail('apiError', `the view failed to load: ${load.error}`);
        if (performance.now() - start > timeoutMs) {
          const api = customElements.get('tableau-viz') ? 'loaded' : 'not loaded';
          fail('timeout', `the view did not become interactive within ${timeoutMs} ms (Embedding API ${api})`);
        }
        await sleep(50);
      }
      return { firstInteractiveMs: load.interactiveMs };
    },

    // The workbook, its published sheets and its parameters.
    async describe({ timeoutMs }) {
      const book = workbook();
      const parameters = await within(book.getParametersAsync(), timeoutMs, 'getParametersAsync');
      return {
        workbook: book.name,
        activeSheet: book.activeSheet.name,
        published: (book.publishedSheetsInfo || []).map((s) => ({
          name: s.name,
          sheetType: s.sheetType,
          index: s.index,
          hidden: !!s.isHidden,
          url: s.url || null,
        })),
        parameters: parameters.map(parameter),
      };
    },

    // The layout of the sheet on screen, and the story's points when the active sheet is a story.
    async layout() {
      const { sheet, story, point } = shown();
      const points = story
        ? (story.storyPointsInfo || []).map((info) => ({ index: info.index, caption: info.caption || '' }))
        : [];
      if (!sheet) {
        return { story: story ? { name: story.name, points, active: point ? point.index : null } : null, sheet: null };
      }
      const dashboard = sheet.sheetType === 'dashboard';
      const size = dashboard ? sheet.size : null;
      return {
        story: story ? { name: story.name, points, active: point ? point.index : null } : null,
        sheet: {
          name: sheet.name,
          sheetType: sheet.sheetType,
          size: size ? { behavior: size.behavior, minSize: dims(size.minSize), maxSize: dims(size.maxSize) } : null,
          objects: (dashboard ? sheet.objects || [] : []).map((o) => ({
            id: o.id,
            objectType: o.type,
            name: o.name || '',
            x: round(o.position && o.position.x),
            y: round(o.position && o.position.y),
            width: round(o.size && o.size.width),
            height: round(o.size && o.size.height),
            floating: !!o.isFloating,
            visible: o.isVisible !== false,
            worksheet: o.worksheet ? o.worksheet.name : null,
          })),
          worksheets: worksheetsOf(sheet).map((w) => w.name),
        },
      };
    },

    async activateSheet({ name, timeoutMs }) {
      const book = workbook();
      if (book.activeSheet.name === name) return { changed: false };
      await within(book.activateSheetAsync(name), timeoutMs, 'activateSheetAsync');
      if (workbook().activeSheet.name !== name) fail('stepFailed', `sheet ${JSON.stringify(name)} did not become active`);
      lastStoryPoint = null;
      return { changed: true };
    },

    async activateStoryPoint({ index, timeoutMs }) {
      const story = workbook().activeSheet;
      if (story.sheetType !== 'story') fail('invalidResult', 'the active sheet is not a story');
      lastStoryPoint = await within(story.activateStoryPointAsync(index), timeoutMs, 'activateStoryPointAsync');
      return { index };
    },

    // Reads a worksheet's summary data: all pages, native and formatted values, ignoring the
    // selection. `maxRows` (debugging only) stops early.
    async readWorksheet({ worksheet, maxRows, pageRows, timeoutMs, deadlineMs }) {
      const { story } = shown();
      const target = findWorksheet(worksheet);
      const start = performance.now();
      const options = { ignoreSelection: true, includeDataValuesOption: 'all-values' };
      const reader = await within(
        target.getSummaryDataReaderAsync(pageRows, options),
        timeoutMs,
        'getSummaryDataReaderAsync',
      );
      let columns = [];
      const rows = [];
      let limited = false;
      const cap = typeof maxRows === 'number' ? maxRows : Infinity;
      try {
        for (let page = 0; page < reader.pageCount && rows.length < cap; page++) {
          if (performance.now() - start > deadlineMs) {
            fail('timeout', `reading took longer than ${deadlineMs} ms (page ${page} of ${reader.pageCount})`);
          }
          const data = await within(reader.getPageAsync(page), timeoutMs, 'getPageAsync');
          if (page === 0) columns = data.columns || [];
          limited = limited || !!data.isTotalRowCountLimited;
          const types = columns.map((c) => c.dataType);
          for (const row of data.data || []) {
            if (rows.length >= cap) break;
            rows.push(row.map((c, j) => cell(c, types[j])));
          }
        }
        // An empty result still has columns; ask for them separately.
        if (!columns.length && reader.pageCount === 0 && typeof target.getSummaryColumnsInfoAsync === 'function') {
          columns = await within(target.getSummaryColumnsInfoAsync(), timeoutMs, 'getSummaryColumnsInfoAsync');
        }
      } finally {
        await within(reader.releaseAsync(), timeoutMs, 'releaseAsync').catch(() => {});
      }
      if (!columns.length) {
        if (story) {
          fail('storyContained', `the worksheet is shown by a story point and Tableau returns no summary data for it (${reader.pageCount} pages, ${reader.totalRowCount} rows)`);
        }
        // A view without marks: Tableau's reader counts nothing and Tableau names no column.
        if (reader.pageCount === 0 && reader.totalRowCount === 0) return { columns: [], rowCount: 0, rows: [], noMarks: true };
        fail('noColumns', `Tableau returned no columns (${reader.pageCount} pages, ${reader.totalRowCount} rows)`);
      }
      if (limited) fail('rowCountLimited', `Tableau capped the result at ${reader.totalRowCount} rows`);
      const total = reader.totalRowCount;
      if (rows.length !== Math.min(total, cap)) {
        fail('rowCountMismatch', `read ${rows.length} rows but Tableau reported ${total}`);
      }
      return { columns: columns.map(column), rowCount: total, rows };
    },

    // Tableau's own description of the chart: shelves, mark type per pane, fields per channel.
    async visualSpec({ worksheet, timeoutMs }) {
      const target = findWorksheet(worksheet);
      const spec = await within(target.getVisualSpecificationAsync(), timeoutMs, 'getVisualSpecificationAsync');
      return {
        rowFields: (spec.rowFields || []).map(field),
        columnFields: (spec.columnFields || []).map(field),
        activeMarksIndex: spec.activeMarksSpecificationIndex,
        marks: (spec.marksSpecifications || []).map((m) => ({
          primitiveType: m.primitiveType,
          encodings: (m.encodings || []).map((e) => ({ channel: e.type, field: e.field ? field(e.field) : null })),
        })),
      };
    },

    // The effective state: active sheet and story point, parameters, and the selections and
    // filters of the worksheets on screen. Selections and filters fail per worksheet. With
    // `domains`, each filter's database and relevant domains as well. The whole read keeps to
    // `deadlineMs`: a dashboard of many worksheets whose calls are each slow but within
    // `timeoutMs` would otherwise outlast the harness's wait and lose the whole state; past the
    // deadline, the worksheets not yet read are recorded as timed out instead.
    async state({ timeoutMs, deadlineMs, domains }) {
      const { left, late } = deadline(timeoutMs, deadlineMs);
      const book = workbook();
      const parameters = await within(book.getParametersAsync(), timeoutMs, 'getParametersAsync');
      const { sheet, story, point } = shown();
      const selections = [];
      const filters = [];
      for (const worksheet of worksheetsOf(sheet)) {
        if (left() <= 0) {
          selections.push(late(worksheet));
          filters.push(late(worksheet));
          continue;
        }
        try {
          const marks = await within(worksheet.getSelectedMarksAsync(), left(), 'getSelectedMarksAsync');
          const tables = (marks.data || []).map(table).filter((t) => t.rows.length);
          if (tables.length) selections.push({ worksheet: worksheet.name, tables });
        } catch (error) {
          selections.push({ worksheet: worksheet.name, error: errorInfo(error) });
        }
        filters.push(left() <= 0 ? late(worksheet) : await filtersOf(worksheet, left, domains));
      }
      return {
        activeSheet: book.activeSheet.name,
        storyPoint: story && point ? point.index : null,
        parameters: parameters.map((p) => ({ name: p.name, value: cell(p.currentValue, p.dataType) })),
        selections,
        filters,
      };
    },

    // The filters of the worksheets on screen that `skip` does not name, as `state` reads them:
    // the effective state's filters of the sheets a scenario visits after the active one.
    async sheetFilters({ timeoutMs, deadlineMs, domains, skip }) {
      const { left, late } = deadline(timeoutMs, deadlineMs);
      const known = new Set(skip || []);
      const filters = [];
      for (const worksheet of worksheetsOf(shown().sheet)) {
        if (known.has(worksheet.name)) continue;
        filters.push(left() <= 0 ? late(worksheet) : await filtersOf(worksheet, left, domains));
      }
      return { filters };
    },

    // Applies one scenario step and checks that it took effect. `applyMs` is Tableau's time.
    async applyStep({ step, timeoutMs }) {
      const book = workbook();
      const start = performance.now();
      switch (step.op) {
        case 'activateSheet': {
          await functions.activateSheet({ name: step.sheet, timeoutMs });
          return { applyMs: elapsed(start) };
        }
        case 'setParameter': {
          const before = (await within(book.getParametersAsync(), timeoutMs, 'getParametersAsync')).find(
            (p) => p.name === step.name,
          );
          if (!before) fail('noMatch', `no parameter ${JSON.stringify(step.name)}`);
          // Tableau rejects the native value of a list member that has a display alias
          // ("bad value: value-string"); it only accepts the member's formatted string.
          // So a list member is always sent as its formatted value.
          let sent = toTableau(step.value);
          const allowable = before.allowableValues;
          if (allowable && allowable.type === 'list') {
            const member = (allowable.allowableValues || []).find((m) => holds(m, step.value, before.dataType));
            if (!member) fail('noMatch', `${JSON.stringify(step.value)} is not an allowed value of the parameter`);
            sent = formatted(member);
          }
          const applyStart = performance.now();
          await within(book.changeParameterValueAsync(step.name, sent), timeoutMs, 'changeParameterValueAsync');
          const applyMs = elapsed(applyStart);
          const after = (await within(book.getParametersAsync(), timeoutMs, 'getParametersAsync')).find(
            (p) => p.name === step.name,
          );
          if (!after || !holds(after.currentValue, step.value, before.dataType)) {
            fail('stepFailed', `the parameter holds ${JSON.stringify(after && formatted(after.currentValue))} after being set to ${JSON.stringify(step.value)}`);
          }
          return { applyMs };
        }
        case 'selectMarks': {
          const target = findWorksheet(step.worksheet);
          const mode = { replace: 'select-replace', add: 'select-add', remove: 'select-remove' }[step.mode || 'replace'];
          const criteria = [{ fieldName: step.field, value: step.values.map(toTableau) }];
          // Every parameter's formatted value, by name.
          const parameterValues = async () =>
            new Map((await within(book.getParametersAsync(), timeoutMs, 'getParametersAsync')).map((p) => [p.name, formatted(p.currentValue)]));
          const parametersBefore = mode === 'select-remove' ? undefined : await parameterValues();
          const selectStart = performance.now();
          await within(target.selectMarksByValueAsync(criteria, mode), timeoutMs, 'selectMarksByValueAsync');
          const applyMs = elapsed(selectStart);
          if (mode === 'select-remove') return { applyMs };
          // Tableau accepts values that match nothing without an error; a selection must select,
          // or change a parameter: a parameter action can take the selection and the view it
          // changes then holds no selected mark. Which of the two happened is recorded.
          const marks = await within(target.getSelectedMarksAsync(), timeoutMs, 'getSelectedMarksAsync');
          const selectedMarks = countMarks(marks);
          const parametersAfter = await parameterValues();
          const parametersChanged = [...parametersAfter]
            .filter(([name, value]) => parametersBefore.get(name) !== value)
            .map(([name]) => name);
          const named = `selecting ${JSON.stringify(step.field)} = ${JSON.stringify(step.values)}`;
          if (!selectedMarks && !parametersChanged.length) fail('noMatch', `${named} selected no mark; ${SHOWN_TEXT}`);
          // Tableau selects the values that match and ignores the others, so a step that names a
          // value matching nothing would hold less than it names: every value must match a
          // selected mark. When a parameter action took the selection there is no mark to check.
          if (selectedMarks) {
            const unmatched = unmatchedValues(marks, step.field, step.values);
            if (!unmatched) {
              fail('stepFailed', `${named}: the selected marks have no column ${JSON.stringify(step.field)}, so the values cannot be checked`);
            }
            if (unmatched.length) {
              const which = unmatched.map((v) => JSON.stringify(v)).join(', ');
              fail('noMatch', `${named} selected ${selectedMarks} mark(s), none of which matches ${which}; ${SHOWN_TEXT}`);
            }
          }
          // The selected marks themselves too, as the state reads them: a later step can replace them.
          const tables = (marks.data || []).map(table).filter((t) => t.rows.length);
          return { applyMs, selectedMarks, parametersChanged, tables };
        }
        // Made by the harness (a click in the page), never by the page script.
        case 'selectByClick':
          return fail('invalidResult', 'a selection by click is made by the harness, not by applyStep');
        case 'clearSelection': {
          await within(findWorksheet(step.worksheet).clearSelectedMarksAsync(), timeoutMs, 'clearSelectedMarksAsync');
          return { applyMs: elapsed(start) };
        }
        case 'applyCategoricalFilter': {
          const target = findWorksheet(step.worksheet);
          await within(
            target.applyFilterAsync(step.field, step.values.map(toTableau), step.mode || 'replace', { isExcludeMode: !!step.exclude }),
            timeoutMs,
            'applyFilterAsync',
          );
          return { applyMs: elapsed(start) };
        }
        case 'clearFilter': {
          await within(findWorksheet(step.worksheet).clearFilterAsync(step.field), timeoutMs, 'clearFilterAsync');
          return { applyMs: elapsed(start) };
        }
        case 'applyRangeFilter': {
          const target = findWorksheet(step.worksheet);
          const options = {};
          if (step.min !== undefined) options.min = toTableau(step.min);
          if (step.max !== undefined) options.max = toTableau(step.max);
          if (step.nullOption) {
            options.nullOption = { nullValues: 'null-values', nonNullValues: 'non-null-values', allValues: 'all-values' }[step.nullOption];
          }
          await within(target.applyRangeFilterAsync(step.field, options), timeoutMs, 'applyRangeFilterAsync');
          return { applyMs: elapsed(start) };
        }
        case 'applyRelativeDateFilter': {
          const target = findWorksheet(step.worksheet);
          const periodType = step.period;
          const rangeType = { last: 'last', lastN: 'last-n', next: 'next', nextN: 'next-n', current: 'current', toDate: 'to-date' }[step.range];
          const options = { periodType, rangeType };
          if (step.rangeN !== undefined) options.rangeN = step.rangeN;
          if (step.anchorDate !== undefined) options.anchorDate = toTableau(step.anchorDate);
          await within(target.applyRelativeDateFilterAsync(step.field, options), timeoutMs, 'applyRelativeDateFilterAsync');
          const applyMs = elapsed(start);
          // Verified by what the worksheet reports afterwards: this period and range on the field.
          const filters = await within(target.getFiltersAsync(), timeoutMs, 'getFiltersAsync');
          const held = filters.find((f) => f.fieldName === step.field && f.filterType === 'relative-date');
          const named = `the relative-date filter on ${JSON.stringify(step.field)}`;
          if (!held) fail('stepFailed', `${named}: the worksheet reports no relative-date filter on the field`);
          const rangeOk = held.periodType === periodType && held.rangeType === rangeType;
          const countOk = step.rangeN === undefined || held.rangeN === step.rangeN;
          if (!rangeOk || !countOk) {
            fail('stepFailed', `${named} holds ${held.rangeType} ${held.rangeN ?? ''} ${held.periodType} after being set to ${rangeType} ${step.rangeN ?? ''} ${periodType}`);
          }
          return { applyMs };
        }
        default:
          return fail('invalidResult', `unknown step ${JSON.stringify(step.op)}`);
      }
    },

    // A selection step by click, in two halves around the harness's click (DevTools mouse events
    // on the view's frame). `clickArm` checks that the worksheet is on screen, keeps the
    // parameters' values (a parameter action of the mark can take the selection, and then the
    // changed parameter is what shows that the click acted) and returns the selection event
    // count to read from.
    async clickArm({ worksheet, timeoutMs }) {
      findWorksheet(worksheet);
      clickParameters = await within(workbook().getParametersAsync(), timeoutMs, 'getParametersAsync');
      return { since: selectionEvents.count, activeSheet: workbook().activeSheet.name };
    },

    // Sets back the parameters a click changed since `clickArm`, so that the next click meets
    // the view as it was. A list member is sent as its formatted value (see `setParameter`).
    async clickRestore({ timeoutMs }) {
      const book = workbook();
      const now = await within(book.getParametersAsync(), timeoutMs, 'getParametersAsync');
      const restored = [];
      for (const before of clickParameters) {
        const after = now.find((p) => p.name === before.name);
        if (!after || formatted(after.currentValue) === formatted(before.currentValue)) continue;
        const allowable = before.allowableValues;
        const sent =
          allowable && allowable.type === 'list'
            ? formatted(before.currentValue)
            : before.currentValue.nativeValue ?? before.currentValue.value;
        await within(book.changeParameterValueAsync(before.name, sent), timeoutMs, 'changeParameterValueAsync');
        restored.push(before.name);
      }
      return { restored };
    },

    // The marks the latest selection after `since` holds on `worksheet`, read from Tableau's
    // selection event (so even when a parameter action has taken the selection away again), or
    // `{ event: false }` while Tableau has announced none. With `values` (field caption to
    // value), `matches` says whether the selection is one mark holding them (one per marks
    // layer: a click on a dual-axis chart selects the mark on both axes, one table each),
    // `missing` lists the fields the marks do not carry, and `held` describes what the marks
    // hold for those fields (for the step's failure message).
    //
    // `parametersChanged` names the parameters whose value differs from `clickArm`'s, and
    // `parameterMatches` says, with `values`, whether one of them now holds a wanted value: the
    // mark of a parameter action that takes the selection is known by what it set.
    async clickSelection({ worksheet, since, values, timeoutMs }) {
      const activeSheet = workbook().activeSheet.name;
      const events = (selectionEvents.recent.get(worksheet) || []).filter((e) => e.seq > since);
      if (!events.length) return { event: false, activeSheet };
      const now = await within(workbook().getParametersAsync(), timeoutMs, 'getParametersAsync');
      const changed = now.filter((p) => {
        const before = clickParameters.find((b) => b.name === p.name);
        return !before || formatted(before.currentValue) !== formatted(p.currentValue);
      });
      const wanted = Object.values(values || {}).filter((v) => v !== null);
      const parameterMatches = changed.some((p) => wanted.some((v) => holds(p.currentValue, v, p.dataType)));
      let selected = [];
      for (const { detail } of events) {
        const marks = await within(detail.getMarksAsync(), timeoutMs, 'getMarksAsync');
        selected = (marks.data || []).filter((t) => (t.data || []).length);
        if (selected.length) break;
      }
      const count = selected.reduce((sum, t) => sum + t.data.length, 0);
      const oneMark = count > 0 && selected.every((t) => t.data.length === 1);
      const missing = new Set();
      const held = new Set();
      let matches = null;
      if (values) {
        matches = oneMark;
        for (const t of selected) {
          const columns = t.columns || [];
          for (const row of t.data) {
            const pairs = [];
            for (const [field, wanted] of Object.entries(values)) {
              const j = columns.findIndex((c) => c.fieldName === field);
              if (j < 0) {
                missing.add(field);
                matches = false;
                continue;
              }
              const value = native(row[j], columns[j].dataType);
              pairs.push(`${field} = ${JSON.stringify(value)}`);
              // A null mark holds only null, not the string Tableau formats it as.
              if (wanted !== null && value === null) matches = false;
              else if (!holds(row[j], wanted, columns[j].dataType)) matches = false;
            }
            held.add(pairs.join(', '));
          }
        }
      }
      return {
        event: true,
        activeSheet,
        marks: count,
        oneMark,
        tables: selected.map(table),
        matches,
        missing: [...missing],
        held: [...held],
        parametersChanged: changed.map((p) => p.name),
        parameterMatches,
      };
    },

    // ---- tooltip hovers (the evidence capture) ----

    // Tableau's scene of a worksheet on screen: every mark with its tuple id, its pane
    // ([row, column] of the pane grid) and its position in the worksheet's view, in CSS pixels
    // from the view's top-left corner (the scene gives a pane's rectangle and the mark's place in
    // it as fractions, with y counted upwards). Each mark also carries its pane's rectangle
    // (`rect`, [x, y, width, height] in the same pixels) and its place as fractions (`at`, y
    // counted upwards): where Tableau's hit test answers for the mark depends on them (a bar's
    // place is its end, a table cell's a corner). Read only: nothing on the page changes.
    async scene({ worksheet, timeoutMs }) {
      const ws = findWorksheet(worksheet);
      if (!ws._worksheetImpl || typeof ws._worksheetImpl.getSceneInfoAsync !== 'function') {
        fail('apiError', 'this Embedding API does not expose the scene of a worksheet');
      }
      const info = await sceneOf(ws, timeoutMs);
      const marks = [];
      const round = (v) => Math.round(v * 100) / 100;
      (info.panes || []).forEach((row, r) => row.forEach((pane, c) => {
        const rect = pane.paneRect;
        for (const mark of pane.marks || []) {
          const at = mark.markDomainPosition;
          marks.push({
            tuple: mark.tupleId,
            pane: [r, c],
            x: round(rect.x + at.x * rect.w),
            y: round(rect.y + (1 - at.y) * rect.h),
            rect: [rect.x, rect.y, rect.w, rect.h].map(round),
            at: [at.x, at.y].map((v) => Math.round(v * 1e6) / 1e6),
          });
        }
      }));
      return { marks };
    },

    // The values of marks by tuple id: selects them, reads the selection (one table per marks
    // layer, each row with its tuple id) and clears it. Selecting can fire the dashboard's
    // actions; the harness compares `signature` before and after and restores the state when
    // it moved.
    async identify({ worksheet, tuples, timeoutMs }) {
      const ws = findWorksheet(worksheet);
      const ids = tuples.map((tupleId) => ({ tupleId }));
      await within(ws._worksheetImpl.selectMarksByIdAsync(ids, 'select-replace'), timeoutMs, 'selectMarksByIdAsync');
      try {
        const marks = await within(ws.getSelectedMarksAsync(), timeoutMs, 'getSelectedMarksAsync');
        return {
          layers: (marks.data || []).map((t) => ({
            ...table(t),
            tuples: (t.data || []).map((_, i) => (t.marksInfo && t.marksInfo[i] ? t.marksInfo[i].tupleId : null)),
          })),
        };
      } finally {
        await within(ws.clearSelectedMarksAsync(), timeoutMs, 'clearSelectedMarksAsync');
      }
    },

    // A fingerprint of what the sheet on screen shows: the active sheet and story point, every
    // parameter's value, and per worksheet its marks (tuple ids and positions). Two equal
    // fingerprints mean that nothing an action can change has changed, except highlighting.
    async signature({ timeoutMs }) {
      const { sheet, point } = shown();
      const parts = [workbook().activeSheet.name, point ? String(point.index) : ''];
      // Every worksheet's scene at once: a dashboard can hold dozens.
      const scenes = await Promise.all(worksheetsOf(sheet).map(async (ws) => {
        let text;
        try {
          const info = await sceneOf(ws, timeoutMs);
          text = (info.panes || [])
            .map((row) => row.map((p) => (p.marks || [])
              .map((m) => `${m.tupleId}@${Math.round(m.markDomainPosition.x * 1000)},${Math.round(m.markDomainPosition.y * 1000)}`)
              .join(';')).join('|'))
            .join('/');
        } catch (error) {
          // The kind of error only: Tableau's message carries a time stamp and a request id,
          // which would make every reading of a worksheet it cannot describe differ.
          text = `error ${(error && typeof error.errorCode === 'string' && error.errorCode) || errorInfo(error).code}`;
        }
        return `${ws.name}: ${text}`;
      }));
      // Sorted, so that the order in which Tableau lists worksheets and parameters (which can
      // change after a revert) does not count as a change.
      parts.push(...scenes.sort());
      const parameters = await within(workbook().getParametersAsync(), timeoutMs, 'getParametersAsync');
      parts.push(...parameters.map((p) => `${p.name} = ${p.currentValue ? p.currentValue.formattedValue : ''}`).sort());
      return { signature: parts.join('\n') };
    },

    // Restores the original state: the original sheet, then Tableau's "revert all" (which
    // restores parameters, selections and filters but not the active sheet).
    async reset({ sheet, timeoutMs }) {
      const book = workbook();
      if (book.activeSheet.name !== sheet) {
        await within(book.activateSheetAsync(sheet), timeoutMs, 'activateSheetAsync');
      }
      await within(book.revertAllAsync(), timeoutMs, 'revertAllAsync');
      lastStoryPoint = null;
      return {};
    },
  };

  window.rfmOracle = {
    async run(name, args) {
      const start = performance.now();
      try {
        if (!Object.prototype.hasOwnProperty.call(functions, name)) fail('invalidResult', `unknown function ${name}`);
        const value = await functions[name](args || {});
        return { ok: true, value, ms: elapsed(start) };
      } catch (error) {
        return { ok: false, ...errorInfo(error), ms: elapsed(start) };
      }
    },
  };
})();
