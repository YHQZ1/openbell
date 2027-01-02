import { describe, expect, it } from 'vitest';
import { ASK_EVERY_MS, createMachines, STALE_AFTER_MS } from './machines';
import { parseMachines } from './parse';
import { fakeClock, fakeHttp, settle } from './testKit';

const A = { name: 'A', state: 'leader', term: 3, saved: 100, confirmed: 99, behind: 0 };
const B = { name: 'B', state: 'follower', term: 3, saved: 90, confirmed: 90, behind: 10 };
const C = { name: 'C', state: 'silent' };
const THREE = { watching: true, trading: true, machines: [A, B, C], takeover: null };

const quiet = () => undefined;

function store() {
  const server = fakeHttp();
  const clock = fakeClock();
  const machines = createMachines(server.http, clock.delay);
  const answer = async (status: number | undefined, body?: unknown) => {
    await server.pending('/api/machines').answer(status, body);
  };
  return { server, clock, machines, answer };
}

describe('asking about the machines', () => {
  it('asks only while someone watches, and again half a second after each answer', async () => {
    const { server, clock, machines, answer } = store();
    await clock.pass(ASK_EVERY_MS * 4);
    expect(server.requests).toHaveLength(0);

    const stop = machines.subscribe(quiet);
    const alsoStop = machines.subscribe(() => undefined);
    expect(server.requests).toHaveLength(1);
    await clock.pass(ASK_EVERY_MS * 2);
    expect(server.requests).toHaveLength(1);

    await answer(200, THREE);
    expect(machines.read()).toMatchObject({ kind: 'three', trading: true });
    await clock.pass(ASK_EVERY_MS);
    expect(server.requests).toHaveLength(2);

    stop();
    await answer(200, THREE);
    await clock.pass(ASK_EVERY_MS);
    expect(server.requests).toHaveLength(3);
    alsoStop();
    await answer(200, THREE);
    await clock.pass(ASK_EVERY_MS * 4);
    expect(server.requests).toHaveLength(3);
    expect(machines.read()).toEqual({ kind: 'loading' });
  });

  it('starts one round of questions again after everyone has left and come back', async () => {
    const { server, clock, machines, answer } = store();
    machines.subscribe(quiet)();
    machines.subscribe(quiet);
    expect(server.requests).toHaveLength(2);

    await answer(200, THREE);
    await answer(200, THREE);
    await clock.pass(ASK_EVERY_MS);

    expect(server.requests).toHaveLength(3);
  });

  it('tells those watching when something changes', async () => {
    const { machines, answer } = store();
    let told = 0;
    machines.subscribe(() => (told += 1));

    await answer(200, { watching: false });

    expect(told).toBe(1);
    expect(machines.read()).toEqual({ kind: 'one' });
  });

  it.each([
    ['no answer', undefined, undefined],
    ['a fault', 500, { error: 'broken' }],
    ['a fault that looks like news', 502, THREE],
    ['something else', 200, { watching: 'yes' }],
  ])('says the service cannot be reached after %s, and asks again', async (_, status, body) => {
    const { server, clock, machines, answer } = store();
    machines.subscribe(quiet);

    await answer(status, body);

    expect(machines.read()).toEqual({ kind: 'unreachable' });
    await clock.pass(ASK_EVERY_MS);
    expect(server.requests).toHaveLength(2);
  });

  it('does not go on showing old numbers when an answer is very late', async () => {
    const { clock, machines, answer } = store();
    machines.subscribe(quiet);
    await answer(200, THREE);
    await clock.pass(ASK_EVERY_MS);

    await clock.pass(STALE_AFTER_MS - 1);
    expect(machines.read().kind).toBe('three');
    await clock.pass(1);
    expect(machines.read()).toEqual({ kind: 'unreachable' });

    await answer(200, THREE);
    await settle();
    expect(machines.read().kind).toBe('three');
  });

  it('leaves a quick answer standing when its patience runs out later', async () => {
    const { clock, machines, answer } = store();
    machines.subscribe(quiet);
    await answer(200, THREE);

    await clock.pass(STALE_AFTER_MS);

    expect(machines.read().kind).toBe('three');
  });
});

describe('what the service says about the machines', () => {
  it('is read with the names the page uses', () => {
    const takeover = { from: 'A', to: 'B', took_ms: 700, at: 5 };
    expect(parseMachines({ ...THREE, takeover })).toEqual({
      kind: 'three',
      trading: true,
      machines: [A, B, C],
      takeover: { from: 'A', to: 'B', tookMs: 700, at: 5 },
    });
  });

  it('may have no leader to measure against', () => {
    const machines = [{ ...A, state: 'follower', behind: null }, B, C];
    expect(parseMachines({ ...THREE, machines })).toMatchObject({
      machines: [{ behind: undefined }, {}, {}],
    });
  });

  it.each([
    ['nothing', undefined],
    ['no word on watching', {}],
    ['two machines', { ...THREE, machines: [A, B] }],
    ['machines out of order', { ...THREE, machines: [B, A, C] }],
    ['an unknown state', { ...THREE, machines: [A, B, { name: 'C', state: 'dead' }] }],
    ['a number missing', { ...THREE, machines: [{ ...A, saved: undefined }, B, C] }],
    ['a negative number', { ...THREE, machines: [{ ...A, term: -1 }, B, C] }],
    ['no word on trading', { ...THREE, trading: undefined }],
    ['half a takeover', { ...THREE, takeover: { from: 'A', to: 'B' } }],
    ['an unknown machine', { ...THREE, takeover: { from: 'A', to: 'D', took_ms: 1, at: 1 } }],
  ])('is refused with %s', (_, value) => {
    expect(parseMachines(value)).toBeUndefined();
  });
});
