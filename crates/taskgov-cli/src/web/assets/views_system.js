// System views: Wait Chains + CPU Affinity, Startup Apps, Windows Services, and Network Ports.

import { parseBigMask } from './domain.js';
import { $, exactCtOf, setToast, store, tr } from './state.js';

let onOpenInspector = () => {};
let onRefreshState = () => {};

export function configureSystemViews(deps) {
  if (deps && typeof deps.openInspector === 'function') onOpenInspector = deps.openInspector;
  if (deps && typeof deps.refreshState === 'function') onRefreshState = deps.refreshState;
}

export function renderAffinityControls(container, pid, ct, curMask, sysMask, curHex, sysHex) {
  container.replaceChildren();
  const d = tr();
  let sMask = parseBigMask(sysHex, sysMask, 0xFFn);
  if (sMask <= 0n) sMask = 0xFFn;
  const draftMask = parseBigMask(curHex, curMask, sMask);
  const lbl = document.createElement('span');
  lbl.className = 'reconcile-text';
  lbl.textContent = `CPU Affinity (0x${draftMask.toString(16).toUpperCase()}):`;
  container.appendChild(lbl);
  const boxes = [];
  for (let bit = 0; bit < 64; bit++) {
    const bitMask = 1n << BigInt(bit);
    if ((sMask & bitMask) === 0n) continue;
    const wrap = document.createElement('label');
    wrap.className = 'core-chip-lbl';
    const cb = document.createElement('input');
    cb.type = 'checkbox';
    cb.checked = (draftMask & bitMask) !== 0n;
    cb.dataset.bit = String(bit);
    boxes.push(cb);
    const sp = document.createElement('span');
    sp.textContent = `C${bit}`;
    wrap.append(cb, sp);
    container.appendChild(wrap);
  }
  const applyBtn = document.createElement('button');
  applyBtn.type = 'button';
  applyBtn.className = 'btn';
  applyBtn.textContent = d.apply_affinity;
  applyBtn.addEventListener('click', async () => {
    let nextMask = 0n;
    for (const cb of boxes) {
      if (cb.checked) nextMask |= (1n << BigInt(Number(cb.dataset.bit)));
    }
    if (nextMask === 0n) return;
    const body = { pid, mask_hex: `0x${nextMask.toString(16).toUpperCase()}` };
    if (nextMask <= 0x1FFFFFFFFFFFFFn) body.mask = Number(nextMask);
    if (ct) body.creation_time_str = ct;
    try {
      const res = await fetch('/api/set-affinity', {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
      });
      const out = await res.json();
      setToast(out.detail || out.error || 'Affinity updated', out.ok ? 'ok' : 'err');
      if (out.ok) {
        onRefreshState(true);
        if (store.view === 'wait_chains') loadWaitDetail(pid, ct);
        if (store.modal.kind === 'inspect' && store.modal.pid === pid) loadInspectorWaitTab(pid, ct);
      }
    } catch (err) { setToast(`${err}`, 'err'); }
  });
  container.appendChild(applyBtn);
}

export function renderWaitChainsList(container, chains) {
  container.replaceChildren();
  const interesting = (chains || []).filter((c) => (c.nodes && c.nodes.length > 1) || c.is_deadlock_cycle);
  if (!interesting.length) {
    const ok = document.createElement('div');
    ok.className = 'chain-item txt-ok';
    ok.textContent = tr().wait_none;
    container.appendChild(ok);
    return;
  }
  for (const ch of interesting.slice(0, 8)) {
    const el = document.createElement('div');
    el.className = 'chain-item';
    el.dataset.deadlock = ch.is_deadlock_cycle ? 'true' : 'false';
    const txt = (ch.nodes || []).map((n) => (
      n.object_type === 'Thread'
        ? `PID ${n.process_id || 0} T${n.thread_id || 0}[${n.object_status}]`
        : (n.lock_name ? `${n.object_type}(${n.lock_name})` : n.object_type)
    )).join(' → ');
    el.textContent = ch.is_deadlock_cycle ? `DEADLOCK · ${txt}` : txt;
    container.appendChild(el);
  }
}

