import { ExactNumber, type FilterTerm, type OrderTerm } from '@rayfin-migrate/kit';
import { describe, expect, it, vi } from 'vitest';
import { bindRecordReaders, RecordBindingError, type TypedRecordReads } from '../../../../examples/skeleton-app/packages/frontend/src/forms/record-adapter.js';

const entity = { id: 'lots', fields: [{ name: 'key', exact: true }, { name: 'amount', exact: true }, { name: 'label' }] };
const fields = { key: 'key', amount: 'amount', label: 'label' };
const endpoint = 'https://example.test/data';
const filter: readonly FilterTerm[] = [{ field: 'label', equals: 'active' }];
const order: readonly OrderTerm[] = [{ field: 'key', descending: true }];

function client(fetch: typeof globalThis.fetch) {
  return async (query: string): Promise<unknown> => {
    const response = await fetch(endpoint, { method: 'POST', body: JSON.stringify({ query }) });
    return response.json();
  };
}

describe('the emitted reader', () => {
  it('reads ordered cursor pages to reach skip and recovers exact numeric and null cells', async () => {
    const send = vi.fn<typeof globalThis.fetch>(async (_url, init) => {
      const body = JSON.parse(init?.body as string) as { query: string };
      const first = /first: (\d+)/u.exec(body.query)?.[1];
      await Promise.resolve();
      if (first === '100') {
        const rows = Array.from({ length: 100 }, (_, i) => `{"key":${i},"amount":null,"label":"active"}`).join(',');
        return new Response(`{"data":{"lots":{"items":[${rows}],"endCursor":"next","hasNextPage":true}}}`);
      }
      if (first === '2' && body.query.includes('after: "next"')) {
        return new Response(`{"data":{"lots":{"items":[
          {"key":9007199254740993,"amount":922337203685477.5807,"label":"active"},
          {"key":"9007199254740995","amount":null,"label":"active"}
        ],"endCursor":null,"hasNextPage":false}}}`);
      }
      if (body.query.includes('groupBy')) {
        return new Response('{"data":{"lots":{"groupBy":[{"aggregations":{"value":-922337203685477.5808}}]}}}');
      }
      throw new Error('Unexpected call');
    });
    const page = vi.fn<TypedRecordReads<ReturnType<typeof client>>['page']>(async (run, q) => {
      const args = `first: ${q.first}${q.after ? `, after: "${q.after}"` : ''}`;
      const reply = await run(`query { lots(${args}) { items { key amount label } endCursor hasNextPage } }`) as {
        data: { lots: { items: unknown[]; endCursor: string | null; hasNextPage: boolean } };
      };
      return reply.data.lots;
    });
    const { lots } = bindRecordReaders([entity], client, {
      lots: { entity: 'lots', fields, page, aggregate: (run) => run('query { lots { groupBy { aggregations { value } } } }') },
    }, send);
    if (!lots) throw new Error('No reader');

    const [result, total] = await Promise.all([
      lots.list({ skip: 100, take: 2, filter, order }), lots.aggregate({ fn: 'sum', field: 'amount', filter }),
    ]);
    expect(result).toEqual({
      more: false,
      rows: [
        { key: ExactNumber.parse('9007199254740993'), amount: ExactNumber.parse('922337203685477.5807'), label: 'active' },
        { key: ExactNumber.parse('9007199254740995'), amount: null, label: 'active' },
      ],
    });
    expect(total).toEqual(ExactNumber.parse('-922337203685477.5808'));
    expect(page.mock.calls.map(([, q]) => q)).toEqual([
      { first: 100, after: undefined, filter, order }, { first: 2, after: 'next', filter, order },
    ]);
    expect(lots.pagesRead()).toBe(2);
  });

  it.each([
    { requests: 0, root: 'lots', error: 'did not match exactly one response' },
    { requests: 2, root: 'lots', error: 'did not match exactly one response' },
    { requests: 1, root: 'other', error: 'response does not match its request' },
  ])('does not fall back to typed values with $requests responses for $root', async ({ requests, root, error }) => {
    const fetch = (): Promise<Response> => Promise.resolve(new Response(
      JSON.stringify({ data: { [root]: { items: [], endCursor: null, hasNextPage: false } } }),
    ));
    const { lots } = bindRecordReaders([entity], client, {
      lots: {
        entity: 'lots', fields,
        async page(run) {
          for (let i = 0; i < requests; i += 1) await run('query { lots { items } }');
          return { items: [], endCursor: null, hasNextPage: false };
        },
        aggregate: () => Promise.resolve(0),
      },
    }, fetch);
    if (!lots) throw new Error('No reader');
    await expect(lots.list({ skip: 0, take: 1 })).rejects.toThrow(`lots: page ${error}`);
  });

  it('does not consume a typed client request while matching its response', async () => {
    const send: typeof globalThis.fetch = async (input) => {
      if (!(input instanceof Request)) throw new Error('Expected a Request');
      expect(await input.text()).toContain('lots');
      return new Response('{"data":{"lots":{"items":[],"endCursor":null,"hasNextPage":false}},"errors":[]}');
    };
    const { lots } = bindRecordReaders([entity], (fetch) =>
      () => fetch(new Request(endpoint, { method: 'POST', body: '{"query":"query { lots { items } }"}' })), {
      lots: {
        entity: 'lots', fields,
        async page(run) {
          const body = await (await run()).json() as { data: { lots: { items: unknown[]; endCursor: null; hasNextPage: boolean } } };
          return body.data.lots;
        },
        aggregate: () => Promise.resolve(null),
      },
    }, send);
    if (!lots) throw new Error('No reader');
    await expect(lots.list({ skip: 0, take: 1 })).resolves.toEqual({ rows: [], more: false });
  });

  it('requires an exact binding at startup, including explicit field names', () => {
    const create = vi.fn(client);
    expect(() => bindRecordReaders([{ ...entity, id: 'query:Lots' }], create, {})).toThrow(RecordBindingError);
    expect(() => bindRecordReaders([entity], create, {
      lots: {
        entity: 'LotsView', fields: { key: 'LotKey' },
        page: () => Promise.resolve({ items: [], hasNextPage: false }),
        aggregate: () => Promise.resolve(null),
      },
    })).toThrow('invalidFieldBinding');
    expect(create).not.toHaveBeenCalled();
  });

  it('reads a count through the mapped key or an explicit non-null field, never an implicit field', async () => {
    const transport = vi.fn<typeof globalThis.fetch>(() =>
      Promise.resolve(new Response('{"data":{"TargetLots":{"groupBy":[{"aggregations":{"value":2}}]}}}')));
    const count = vi.fn<NonNullable<TypedRecordReads<ReturnType<typeof client>>['count']>['read']>(async (run) => {
      await run('query { TargetLots { groupBy { aggregations { value } } } }');
      return 2;
    });
    const binding = {
      entity: 'TargetLots', fields: { key: 'TargetKey', amount: 'TargetAmount', label: 'TargetLabel' },
      page: () => Promise.resolve({ items: [], hasNextPage: false }),
      aggregate: () => Promise.resolve(null),
    };
    const known = bindRecordReaders([{ ...entity, key: ['key'] }], client, {
      lots: { ...binding, count: { read: count, nonNullField: 'label' } },
    }, transport).lots;
    const keyless = bindRecordReaders([entity], client, {
      lots: { ...binding, count: { read: count, nonNullField: 'label' } },
    }, transport).lots;
    const unknown = bindRecordReaders([entity], client, { lots: binding }, transport).lots;
    if (!known || !keyless || !unknown) throw new Error('Expected readers');
    await expect(known.count(filter)).resolves.toBe(2);
    await expect(keyless.count()).resolves.toBe(2);
    expect(count.mock.calls.map(([, request]) => request)).toEqual([
      { field: 'TargetKey', filter: [{ field: 'TargetLabel', equals: 'active' }] },
      { field: 'TargetLabel', filter: undefined },
    ]);
    expect(unknown.countUnavailable).toBe('noNonNullCountField');
    await expect(unknown.aggregate({ fn: 'count' })).resolves.toBeNull();
    expect(transport).toHaveBeenCalledTimes(2);
  });
});
