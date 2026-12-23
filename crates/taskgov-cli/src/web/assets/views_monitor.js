// Monitor views: Processes (in-place moveBefore DOM reconciliation), Analytics, Activity, Diagnostics.

import {
  buildDisplayEntries,
  classifyProc,
  fmtMib,
  fmtRate,
  fmtUptime,
  friendlyNameOf,
  pctSorted,
} from './domain.js';
import { formatAction, formatOutcome } from './i18n.js';
import {
  $,
  ensureSpringLoop,
  exactCtOf,
  iconUrlFor,
  makeAppIconImg,
  reducedMotionQuery,
  rowCache,
  springs,
  store,
  svgEl,
  syncUrl,
  tr,
} from './state.js';
import { drawBudgetRuler } from './charts.js';

let onOpenInspector = () => {};

export function configureMonitorViews(deps) {
  if (deps && typeof deps.openInspector === 'function') onOpenInspector = deps.openInspector;
}

export function applySortHeaders() {
  const procTable = $('proc-table');
  for (const th of procTable.tHead.rows[0].cells) {
    if (th.dataset.key === store.sortKey) th.setAttribute('aria-sort', store.sortDir);
    else th.removeAttribute('aria-sort');
  }
  $('mobile-sort').value = store.sortKey;
}

export function handleSortButton(btn) {
  const th = btn.closest('th');
  if (!th || !th.dataset.key) return;
  const key = th.dataset.key;
  store.sortDir = (store.sortKey === key && store.sortDir === 'descending') ? 'ascending' : 'descending';
  store.sortKey = key;
  applySortHeaders();
  syncUrl(false);
  renderProcessTable();
  $('sort-status').textContent = tr().sorted_by(btn.textContent.trim(), store.sortDir);
}

function entryCacheKey(entry) {
  if (entry.isGroup) return `g:${entry.group.key}`;
  const pid = entry.proc.identity.pid;
  return `p:${pid}:${exactCtOf(pid, entry.proc)}`;
}

function createProcessRow(d) {
  const trEl = document.createElement('tr');
  trEl.tabIndex = 0;
  trEl.addEventListener('click', () => { if (trEl._activate) trEl._activate(); });
  trEl.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      if (trEl._activate) trEl._activate();
    }
  });

  const thName = document.createElement('th'); thName.scope = 'row';
  const tdPid = document.createElement('td'); tdPid.className = 'cell-num cell-pid'; tdPid.dataset.label = d.col_pid;
  const tdCpu = document.createElement('td'); tdCpu.className = 'cell-num cell-cpu'; tdCpu.dataset.label = d.col_cpu;
  const tdMem = document.createElement('td'); tdMem.className = 'cell-num'; tdMem.dataset.label = d.col_memory;
  const tdIo = document.createElement('td'); tdIo.className = 'cell-num'; tdIo.dataset.label = d.col_disk;
  const tdStatus = document.createElement('td'); tdStatus.className = 'cell-status'; tdStatus.dataset.label = d.col_status;
  const tdChev = document.createElement('td'); tdChev.className = 'cell-chev'; tdChev.setAttribute('aria-hidden', 'true');

  const nameWrap = document.createElement('div');
  nameWrap.className = 'proc-name-cell';
  const indentEl = document.createElement('span');
  indentEl.className = 'tree-indent';
  indentEl.hidden = true;
  const disc = document.createElement('span');
  disc.className = 'proc-disc';
  const discSvg = svgEl('svg', { width: 12, height: 12, viewBox: '0 0 16 16', class: 'ico ico-sm' });
  discSvg.appendChild(svgEl('polyline', { points: '6 4 10 8 6 12' }));
  disc.appendChild(discSvg);
  const ico = document.createElement('img');
  ico.className = 'app-ico';
  ico.alt = '';
  ico.loading = 'lazy';
  ico.decoding = 'async';
  const stack = document.createElement('div');
  stack.className = 'proc-label-stack';
  const titleEl = document.createElement('span');
  titleEl.className = 'proc-friendly';
  const cntEl = document.createElement('span');
  cntEl.className = 'proc-count-pill';
  cntEl.hidden = true;
  const subEl = document.createElement('span');
  subEl.className = 'proc-exe-sub';
  subEl.hidden = true;
  stack.append(titleEl, cntEl, subEl);
  nameWrap.append(indentEl, disc, ico, stack);
  thName.appendChild(nameWrap);

  const cpuWrap = document.createElement('div');
  cpuWrap.className = 'cpu-cell-wrap';
  const cpuTxt = document.createElement('span');
  const cpuTrack = document.createElement('div');
  cpuTrack.className = 'cpu-hairline';
  const cpuFill = document.createElement('div');
  cpuFill.className = 'cpu-hairline-fill';
  cpuTrack.appendChild(cpuFill);
  cpuWrap.append(cpuTxt, cpuTrack);
  tdCpu.appendChild(cpuWrap);

  const statusBadge = document.createElement('span');
  statusBadge.hidden = true;
  tdStatus.appendChild(statusBadge);

  const chevSvg = svgEl('svg', { width: 14, height: 14, viewBox: '0 0 16 16', class: 'ico ico-sm' });
  chevSvg.appendChild(svgEl('polyline', { points: '6 4 10 8 6 12' }));
  tdChev.appendChild(chevSvg);

  trEl.append(thName, tdPid, tdCpu, tdMem, tdIo, tdStatus, tdChev);
  trEl._refs = {
    indentEl, disc, discSvg, ico, titleEl, cntEl, subEl,
    tdPid, tdCpu, cpuTxt, cpuTrack, cpuFill, tdMem, tdIo, statusBadge, chevSvg,
  };
  return trEl;
}