export async function loadWaitDetail(pid, ct) {
  store.waitSelectedPid = pid;
  store.waitSelectedCt = ct || null;
  try {
    const qs = ct ? `?pid=${encodeURIComponent(pid)}&ct=${encodeURIComponent(ct)}` : `?pid=${encodeURIComponent(pid)}`;
    const res = await fetch(`/api/wait-chain${qs}`);
    const data = await res.json();
    if (!data.ok || !data.wait_detail) return;
    const wd = data.wait_detail;
    $('wait-detail-title').textContent = `${wd.process_name} (PID ${wd.pid})`;
    $('wait-detail-meta').textContent = `${wd.threads.length} threads · ${wd.blocked_count} blocked · ${wd.deadlock_count} deadlocks`;
    renderAffinityControls($('wait-affinity-row'), wd.pid, ct, wd.affinity_mask, wd.system_affinity_mask, wd.affinity_mask_hex, wd.system_affinity_mask_hex);
    renderWaitChainsList($('wait-chain-list'), wd.wait_chains);
    const tbody = $('wait-threads-tbody');
    tbody.replaceChildren();
    for (const th of (wd.threads || []).slice(0, 80)) {
      const r = document.createElement('tr');
      for (const [val, cls] of [
        [String(th.tid), 'num'],
        [th.state, ''],
        [th.wait_reason, ''],
        [String(th.priority), 'num'],
        [String(th.context_switches), 'num'],
      ]) {
        const td = document.createElement('td');
        if (cls) td.className = cls;
        td.textContent = val;
        r.appendChild(td);
      }
      tbody.appendChild(r);
    }
  } catch (_) {}
}

export function renderWaitChainsPanel() {
  if (!store.lastData || !store.lastData.snapshot) return;
  const d = tr();
  const snap = store.lastData.snapshot;
  const ts = snap.thread_states || { total: 0, running: 0, ready: 0, waiting_sync: 0, waiting_delay: 0, waiting_io: 0, suspended: 0 };
  const tot = Math.max(1, ts.total || 1);
  const bar = $('thread-state-bar');
  const leg = $('thread-state-legend');
  bar.replaceChildren();
  leg.replaceChildren();
  const segs = [
    [ts.running || 0, 'var(--ok)', d.st_running],
    [ts.ready || 0, 'var(--focus)', d.st_ready],
    [ts.waiting_sync || 0, 'var(--ink)', d.st_sync_wait],
    [ts.waiting_delay || 0, 'var(--hair-strong)', d.st_delay],
    [ts.waiting_io || 0, 'var(--ink-muted)', d.st_io_wait],
    [ts.suspended || 0, 'var(--signal)', d.st_suspended],
  ];
  for (const [cnt, col, lbl] of segs) {
    if (cnt > 0) {
      const sEl = document.createElement('div');
      sEl.className = 'thread-seg';
      sEl.style.width = `${((cnt / tot) * 100).toFixed(2)}%`;
      sEl.style.background = col;
      bar.appendChild(sEl);
    }
    const it = document.createElement('span'); it.className = 'mem-leg-item';
    const dot = document.createElement('span'); dot.className = 'mem-dot'; dot.style.background = col;
    const txt = document.createElement('span'); txt.textContent = `${lbl}: ${cnt}`;
    it.append(dot, txt);
    leg.appendChild(it);
  }
  const list = $('wait-proc-list');
  list.replaceChildren();
  const procs = (snap.processes || [])
    .filter((p) => p.identity.pid > 4)
    .toSorted((a, b) => {
      const as = (a.thread_states && a.thread_states.waiting_sync) || 0;
      const bs = (b.thread_states && b.thread_states.waiting_sync) || 0;
      return (bs - as) || ((b.thread_count || 0) - (a.thread_count || 0));
    });
  if (!store.waitSelectedPid && procs.length) {
    loadWaitDetail(procs[0].identity.pid, exactCtOf(procs[0].identity.pid, procs[0]));
  }
  for (const p of procs.slice(0, 32)) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'wait-row-btn';
    btn.setAttribute('aria-current', store.waitSelectedPid === p.identity.pid ? 'true' : 'false');
    const left = document.createElement('span');
    left.textContent = `${p.name} (${p.identity.pid})`;
    const right = document.createElement('span');
    right.className = 'wait-row-meta';
    const sw = (p.thread_states && p.thread_states.waiting_sync) || 0;
    right.textContent = `${sw}S / ${p.thread_count || 0}T`;
    btn.append(left, right);
    btn.addEventListener('click', () => {
      loadWaitDetail(p.identity.pid, exactCtOf(p.identity.pid, p));
      renderWaitChainsPanel();
    });
    list.appendChild(btn);
  }
}

