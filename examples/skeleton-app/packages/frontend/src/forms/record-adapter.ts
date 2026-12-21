import {
  ExactNumber,
  readRecordsJson,
  type EntityDef,
  type FieldValue,
  type FilterTerm,
  type OrderTerm,
  type RecordReader,
  type RecordRow,
  type RowPage,
} from '@rayfin-migrate/kit';

export interface ReaderEntity extends EntityDef {
  readonly fields: readonly { readonly name: string; readonly exact?: boolean; readonly date?: boolean }[];
}

interface PageRequest {
  readonly filter?: readonly FilterTerm[] | undefined;
  readonly order?: readonly OrderTerm[] | undefined;
  readonly first: number;
  readonly after?: string | undefined;
}

interface TypedPage {
  readonly items: readonly unknown[];
  readonly endCursor?: string | null;
  readonly hasNextPage: boolean;
}

/** Bind each input identity to the corresponding generated typed client. */
export interface TypedRecordReads<Client> {
  readonly entity: string;
  readonly fields: Readonly<Record<string, string>>;
  page(client: Client, request: PageRequest): Promise<TypedPage>;
  aggregate(client: Client, request: Parameters<RecordReader['aggregate']>[0]): Promise<unknown>;
  readonly count?: {
    /** Input field guaranteed non-null, for an entity without a key. */
    readonly nonNullField?: string;
    read(client: Client, request: { readonly field: string; readonly filter: readonly FilterTerm[] | undefined }): Promise<number>;
  };
}

export interface PageReader extends RecordReader {
  pagesRead(): number;
}

type BindingProblem = 'missingBinding' | 'invalidEntityBinding' | 'invalidFieldBinding' | 'missingCountRead';

export class RecordBindingError extends Error {
  constructor(readonly entity: string, readonly code: BindingProblem) {
    super(`${entity}: ${code}`);
    this.name = 'RecordBindingError';
  }
}

type JsonObject = Record<string, unknown>;
const PAGE_SIZE = 100;
const IDENTIFIER = /^[_A-Za-z]\w*$/u;

function object(value: unknown): JsonObject | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as JsonObject : undefined;
}

function member(value: unknown, key: string): unknown {
  const record = object(value);
  return record && Object.hasOwn(record, key) ? record[key] : undefined;
}