function updateProcessRow(trEl, entry, d) {
  const r = trEl._refs;
  let cpuVal = 0, rssVal = 0, ioVal = 0, isExc = false, isRes = false, isFg = false;

  if (entry.isGroup) {
    const g = entry.group;
    trEl.className = 'proc-group-row';
    trEl.setAttribute('aria-expanded', entry.expanded ? 'true' : 'false');
    const gKey = g.key;
    trEl._activate = () => {
      if (store.expandedGroups.has(gKey)) store.expandedGroups.delete(gKey);
      else store.expandedGroups.add(gKey);
      renderProcessTable();
    };
    r.indentEl.hidden = true;
    r.disc.hidden = false;
    r.disc.dataset.expanded = entry.expanded ? 'true' : 'false';
    r.discSvg.style.visibility = 'visible';
    const iconCt = exactCtOf(g.rep.identity.pid, g.rep);
    const iconKey = `${g.rep.identity.pid}:${iconCt}`;
    if (r.ico.dataset.iconKey !== iconKey) {
      r.ico.dataset.iconKey = iconKey;
      r.ico.src = iconUrlFor(g.rep.identity.pid, iconCt);
    }
    r.titleEl.textContent = g.friendly;
    r.cntEl.hidden = false;
    r.cntEl.textContent = String(g.list.length);
    const showSub = g.friendly.toLowerCase() !== g.rep.name.toLowerCase();
    r.subEl.hidden = !showSub;
    if (showSub) r.subEl.textContent = g.rep.name;
    r.tdPid.textContent = `${g.list.length}×`;
    r.chevSvg.style.visibility = 'hidden';
    cpuVal = g.cpu; rssVal = g.rss; ioVal = g.io;
    isExc = g.high; isRes = g.res; isFg = g.fg;
  } else {
    const p = entry.proc;
    const pid = p.identity.pid;
    trEl.className = entry.indent > 0 ? 'proc-child-row' : '';
    trEl.removeAttribute('aria-expanded');
    trEl._activate = () => onOpenInspector(pid);
    if (entry.indent > 0) {
      r.indentEl.hidden = false;
      r.indentEl.style.marginLeft = `${entry.indent * 16}px`;
      r.disc.hidden = true;
    } else if (entry.inGroupedView) {
      r.indentEl.hidden = true;
      r.disc.hidden = false;
      r.disc.dataset.expanded = 'false';
      r.discSvg.style.visibility = 'hidden';
    } else {
      r.indentEl.hidden = true;
      r.disc.hidden = true;
    }
    const iconCt = exactCtOf(pid, p);
    const iconKey = `${pid}:${iconCt}`;
    if (r.ico.dataset.iconKey !== iconKey) {
      r.ico.dataset.iconKey = iconKey;
      r.ico.src = iconUrlFor(pid, iconCt);
    }
    const friendly = friendlyNameOf(p.name, null);
    r.titleEl.textContent = entry.indent > 0 ? p.name : friendly;
    r.cntEl.hidden = true;
    const showSub = entry.indent === 0 && friendly.toLowerCase() !== String(p.name || '').toLowerCase();
    r.subEl.hidden = !showSub;
    if (showSub) r.subEl.textContent = p.name;
    r.tdPid.textContent = String(pid);
    r.chevSvg.style.visibility = 'visible';
    cpuVal = p.cpu_percent || 0;
    rssVal = p.working_set_bytes || 0;
    ioVal = (p.io_read_bytes_per_sec || 0) + (p.io_write_bytes_per_sec || 0);
    isExc = cpuVal >= 25 || (p.lavd && p.lavd.class === 'batch_hog');
    isRes = store.manualRestrainedPids.has(pid);
    isFg = Boolean(p.is_foreground);
  }

  r.tdCpu.dataset.hot = isExc ? 'true' : 'false';
  r.cpuTxt.textContent = `${cpuVal.toFixed(1)}%`;
  r.cpuTrack.style.visibility = cpuVal >= 0.4 ? 'visible' : 'hidden';
  r.cpuFill.style.transform = `scaleX(${Math.min(1, Math.max(0.06, cpuVal / 100)).toFixed(3)})`;
  r.tdMem.textContent = fmtMib(rssVal);
  r.tdIo.textContent = fmtRate(ioVal);

  if (isRes) {
    r.statusBadge.hidden = false;
    r.statusBadge.className = 'restrained-badge';
    r.statusBadge.textContent = d.badge_restrained;
  } else if (isExc) {
    r.statusBadge.hidden = false;
    r.statusBadge.className = 'exc-badge';
    r.statusBadge.textContent = d.badge_high_load;
  } else if (isFg) {
    r.statusBadge.hidden = false;
    r.statusBadge.className = 'fg-label';
    r.statusBadge.textContent = d.badge_active;
  } else {
    r.statusBadge.hidden = true;
    r.statusBadge.textContent = '';
  }
}