export async function loadInspectorWaitTab(pid, ct) {
  try {
    const qs = ct ? `?pid=${encodeURIComponent(pid)}&ct=${encodeURIComponent(ct)}` : `?pid=${encodeURIComponent(pid)}`;
    const res = await fetch(`/api/wait-chain${qs}`);
    const data = await res.json();
    if (!data.ok || !data.wait_detail) return;
    const wd = data.wait_detail;
    renderAffinityControls($('inspect-affinity-row'), wd.pid, ct, wd.affinity_mask, wd.system_affinity_mask, wd.affinity_mask_hex, wd.system_affinity_mask_hex);
    renderWaitChainsList($('inspect-chains'), wd.wait_chains);
    const tList = $('inspect-threads');
    tList.replaceChildren();
    for (const th of (wd.threads || []).slice(0, 12)) {
      const row = document.createElement('div'); row.className = 'handle-row';
      const s1 = document.createElement('span'); s1.textContent = `T${th.tid} · ${th.state}`;
      const s2 = document.createElement('span'); s2.textContent = th.wait_reason;
      const s3 = document.createElement('span'); s3.className = 'txt-right'; s3.textContent = `P${th.priority}`;
      row.append(s1, s2, s3);
      tList.appendChild(row);
    }
  } catch (_) {}
}

export async function refreshStartup() {
  try {
    const res = await fetch('/api/startup');
    const data = await res.json();
    if (!data.ok) return;
    store.startupCache = data.startup || [];
    const d = tr();
    const enabledCnt = store.startupCache.filter((x) => x.enabled).length;
    $('startup-meta').textContent = `${store.startupCache.length} (${enabledCnt} ${d.startup_enabled})`;
    const tbody = $('startup-tbody');
    tbody.replaceChildren();
    for (const item of store.startupCache) {
      const r = document.createElement('tr');
      const tdName = document.createElement('td');
      const nm = document.createElement('div'); nm.className = 'txt-medium'; nm.textContent = item.name;
      const cmd = document.createElement('div'); cmd.className = 'inspect-path'; cmd.textContent = item.command;
      tdName.append(nm, cmd);
      const tdLoc = document.createElement('td'); tdLoc.textContent = item.location;
      const tdImp = document.createElement('td'); tdImp.textContent = item.impact_hint;
      if (item.impact_hint === 'High') tdImp.className = 'txt-signal';
      const tdSw = document.createElement('td');
      const lbl = document.createElement('label'); lbl.className = 'switch-wrap';
      const inp = document.createElement('input');
      inp.type = 'checkbox';
      inp.setAttribute('switch', '');
      inp.setAttribute('role', 'switch');
      inp.checked = Boolean(item.enabled);
      const txt = document.createElement('span'); txt.textContent = item.enabled ? d.startup_enabled : d.startup_disabled;
      inp.addEventListener('change', async () => {
        const want = inp.checked;
        try {
          const sr = await fetch('/api/startup', {
            method: 'POST', headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ scope: item.scope, name: item.name, enabled: want }),
          });
          const so = await sr.json();
          if (so.ok) {
            txt.textContent = want ? tr().startup_enabled : tr().startup_disabled;
            setToast(`${item.name}: ${txt.textContent}`, 'ok');
          } else {
            inp.checked = !want;
            setToast(so.code === 'access_denied' ? tr().action_denied : (so.error || 'Failed'), 'err');
          }
        } catch (err) { inp.checked = !want; setToast(`${err}`, 'err'); }
      });
      lbl.append(inp, txt);
      tdSw.appendChild(lbl);
      r.append(tdName, tdLoc, tdImp, tdSw);
      tbody.appendChild(r);
    }
  } catch (_) {}
}