async function queryRoot(input: RequestInfo | URL, init: RequestInit | undefined): Promise<string | undefined> {
  if ((init?.method ?? (input instanceof Request ? input.method : 'GET')).toUpperCase() !== 'POST') return undefined;
  try {
    const text = typeof init?.body === 'string' ? init.body
      : init?.body == null && input instanceof Request ? await input.clone().text() : undefined;
    if (text === undefined) return undefined;
    const query = member(JSON.parse(text), 'query');
    return typeof query === 'string' ? /^\s*query(?:\s+[_A-Za-z]\w*)?\s*\{\s*([_A-Za-z]\w*)\b/u.exec(query)?.[1] : undefined;
  } catch {
    return undefined;
  }
}

interface Capture {
  readonly root: string;
  readonly text: Promise<string>;
}

function capturedClient<Client>(create: (fetch: typeof globalThis.fetch) => Client | Promise<Client>, transport: typeof globalThis.fetch) {
  let session: Promise<Client> | undefined;
  let tail: Promise<unknown> = Promise.resolve();
  let active: Capture[] | undefined;
  const capture: typeof globalThis.fetch = async (input, init) => {
    const pending = active;
    const root = pending === undefined ? undefined : await queryRoot(input, init);
    const response = await transport(input, init);
    if (pending && root && response.ok) {
      const text = response.clone().text();
      void text.catch(() => { /* the read reports a failed capture */ });
      pending.push({ root, text });
    }
    return response;
  };
  return function request<T>(
    entity: string, root: string, kind: 'aggregate' | 'count' | 'page',
    exact: ReadonlySet<string>, run: (client: Client) => Promise<T>,
  ): Promise<{ typed: T; raw: JsonObject }> {
    const task = tail.then(async () => {
      function failed(reason: string): Error { return new Error(`${entity}: ${kind} ${reason}`); }
      session ??= Promise.resolve().then(() => create(capture)).catch((error: unknown) => {
        session = undefined;
        throw error;
      });
      const received: Capture[] = [];
      const client = await session.catch(() => { throw failed('client could not be created'); });
      active = received;
      try {
        let typed: T;
        try {
          typed = await run(client);
        } catch {
          throw failed('typed read failed');
        }
        const reply = received[0];
        if (received.length !== 1 || reply === undefined) throw failed('did not match exactly one response');
        if (reply.root !== root) throw failed('response does not match its request');
        let payload: unknown;
        try {
          payload = readRecordsJson(await reply.text, exact);
        } catch {
          throw failed('captured response has invalid record JSON');
        }
        const data = object(member(payload, 'data'));
        const raw = object(member(data, reply.root));
        const errors = member(payload, 'errors');
        if (!raw || !data || Object.keys(data).length !== 1 || (errors !== undefined && (!Array.isArray(errors) || errors.length !== 0))) {
          throw failed('response does not match its request');
        }
        return { typed, raw };
      } finally {
        active = undefined;
      }
    });
    // The capture window belongs to one typed operation, even when forms read concurrently.
    tail = task.catch(() => {});
    return task;
  };
}

function valueOf(value: unknown, exact: boolean, date: boolean, name: string): FieldValue {
  if (value === null) return null;
  if (exact) {
    if (value instanceof ExactNumber) return value;
  } else if (date) {
    if (typeof value === 'string') {
      const normalized = /(?:Z|[+-]\d{2}:\d{2})$/u.test(value) ? value : `${value}Z`;
      const parsed = new Date(normalized);
      if (Number.isFinite(parsed.getTime())) return parsed;
    }
  } else if (typeof value === 'string' || typeof value === 'boolean' || (typeof value === 'number' && Number.isFinite(value))) {
    return value;
  }
  throw new Error(`${name}: invalid record value`);
}

function aggregateValue(raw: JsonObject, entity: string): unknown {
  const groups = member(raw, 'groupBy');
  if (!Array.isArray(groups) || groups.length !== 1) throw new Error(`${entity}: expected one aggregate result`);
  return member(member(groups[0], 'aggregations'), 'value');
}

function validCount(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}

/** Read each value from its original JSON token so that exact numbers keep their digits. */
export function bindRecordReaders<Client>(
  entities: readonly ReaderEntity[],
  create: (fetch: typeof globalThis.fetch) => Client | Promise<Client>,
  bindings: Readonly<Partial<Record<string, TypedRecordReads<Client>>>>,
  transport: typeof globalThis.fetch = globalThis.fetch,
): Readonly<Record<string, PageReader>> {
  const request = capturedClient(create, transport);
  return Object.fromEntries(entities.map((entity) => {
    const found = Object.hasOwn(bindings, entity.id) ? bindings[entity.id] : undefined;
    if (!found) throw new RecordBindingError(entity.id, 'missingBinding');
    const binding: TypedRecordReads<Client> = found;
    if (!IDENTIFIER.test(binding.entity)) throw new RecordBindingError(entity.id, 'invalidEntityBinding');
    const fields = entity.fields.map((field) => {
      const wire = Object.hasOwn(binding.fields, field.name) ? binding.fields[field.name] : undefined;
      if (wire === undefined || !IDENTIFIER.test(wire)) throw new RecordBindingError(entity.id, 'invalidFieldBinding');
      return { ...field, wire };
    });
    const names = new Map(fields.map(({ name, wire }) => [name, wire]));
    if (new Set(names.values()).size !== fields.length) throw new RecordBindingError(entity.id, 'invalidFieldBinding');
    const exact = new Set(fields.filter((field) => field.exact).map(({ wire }) => wire));
    const countField = entity.key?.[0] ?? binding.count?.nonNullField;
    const countWire = countField === undefined ? undefined : names.get(countField);
    if (countField !== undefined && countWire === undefined) throw new RecordBindingError(entity.id, 'invalidFieldBinding');
    const countRead = binding.count;
    if (countWire !== undefined && countRead === undefined) throw new RecordBindingError(entity.id, 'missingCountRead');
    function wireName(field: string): string {
      const name = names.get(field);
      if (name === undefined) throw new Error(`${entity.id}: no binding for field ${JSON.stringify(field)}`);
      return name;
    }
    function filterFor(filter: readonly FilterTerm[] | undefined): readonly FilterTerm[] | undefined {
      return filter?.map((term) => ({ ...term, field: wireName(term.field) }));
    }
    async function count(filter?: readonly FilterTerm[]): Promise<number> {
      if (countWire === undefined || countRead === undefined) throw new Error(`${entity.id}: noNonNullCountField`);
      const args = { field: countWire, filter: filterFor(filter) };
      const { raw, typed } = await request(entity.id, binding.entity, 'count', new Set(), (client) => countRead.read(client, args));
      const value = aggregateValue(raw, entity.id);
      if (!validCount(value) || value !== typed) throw new Error(`${entity.id}: captured count does not match its typed result`);
      return value;
    }
    let pages = 0;
    async function page(q: PageRequest): Promise<{ readonly rows: readonly RecordRow[]; readonly cursor: string | null; readonly more: boolean }> {
      const args = { ...q, filter: filterFor(q.filter), order: q.order?.map((term) => ({ ...term, field: wireName(term.field) })) };
      const { raw, typed } = await request(entity.id, binding.entity, 'page', exact, (client) => {
        pages += 1;
        return binding.page(client, args);
      });
      const items = member(raw, 'items');
      const more = member(raw, 'hasNextPage');
      const cursor = member(raw, 'endCursor');
      if (!Array.isArray(items) || typeof more !== 'boolean' || (cursor !== null && typeof cursor !== 'string')
        || items.length !== typed.items.length || typed.hasNextPage !== more || (typed.endCursor ?? null) !== cursor
        || items.length > q.first || (more && (items.length === 0 || !cursor || cursor === q.after))) {
        throw new Error(`${entity.id}: captured page does not match its typed result`);
      }
      const rows = items.map((row: unknown) => Object.fromEntries(fields.map(({ name, wire, exact: isExact, date }) => [
        name, valueOf(member(row, wire), isExact === true, date === true, `${entity.id}.${name}`),
      ])));
      return { rows, cursor, more };
    }
    async function aggregate(q: Parameters<RecordReader['aggregate']>[0]): Promise<FieldValue> {
      if (q.fn === 'count' && q.field === undefined) return countWire === undefined ? null : count(q.filter);
      const isExact = q.fn === 'sum' && fields.some((field) => field.name === q.field && field.exact);
      const totals = isExact ? new Set(['value']) : new Set<string>();
      const filter = filterFor(q.filter);
      const args = { fn: q.fn, ...(q.field === undefined ? {} : { field: wireName(q.field) }), ...(filter === undefined ? {} : { filter }) };
      const { raw } = await request(entity.id, binding.entity, 'aggregate', totals, (client) => binding.aggregate(client, args));
      const value = valueOf(aggregateValue(raw, entity.id), isExact, false, `${entity.id}.${q.field ?? q.fn}`);
      if ((q.fn === 'count' && !validCount(value))
        || (q.fn === 'sum' && value !== null && typeof value !== 'number' && !(value instanceof ExactNumber))) {
        throw new Error(`${entity.id}: invalid ${q.fn} result`);
      }
      return value;
    }
    return [entity.id, {
      async list({ skip, take, order, filter }): Promise<RowPage> {
        if (!Number.isSafeInteger(skip) || !Number.isSafeInteger(take) || skip < 0 || take < 0 || !Number.isSafeInteger(skip + take)) {
          throw new RangeError(`${entity.id}: invalid skip or take`);
        }
        const rows: RecordRow[] = [];
        let after: string | undefined;
        const cursors = new Set<string>();
        for (;;) {
          const reply = await page({ first: Math.min(PAGE_SIZE, Math.max(1, skip + take - rows.length)), after, order, filter });
          const start = Math.min(skip, reply.rows.length);
          skip -= start;
          const end = Math.min(reply.rows.length, start + take - rows.length);
          rows.push(...reply.rows.slice(start, end));
          if (skip === 0 && rows.length === take) return { rows, more: end < reply.rows.length || reply.more };
          if (!reply.more) return { rows, more: false };
          if (reply.cursor === null || cursors.has(reply.cursor)) throw new Error(`${entity.id}: repeated page cursor`);
          cursors.add(reply.cursor);
          after = reply.cursor;
        }
      },
      count,
      ...(countWire === undefined ? { countUnavailable: 'noNonNullCountField' } as const : {}),
      aggregate,
      pagesRead: () => pages,
    } satisfies PageReader] as const;
  }));
}