export function renderProcessTable() {
  const d = tr();
  const filterInput = $('proc-filter');
  const clearBtn = $('btn-clear-filter');
  const procTbody = $('proc-tbody');
  const q = filterInput.value.trim().toLowerCase();
  clearBtn.hidden = !q;

  const filtered = store.latestProcs.filter((p) => {
    const cat = classifyProc(p);
    const isExc = (p.cpu_percent || 0) >= 25 || (p.lavd && p.lavd.class === 'batch_hog');
    const isRes = store.manualRestrainedPids.has(p.identity.pid);
    if (store.category === 'apps' && cat !== 'apps') return false;
    if (store.category === 'background' && cat === 'apps') return false;
    if (store.category === 'high' && !(isExc || isRes)) return false;
    if (!q) return true;
    const friendly = friendlyNameOf(p.name, null).toLowerCase();
    return String(p.name || '').toLowerCase().includes(q)
      || friendly.includes(q)
      || String(p.identity.pid).includes(q);
  });

  const entries = buildDisplayEntries(filtered, {
    viewMode: store.viewMode,
    sortKey: store.sortKey,
    sortDir: store.sortDir,
    expandedGroups: store.expandedGroups,
    manualRestrainedPids: store.manualRestrainedPids,
  });
  const limit = (store.showAllRows || q || store.category !== 'all')
    ? entries.length
    : Math.min(28, entries.length);
  const visible = entries.slice(0, limit);

  if (store.viewMode === 'grouped' && !q) {
    $('reconcile-meta').textContent = d.reconcile_groups(entries.length, store.latestProcs.length);
  } else if (q) {
    $('reconcile-meta').textContent = d.reconcile_match(filtered.length, store.latestProcs.length);
  } else {
    $('reconcile-meta').textContent = d.reconcile_shown(visible.length, store.latestProcs.length);
  }

  const moreBtn = $('btn-show-more');
  if (entries.length > 28 && !q && store.category === 'all') {
    moreBtn.hidden = false;
    moreBtn.textContent = store.showAllRows ? d.show_fewer : d.show_more(entries.length - 28);
  } else {
    moreBtn.hidden = true;
  }

  const focusedRow = procTbody.contains(document.activeElement) ? document.activeElement : null;
  const nextKeys = new Set();
  const orderedRows = [];
  for (const entry of visible) {
    const key = entryCacheKey(entry);
    nextKeys.add(key);
    let trEl = rowCache.get(key);
    if (!trEl) {
      trEl = createProcessRow(d);
      rowCache.set(key, trEl);
    }
    updateProcessRow(trEl, entry, d);
    orderedRows.push(trEl);
  }
  for (const [key, row] of rowCache.entries()) {
    if (!nextKeys.has(key)) {
      if (row.parentNode === procTbody) row.remove();
      rowCache.delete(key);
    }
  }
  const canMoveBefore = typeof procTbody.moveBefore === 'function';
  let cursor = procTbody.firstElementChild;
  for (const trEl of orderedRows) {
    if (trEl === cursor) {
      cursor = cursor.nextElementSibling;
    } else if (canMoveBefore && trEl.parentNode === procTbody) {
      procTbody.moveBefore(trEl, cursor);
    } else {
      procTbody.insertBefore(trEl, cursor);
    }
  }
  while (cursor) {
    const next = cursor.nextElementSibling;
    cursor.remove();
    cursor = next;
  }
  if (!canMoveBefore && focusedRow && document.activeElement !== focusedRow && procTbody.contains(focusedRow)) {
    focusedRow.focus({ preventScroll: true });
  }
}