export function renderServicesTable() {
  const d = tr();
  const q = ($('svc-filter-input').value || '').trim().toLowerCase();
  const rows = store.servicesCache.filter((s) => {
    if (store.servicesFilter === 'running' && s.state !== 'Running') return false;
    if (store.servicesFilter === 'stopped' && s.state !== 'Stopped') return false;
    if (q && !s.service_name.toLowerCase().includes(q) && !s.display_name.toLowerCase().includes(q)) return false;
    return true;
  });
  $('services-meta').textContent = `${rows.length} / ${store.servicesCache.length}`;
  const tbody = $('services-tbody');
  tbody.replaceChildren();
  for (const svc of rows.slice(0, 140)) {
    const r = document.createElement('tr');
    const tdN = document.createElement('td'); tdN.className = 'txt-medium'; tdN.textContent = svc.service_name;
    const tdD = document.createElement('td'); tdD.textContent = svc.display_name;
    const tdP = document.createElement('td'); tdP.className = 'num';
    if (svc.pid) {
      const b = document.createElement('button'); b.type = 'button'; b.className = 'btn btn-xs';
      b.textContent = String(svc.pid);
      b.addEventListener('click', () => onOpenInspector(svc.pid));
      tdP.appendChild(b);
    } else { tdP.textContent = '—'; }
    const tdS = document.createElement('td');
    const pill = document.createElement('span'); pill.className = 'svc-pill';
    pill.dataset.running = svc.state === 'Running' ? 'true' : 'false';
    pill.textContent = svc.state === 'Running' ? d.svc_running : d.svc_stopped;
    tdS.appendChild(pill);
    const tdA = document.createElement('td');
    if (svc.protected) {
      const sp = document.createElement('span'); sp.className = 'reconcile-text'; sp.textContent = d.svc_protected;
      tdA.appendChild(sp);
    } else {
      const box = document.createElement('div'); box.className = 'svc-actions';
      const mkBtn = (label, act) => {
        const b = document.createElement('button'); b.type = 'button'; b.className = 'btn btn-svc';
        b.textContent = label;
        b.addEventListener('click', async () => {
          try {
            const sr = await fetch('/api/service-action', {
              method: 'POST', headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ service_name: svc.service_name, action: act }),
            });
            const so = await sr.json();
            setToast(so.ok ? `${svc.service_name} -> ${so.state}` : (so.code === 'access_denied' ? tr().action_denied : (so.error || 'Failed')), so.ok ? 'ok' : 'err');
            if (so.ok) refreshServices();
          } catch (err) { setToast(`${err}`, 'err'); }
        });
        return b;
      };
      if (svc.state === 'Running') {
        box.append(mkBtn(d.svc_stop, 'stop'), mkBtn(d.svc_restart, 'restart'));
      } else {
        box.append(mkBtn(d.svc_start, 'start'));
      }
      tdA.appendChild(box);
    }
    r.append(tdN, tdD, tdP, tdS, tdA);
    tbody.appendChild(r);
  }
}

export async function refreshServices() {
  try {
    const res = await fetch('/api/services');
    const data = await res.json();
    if (!data.ok) return;
    store.servicesCache = data.services || [];
    renderServicesTable();
  } catch (_) {}
}

export async function refreshPorts() {
  try {
    const res = await fetch('/api/ports');
    const data = await res.json();
    if (!data.ok) return;
    const raw = data.ports || [];
    const shown = store.portsListeningOnly
      ? raw.filter((p) => !p.protocol.startsWith('TCP') || p.state === 'LISTEN')
      : raw;
    $('ports-meta').textContent = tr().ports_meta(shown.length, raw.length);
    const tbody = $('ports-tbody');
    tbody.replaceChildren();
    for (const p of shown.slice(0, 120)) {
      const trEl = document.createElement('tr');
      if (p.pid > 0) {
        trEl.tabIndex = 0;
        trEl.addEventListener('click', () => onOpenInspector(p.pid));
        trEl.addEventListener('keydown', (e) => {
          if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); onOpenInspector(p.pid); }
        });
      }
      const cols = [
        [p.protocol, ''],
        [`${p.local_addr}:${p.local_port}`, ''],
        [p.remote_addr && p.remote_port ? `${p.remote_addr}:${p.remote_port}` : '*:*', ''],
        [p.state || '—', ''],
        [String(p.pid), 'num'],
        [p.process_name, 'proc-col'],
      ];
      for (const [val, cls] of cols) {
        const td = document.createElement('td');
        if (cls) td.className = cls;
        td.textContent = val;
        trEl.appendChild(td);
      }
      tbody.appendChild(trEl);
    }
  } catch (_) {}
}
