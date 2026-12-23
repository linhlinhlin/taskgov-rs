import test from 'node:test';
import assert from 'node:assert/strict';

import {
  buildDisplayEntries,
  buildProcessTreeRows,
  classifyProc,
  createSpring,
  filterCommandPaletteItems,
  fmtMib,
  fmtRate,
  fmtUptime,
  friendlyNameOf,
  parseBigMask,
  pctSorted,
} from './domain.js';

test('friendlyNameOf maps curated apps and strips .exe cleanly', () => {
  assert.equal(friendlyNameOf('wtm.exe', null), 'TaskGov');
  assert.equal(friendlyNameOf('chrome.exe', null), 'Google Chrome');
  assert.equal(friendlyNameOf('custom_tool.exe', 'My Tool'), 'My Tool');
  assert.equal(friendlyNameOf('worker.exe', ''), 'Worker');
});

test('classifyProc distinguishes system, foreground/app, and background processes', () => {
  assert.equal(classifyProc({ name: 'System', identity: { pid: 4 }, session_id: 0 }), 'system');
  assert.equal(classifyProc({ name: 'svchost.exe', identity: { pid: 900 }, session_id: 0 }), 'system');
  assert.equal(classifyProc({ name: 'code.exe', identity: { pid: 1200 }, session_id: 1 }), 'apps');
  assert.equal(classifyProc({ name: 'foo.exe', identity: { pid: 2200 }, session_id: 1, is_foreground: true }), 'apps');
  assert.equal(classifyProc({ name: 'indexer.exe', identity: { pid: 3300 }, session_id: 1 }), 'background');
});

test('createSpring converges deterministically to target without overshoot instability', () => {
  const sp = createSpring(0, { response: 0.24, dampingRatio: 1.0, posEps: 0.01, velEps: 0.05 });
  sp.setTarget(100);
  let steps = 0;
  while (sp.step(1 / 60) && steps < 300) steps++;
  assert.equal(sp.pos, 100);
  assert.equal(sp.vel, 0);
  assert.ok(steps > 5 && steps < 180, `unexpected settle steps: ${steps}`);
});

test('buildProcessTreeRows enforces chronological parent-child PID-reuse safety', () => {
  const procs = [
    { identity: { pid: 100, creation_time_100ns: 500 }, parent_pid: 1, name: 'parent.exe', cpu_percent: 5, working_set_bytes: 1000 },
    { identity: { pid: 200, creation_time_100ns: 600 }, parent_pid: 100, name: 'real_child.exe', cpu_percent: 12, working_set_bytes: 2000 },
    // Recycled parent PID case: child created BEFORE current holder of PID 100 -> must NOT nest!
    { identity: { pid: 300, creation_time_100ns: 200 }, parent_pid: 100, name: 'older_orphan.exe', cpu_percent: 1, working_set_bytes: 500 },
  ];
  const rows = buildProcessTreeRows(procs);
  const child = rows.find((r) => r.proc.identity.pid === 200);
  const orphan = rows.find((r) => r.proc.identity.pid === 300);
  assert.equal(child.indent, 1);
  assert.equal(orphan.indent, 0);
});

test('buildDisplayEntries groups multi-instance apps without mutating caller array', () => {
  const procs = [
    { identity: { pid: 10, creation_time_100ns: 1 }, name: 'chrome.exe', cpu_percent: 12, working_set_bytes: 300e6 },
    { identity: { pid: 11, creation_time_100ns: 2 }, name: 'chrome.exe', cpu_percent: 18, working_set_bytes: 200e6 },
    { identity: { pid: 20, creation_time_100ns: 3 }, name: 'notepad.exe', cpu_percent: 1, working_set_bytes: 20e6 },
  ];
  const frozenCopy = procs.map((p) => p.identity.pid);
  const entries = buildDisplayEntries(procs, {
    viewMode: 'grouped',
    sortKey: 'cpu',
    sortDir: 'descending',
    expandedGroups: new Set(['chrome.exe']),
    manualRestrainedPids: new Set([11]),
  });
  assert.deepEqual(procs.map((p) => p.identity.pid), frozenCopy, 'must not mutate input array');
  assert.equal(entries[0].isGroup, true);
  assert.equal(entries[0].group.cpu, 30);
  assert.equal(entries[0].group.res, true);
  assert.equal(entries[1].indent, 1);
  assert.equal(entries[1].proc.identity.pid, 11);
  assert.equal(entries[2].proc.identity.pid, 10);
});

test('parseBigMask preserves full 64-bit hexadecimal masks via BigInt', () => {
  assert.equal(parseBigMask('0xFFFFFFFF00000001', null, 0n), 0xFFFFFFFF00000001n);
  assert.equal(parseBigMask(null, 255, 0n), 255n);
  assert.equal(parseBigMask('not-hex', null, 0xFn), 0xFn);
});

test('formatters and quantiles produce stable outputs', () => {
  assert.equal(fmtMib(10 * 1048576), '10.0 MiB');
  assert.equal(fmtRate(2 * 1048576), '2.0 MiB/s');
  assert.equal(fmtRate(2048), '2.0 KiB/s');
  assert.equal(fmtUptime(90061, 'en'), '1d 1h 1m');
  assert.equal(fmtUptime(90061, 'vi'), '1 ngày 1g 1p');
  assert.equal(pctSorted([1, 2, 3, 4, 10], 0.99), 10);
});

test('filterCommandPaletteItems matches views, actions, and live processes with subsequence search', () => {
  const views = [
    { id: 'view:processes', kind: 'view', view: 'processes', title: 'Processes', keywords: 'tasks' },
    { id: 'view:wait_chains', kind: 'view', view: 'wait_chains', title: 'Wait Chains', keywords: 'deadlock wct' },
  ];
  const cmds = [
    { id: 'cmd:theme', kind: 'command', title: 'Switch Light / Dark Theme', keywords: 'dark mode' },
  ];
  const procs = [
    { identity: { pid: 4242 }, name: 'rustc.exe', cpu_percent: 62.5, working_set_bytes: 512 * 1048576 },
    { identity: { pid: 100 }, name: 'notepad.exe', cpu_percent: 0.1, working_set_bytes: 12 * 1048576 },
  ];
  const byPid = filterCommandPaletteItems('4242', views, cmds, procs);
  assert.equal(byPid.length, 1);
  assert.equal(byPid[0].kind, 'process');
  assert.equal(byPid[0].pid, 4242);

  const byWct = filterCommandPaletteItems('wct', views, cmds, procs);
  assert.equal(byWct[0].id, 'view:wait_chains');

  // Exact prefix/substring must outrank scattered subsequence (e.g., "wtm" -> wtm.exe over WmiPrvSE.exe)
  const procsRanked = [
    { identity: { pid: 3172 }, name: 'WmiPrvSE.exe', cpu_percent: 5.0, working_set_bytes: 50 * 1048576 },
    { identity: { pid: 2944 }, name: 'wtm.exe', cpu_percent: 0.1, working_set_bytes: 15 * 1048576 },
  ];
  const byWtm = filterCommandPaletteItems('wtm', [], [], procsRanked);
  assert.equal(byWtm[0].pid, 2944);
});