export function renderAnalytics(data) {
  const d = tr();
  const snap = data.snapshot;
  const s = snap.sample;
  const hist = data.history || [];
  const decisions = data.decisions || [];

  $('stat-uptime').textContent = fmtUptime(snap.system_uptime_secs || data.uptime_secs || 0, store.lang);
  const avgCpu = hist.length
    ? hist.reduce((a, x) => a + (x.total_cpu_percent || 0), 0) / hist.length
    : (s.total_cpu_percent || 0);
  const peakCpu = hist.length
    ? Math.max(...hist.map((x) => x.total_cpu_percent || 0))
    : (s.total_cpu_percent || 0);
  $('stat-cpu-avg').textContent = `${avgCpu.toFixed(1)}% / ${peakCpu.toFixed(1)}%`;

  const qs = hist
    .map((x) => x.conformal_latency ? x.conformal_latency.conformal_upper_ms : null)
    .filter((v) => typeof v === 'number')
    .toSorted((a, b) => a - b);
  $('stat-lat-pct').textContent = qs.length
    ? `${pctSorted(qs, 0.5).toFixed(1)} / ${pctSorted(qs, 0.95).toFixed(1)} / ${pctSorted(qs, 0.99).toFixed(1)} ms`
    : '—';

  const applied = decisions.filter((x) => x.outcome === 'applied').length;
  const trimmed = decisions
    .filter((x) => x.outcome === 'applied' && x.action && x.action.kind === 'trim_working_set')
    .reduce((a, x) => a + (x.action.rss_bytes || 0), 0);
  $('stat-actions').textContent = trimmed > 0 ? `${applied}  •  ${fmtMib(trimmed)}` : `${applied} / ${decisions.length}`;

  const totalPhys = Math.max(1, s.total_phys_bytes || 1);
  const usedPhys = Math.min(totalPhys, s.used_phys_bytes || 0);
  let appWs = 0, otherWs = 0;
  for (const p of (snap.processes || [])) {
    if (classifyProc(p) === 'apps') appWs += (p.working_set_bytes || 0);
    else otherWs += (p.working_set_bytes || 0);
  }
  const sumWs = appWs + otherWs;
  const appPhys = (sumWs > usedPhys && sumWs > 0)
    ? Math.round((appWs / sumWs) * usedPhys)
    : Math.min(usedPhys, appWs);
  const sysCache = Math.max(0, usedPhys - appPhys);
  const freePhys = Math.max(0, totalPhys - usedPhys);
  const gb = (b) => `${(b / 1073741824).toFixed(1)} GB`;

  $('stat-mem-summary').textContent = `${gb(usedPhys)} / ${gb(totalPhys)} (${s.memory_load_percent || 0}%)`;
  $('mem-seg-active').style.width = `${((appPhys / totalPhys) * 100).toFixed(1)}%`;
  $('mem-seg-cache').style.width = `${((sysCache / totalPhys) * 100).toFixed(1)}%`;

  const leg = $('stat-mem-legend');
  leg.replaceChildren();
  for (const [col, lbl, val] of [
    ['var(--focus)', d.analytics_mem_active, gb(appPhys)],
    ['var(--hair-strong)', d.analytics_mem_standby, gb(sysCache)],
    ['var(--hair)', d.analytics_mem_free, gb(freePhys)],
  ]) {
    const it = document.createElement('span'); it.className = 'mem-leg-item';
    const dot = document.createElement('span'); dot.className = 'mem-dot'; dot.style.background = col;
    const txt = document.createElement('span'); txt.textContent = `${lbl}: ${val}`;
    it.append(dot, txt);
    leg.appendChild(it);
  }

  const grouped = new Map();
  for (const p of (snap.processes || [])) {
    const key = String(p.name || '').toLowerCase();
    if (!grouped.has(key)) {
      grouped.set(key, {
        friendly: friendlyNameOf(p.name, null),
        pid: p.identity.pid, ct: exactCtOf(p.identity.pid, p), count: 0, cpu: 0, rss: 0,
      });
    }
    const g = grouped.get(key);
    g.count += 1;
    g.cpu += p.cpu_percent || 0;
    g.rss += p.working_set_bytes || 0;
  }
  const apps = Array.from(grouped.values());
  const topCpu = apps.toSorted((a, b) => (b.cpu - a.cpu) || (b.rss - a.rss) || a.friendly.localeCompare(b.friendly)).slice(0, 5);
  const topMem = apps.toSorted((a, b) => (b.rss - a.rss) || (b.cpu - a.cpu) || a.friendly.localeCompare(b.friendly)).slice(0, 5);

  const paintRank = (container, items, isCpu) => {
    container.replaceChildren();
    const maxV = items.length ? Math.max(isCpu ? 1 : 1024, isCpu ? items[0].cpu : items[0].rss) : 1;
    items.forEach((a, idx) => {
      const row = document.createElement('div'); row.className = 'rank-item';
      const head = document.createElement('div'); head.className = 'rank-head';
      const left = document.createElement('span'); left.className = 'rank-name';
      const nameTxt = document.createElement('span');
      nameTxt.textContent = a.count > 1 ? `${a.friendly} (${a.count})` : a.friendly;
      left.append(makeAppIconImg(a.pid, a.ct), nameTxt);
      const val = document.createElement('span'); val.className = 'rank-val';
      const hot = isCpu && a.cpu >= 25;
      val.dataset.hot = hot ? 'true' : 'false';
      val.textContent = isCpu ? `${a.cpu.toFixed(1)}%` : fmtMib(a.rss);
      head.append(left, val);
      const track = document.createElement('div'); track.className = 'rank-track';
      const fill = document.createElement('div'); fill.className = 'rank-fill';
      if (idx === 0) fill.dataset.top = 'true';
      if (hot) fill.dataset.hot = 'true';
      const cur = isCpu ? a.cpu : a.rss;
      fill.style.width = `${Math.min(100, Math.max(3, Math.round((cur / maxV) * 100)))}%`;
      track.appendChild(fill);
      row.append(head, track);
      container.appendChild(row);
    });
  };
  paintRank($('rank-top-cpu'), topCpu, true);
  paintRank($('rank-top-mem'), topMem, false);
}

export function renderActivity(decisions) {
  const d = tr();
  const empty = $('activity-empty');
  const list = $('activity-list');
  $('nav-activity-count').textContent = decisions.length > 0 ? String(decisions.length) : '';
  if (!decisions.length) {
    empty.hidden = false;
    list.hidden = true;
    return;
  }
  empty.hidden = true;
  list.hidden = false;
  list.replaceChildren();
  for (const item of decisions.slice(0, 60)) {
    const li = document.createElement('li'); li.className = 'activity-item';
    if (item.pid) {
      li.dataset.clickable = 'true';
      li.tabIndex = 0;
      li.addEventListener('click', () => onOpenInspector(item.pid));
      li.addEventListener('keydown', (e) => {
        if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); onOpenInspector(item.pid); }
      });
    }
    const main = document.createElement('div'); main.className = 'activity-main';
    const desc = document.createElement('div'); desc.className = 'activity-desc';
    desc.textContent = `${item.process_name} — ${formatAction(item.action, store.lang)}`;
    const pidEl = document.createElement('div'); pidEl.className = 'activity-pid';
    pidEl.textContent = item.pid ? `PID ${item.pid}` : d.system_lbl;
    main.append(desc, pidEl);
    const { tag, kind } = formatOutcome(item.outcome, d);
    const tagEl = document.createElement('span');
    tagEl.className = 'activity-tag'; tagEl.dataset.kind = kind; tagEl.textContent = tag;
    li.append(main, tagEl);
    list.appendChild(li);
  }
}

export function renderDiagnostics(data) {
  const d = tr();
  const s = data.snapshot.sample;
  const conf = s.conformal_latency;
  const qHat = conf ? conf.conformal_upper_ms : 0;
  const budget = conf ? conf.budget_ms : 2;
  const cusum = conf ? conf.e_cusum_value : 0;
  const over = qHat > budget;

  const qEl = $('diag-qhat');
  qEl.textContent = d.diag_qhat(qHat.toFixed(2), budget.toFixed(1));
  qEl.dataset.alert = over ? 'true' : 'false';
  springs.rulerBudget = budget;
  if (reducedMotionQuery.matches || store.view !== 'diagnostics') {
    springs.rulerQ.snap(qHat);
    drawBudgetRuler($('diag-ruler'), qHat, budget);
  } else {
    springs.rulerQ.setTarget(qHat);
    ensureSpringLoop();
  }

  const wct = data.snapshot.wct_dependency || { acyclic_blocker_pids: [], deadlock_cycle_pids: [] };
  $('diag-gate-foot').textContent = d.diag_foot(cusum.toFixed(2), wct.acyclic_blocker_pids.length, wct.deadlock_cycle_pids.length);

  const svcMib = (s.self_kpi.rss_bytes || 0) / 1048576;
  const webMib = (data.web_rss_bytes || 0) / 1048576;
  const topo = data.topology || {};
  const partMode = topo.partition ? topo.partition.mode : 'Standard';
  const items = [
    [d.diag_conn, data.mode === 'service_ipc' ? d.diag_conn_ipc : d.diag_conn_standalone],
    [d.diag_svc_overhead, `${(s.self_kpi.cpu_percent || 0).toFixed(2)}% CPU   ${svcMib.toFixed(1)} MiB RSS`],
    [d.diag_web_footprint, d.diag_svc_handles(webMib.toFixed(1), s.self_kpi.handle_count || 0)],
    [d.diag_restrained, d.diag_restraints_val(data.enforced_restraints || 0, data.active_restraints || 0)],
    [d.diag_topo, d.diag_cores_val(topo.logical_count || '—', partMode)],
  ];
  const rows = $('diag-rows');
  rows.replaceChildren();
  for (const [k, v] of items) {
    const row = document.createElement('div'); row.className = 'diag-row';
    const dk = document.createElement('div'); dk.className = 'diag-key'; dk.textContent = k;
    const dv = document.createElement('div'); dv.className = 'diag-val'; dv.textContent = v;
    row.append(dk, dv);
    rows.appendChild(row);
  }
}
