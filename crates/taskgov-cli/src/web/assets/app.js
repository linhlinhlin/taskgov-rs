// TaskGov Web Console bootstrapper: coordinates store, live polling, views, inspector, and Ctrl+K palette.

import { VALID_VIEWS, VIEW_ORDER, fmtRate } from './domain.js';
import {
  $,
  ensureSpringLoop,
  exactCtOf,
  moveNavIndicator,
  paintLivingTelemetry,
  reducedMotionQuery,
  renderPauseIcon,
  rowCache,
  schemeMeta,
  setToast,
  springs,
  store,
  syncUrl,
  systemDarkQuery,
  toggleTheme,
  tr,
  updateThemeUi,
  urlParams,
} from './state.js';
import {
  bindChartHovers,
  drawBudgetRuler,
  drawInspectSparkline,
  drawLineChart,
  renderPerCore,
} from './charts.js';
import {
  applySortHeaders,
  configureMonitorViews,
  handleSortButton,
  renderActivity,
  renderAnalytics,
  renderDiagnostics,
  renderProcessTable,
} from './views_monitor.js';
import {
  configureSystemViews,
  loadWaitDetail,
  refreshPorts,
  refreshServices,
  refreshStartup,
  renderServicesTable,
  renderWaitChainsPanel,
} from './views_system.js';
import {
  applyInspectActionEnablement,
  bindInspectorAndWelcomeEvents,
  configureInspector,
  openInspector,
  openWelcome,
  setEndConfirmState,
  syncInspectActionButtons,
  updateWelcomeStepUi,
} from './inspector.js';
import {
  bindCommandPaletteEvents,
  configureCommandPalette,
  openCommandPalette,
} from './palette.js';

let stateInFlight = false;
let forceRefreshQueued = false;

springs.onRulerPaint = drawBudgetRuler;

function syncModeButtons(dryRun, activeRestraints, enforcedRestraints) {
  const d = tr();
  store.dryRun = Boolean(dryRun);
  if (typeof activeRestraints === 'number') store.activeRestraints = activeRestraints;
  if (typeof enforcedRestraints === 'number') store.enforcedRestraints = enforcedRestraints;
  const isEnforcing = !store.dryRun;
  $('app-shell').dataset.enforcing = isEnforcing ? 'true' : 'false';
  $('welcome-dialog').dataset.enforcing = isEnforcing ? 'true' : 'false';
  $('btn-mode').dataset.enforcing = isEnforcing ? 'true' : 'false';
  $('lbl-mode').textContent = isEnforcing ? d.pause_protection : d.enable_protection;

  const wModeBtn = $('btn-welcome-mode');
  wModeBtn.textContent = isEnforcing ? d.mode_protect : d.mode_observe;
  wModeBtn.classList.toggle('btn-active', isEnforcing);
  $('btn-restore').hidden = !(isEnforcing || store.activeRestraints > 0 || store.enforcedRestraints > 0 || store.manualRestrainedPids.size > 0);
}

async function toggleProtectionMode() {
  const nextDry = !store.dryRun;
  try {
    const res = await fetch('/api/dry-run', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ dry_run: nextDry }),
    });
    const out = await res.json();
    if (out.ok) {
      syncModeButtons(nextDry);
      setToast(nextDry ? tr().toast_prot_paused : tr().toast_prot_enabled);
      refreshState(true);
    } else {
      setToast(`${out.error}`);
    }
  } catch (err) {
    setToast(`${err}`);
  }
}

async function triggerRestoreAll() {
  try {
    const res = await fetch('/api/restore-all', {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}',
    });
    const out = await res.json();
    setToast(out.ok ? tr().toast_restored : `${out.error}`);
    refreshState(true);
  } catch (err) { setToast(`${err}`); }
}

function togglePauseSampling() {
  store.paused = !store.paused;
  $('app-shell').dataset.paused = store.paused ? 'true' : 'false';
  $('welcome-dialog').dataset.paused = store.paused ? 'true' : 'false';
  $('btn-pause').classList.toggle('btn-active', store.paused);
  $('lbl-pause').textContent = store.paused ? tr().resume : tr().pause;
  renderPauseIcon($('ico-pause'), store.paused);
  if (store.paused) {
    if (reducedMotionQuery.matches) { springs.nekoAngle.snap(-24); paintLivingTelemetry(); }
    else { springs.nekoAngle.setTarget(-24); ensureSpringLoop(); }
  }
  setToast(store.paused ? tr().toast_sampling_paused : tr().toast_sampling_resumed);
  if (!store.paused) refreshState();
}

function setView(view, skipUrl, withTransition) {
  if (!VALID_VIEWS.has(view)) view = 'processes';
  const changed = store.view !== view;
  store.view = view;
  const applyDom = () => {
    $('view-title').textContent = tr()[`nav_${view}`] || view;
    for (const btn of document.querySelectorAll('.nav-item')) {
      if (btn.dataset.view === view) btn.setAttribute('aria-current', 'page');
      else btn.removeAttribute('aria-current');
    }
    for (const v of VALID_VIEWS) $(`panel-${v}`).hidden = v !== view;
  };

  if (withTransition && changed && document.startViewTransition && !reducedMotionQuery.matches) {
    const vt = document.startViewTransition(applyDom);
    vt.finished.catch(() => {}).finally(() => { $('view-title').focus({ preventScroll: true }); });
  } else {
    applyDom();
    if (withTransition && changed) $('view-title').focus({ preventScroll: true });
  }
  moveNavIndicator(!withTransition);
  if (!skipUrl) syncUrl(false);
  if (view === 'ports') refreshPorts();
  if (view === 'startup') refreshStartup();
  if (view === 'services') refreshServices();
  if (view === 'wait_chains') renderWaitChainsPanel();
}

function applyLocale() {
  const d = tr();
  const filterInput = $('proc-filter');
  document.documentElement.lang = store.lang;
  for (const el of document.querySelectorAll('[data-i18n]')) {
    const key = el.dataset.i18n;
    if (typeof d[key] === 'string') el.textContent = d[key];
  }
  filterInput.placeholder = d.filter_placeholder;
  $('cmd-input').placeholder = d.cmd_placeholder;
  $('cell-resp').title = d.resp_tooltip;
  $('lbl-lang').textContent = d.lang_code;
  $('lbl-welcome-lang').textContent = d.lang_code;
  $('lbl-pause').textContent = store.paused ? d.resume : d.pause;
  renderPauseIcon($('ico-pause'), store.paused);
  $('btn-ports-listen').textContent = store.portsListeningOnly ? d.listening_only : d.all_endpoints;
  $('view-title').textContent = d[`nav_${store.view}`] || d.nav_processes;
  for (const btn of document.querySelectorAll('.nav-item[data-view]')) {
    const lbl = d[`nav_${btn.dataset.view}`];
    if (lbl) btn.title = lbl;
  }
  const isCollapsed = $('app-shell').dataset.collapsed === 'true';
  const colLbl = isCollapsed ? d.sidebar_expand : d.sidebar_collapse;
  $('btn-sidebar-collapse').title = colLbl;
  $('btn-sidebar-collapse').setAttribute('aria-label', colLbl);
  $('btn-sidebar-collapse').setAttribute('aria-expanded', isCollapsed ? 'false' : 'true');
  $('btn-sidebar-search').title = d.sidebar_search;
  $('btn-sidebar-search').setAttribute('aria-label', d.sidebar_search);
  $('btn-open-welcome').title = d.welcome_guide;
  $('btn-theme').title = d.sidebar_toggle_theme;
  $('btn-theme').setAttribute('aria-label', d.sidebar_toggle_theme);
  $('btn-lang').title = d.sidebar_switch_lang;
  $('btn-lang').setAttribute('aria-label', d.sidebar_switch_lang);
  for (const row of rowCache.values()) {
    row.children[1].dataset.label = d.col_pid;
    row.children[2].dataset.label = d.col_cpu;
    row.children[3].dataset.label = d.col_memory;
    row.children[4].dataset.label = d.col_disk;
    row.children[5].dataset.label = d.col_status;
  }
  updateThemeUi();
  updateWelcomeStepUi();
  syncModeButtons(store.dryRun, store.activeRestraints, store.enforcedRestraints);
  if (store.lastData) renderDataSnapshot(store.lastData);
  if (store.view === 'ports') refreshPorts();
  if (store.view === 'startup') refreshStartup();
  if (store.view === 'services') renderServicesTable();
  if (store.view === 'wait_chains') renderWaitChainsPanel();
  $('svc-filter-input').placeholder = store.lang === 'vi' ? 'Lọc tên dịch vụ…' : 'Filter services…';
  requestAnimationFrame(() => moveNavIndicator(true));
}

function toggleLang() {
  store.lang = store.lang === 'vi' ? 'en' : 'vi';
  try { localStorage.setItem('taskgov.lang', store.lang); } catch (_) {}
  applyLocale();
  syncUrl(false);
}

function renderDataSnapshot(data) {
  const d = tr();
  const isSvc = data.mode === 'service_ipc';
  $('conn-status').dataset.state = isSvc ? 'online' : 'standalone';
  $('conn-status-text').textContent = isSvc ? d.sidebar_svc_short : d.sidebar_local_short;
  store.manualRestrainedPids = new Set(data.manual_restrained_pids || []);
  syncModeButtons(data.dry_run, data.active_restraints || 0, data.enforced_restraints || 0);

  const s = data.snapshot.sample;
  const pulseConf = s.conformal_latency;
  $('pulse-latency').textContent = pulseConf
    ? d.pulse_lat(pulseConf.conformal_upper_ms.toFixed(1), pulseConf.budget_ms.toFixed(1))
    : '—';
  $('pulse-restraints').textContent = d.pulse_mode(!data.dry_run, data.enforced_restraints || 0);
  const webMibPulse = ((data.web_rss_bytes || 0) / 1048576).toFixed(1);
  $('pulse-footprint').textContent = d.pulse_foot(webMibPulse, (data.snapshot.processes || []).length);

  const hist = data.history || [];
  const ramUsed = (s.used_phys_bytes || 0) / 1073741824;
  const ramTot = (s.total_phys_bytes || 0) / 1073741824;

  const topo = data.topology || {};
  $('fact-cpu').textContent = topo.logical_count ? d.fact_cores(topo.logical_count) : '—';
  $('fact-ram').textContent = `${ramTot.toFixed(1)} GB RAM`;
  $('fact-engine').textContent = isSvc ? d.fact_svc_ok : d.fact_standalone;
  $('welcome-svc-chip').textContent = isSvc ? d.chip_svc_active : d.chip_standalone;
  $('welcome-svc-chip').dataset.ok = isSvc ? 'true' : 'false';
  $('welcome-svc-desc').textContent = isSvc ? d.setup_svc_ok : d.setup_svc_standalone;

  if (Date.now() > store.toastUntil) {
    const fg = (data.snapshot.processes || []).find((p) => p.identity.pid === s.foreground_pid);
    const subEl = $('view-sub');
    subEl.textContent = fg ? `${d.active_window}: ${fg.name}` : '';
    delete subEl.dataset.tone;
  }

  const cpuNorm = Math.min(1, Math.max(0, (s.total_cpu_percent || 0) / 100));
  const memNorm = Math.min(1, Math.max(0, (s.memory_load_percent || 0) / 100));
  const gpuNorm = Math.min(1, Math.max(0, (s.gpu_percent || 0) / 100));
  const conf0 = s.conformal_latency;
  const respNorm = conf0 ? Math.min(1, Math.max(0, conf0.conformal_upper_ms / (Math.max(conf0.budget_ms, 0.5) * 1.5))) : 0;
  const liveLoad = Math.max(respNorm, cpuNorm * 0.85);
  const targetDeg = store.paused
    ? -24
    : Math.max(-30, Math.min(34, -30 + liveLoad * 60 + (store.dryRun ? 0 : 4)));

  $('bar-cpu').dataset.alert = (s.total_cpu_percent || 0) >= 80 ? 'true' : 'false';
  $('bar-mem').dataset.alert = (s.memory_load_percent || 0) >= 85 ? 'true' : 'false';
  $('bar-gpu').dataset.alert = (s.gpu_percent || 0) >= 80 ? 'true' : 'false';
  $('bar-resp').dataset.alert = conf0 && conf0.conformal_upper_ms > conf0.budget_ms ? 'true' : 'false';

  if (reducedMotionQuery.matches) {
    springs.cpuBar.snap(cpuNorm); springs.memBar.snap(memNorm);
    springs.gpuBar.snap(gpuNorm); springs.respBar.snap(respNorm);
    springs.nekoAngle.snap(targetDeg);
    paintLivingTelemetry();
  } else {
    let wake = false;
    if (store.view === 'processes') {
      if (Math.abs(springs.cpuBar.pos - cpuNorm) >= 0.01) { springs.cpuBar.setTarget(cpuNorm); wake = true; }
      if (Math.abs(springs.memBar.pos - memNorm) >= 0.01) { springs.memBar.setTarget(memNorm); wake = true; }
      if (Math.abs(springs.gpuBar.pos - gpuNorm) >= 0.01) { springs.gpuBar.setTarget(gpuNorm); wake = true; }
      if (Math.abs(springs.respBar.pos - respNorm) >= 0.01) { springs.respBar.setTarget(respNorm); wake = true; }
    } else {
      springs.cpuBar.snap(cpuNorm); springs.memBar.snap(memNorm);
      springs.gpuBar.snap(gpuNorm); springs.respBar.snap(respNorm);
    }
    if (Math.abs(springs.nekoAngle.pos - targetDeg) >= 0.6) {
      springs.nekoAngle.setTarget(targetDeg);
      wake = true;
    }
    if (wake) ensureSpringLoop();
    else paintLivingTelemetry();
  }

  $('sum-cpu').textContent = `${(s.total_cpu_percent || 0).toFixed(1)}%`;
  $('sum-cpu').dataset.alert = (s.total_cpu_percent || 0) >= 80 ? 'true' : 'false';
  $('sum-mem').textContent = `${ramUsed.toFixed(1)} / ${ramTot.toFixed(1)} GB`;
  $('sum-mem').dataset.alert = (s.memory_load_percent || 0) >= 85 ? 'true' : 'false';
  $('sum-gpu').textContent = s.gpu_percent !== null && s.gpu_percent !== undefined
    ? `${s.gpu_percent.toFixed(1)}%` : d.unavailable;
  $('sum-gpu').dataset.alert = (s.gpu_percent || 0) >= 80 ? 'true' : 'false';

  const conf = s.conformal_latency;
  if (conf) {
    $('sum-resp').textContent = `${conf.conformal_upper_ms.toFixed(1)} ms`;
    $('sum-resp').dataset.alert = conf.conformal_upper_ms > conf.budget_ms ? 'true' : 'false';
  } else {
    $('sum-resp').textContent = '—';
    $('sum-resp').dataset.alert = 'false';
  }

  const cpuSeries = hist.map((x) => x.total_cpu_percent || 0);
  const memSeries = hist.map((x) => x.memory_load_percent || 0);
  const gpuSeries = hist.map((x) => x.gpu_percent || 0);
  const diskSeries = hist.map((x) => ((x.total_io_read_bps || 0) + (x.total_io_write_bps || 0)) / 1024);
  const netSeries = hist.map((x) => ((x.net_rx_bps || 0) + (x.net_tx_bps || 0)) / 1024);

  $('card-cpu').dataset.alert = (s.total_cpu_percent || 0) >= 80 ? 'true' : 'false';
  $('perf-cpu-val').textContent = `${(s.total_cpu_percent || 0).toFixed(1)}%`;
  $('perf-cpu-sub').textContent = d.cpu_sub(s.process_count || 0, s.thread_count || 0);
  drawLineChart($('chart-cpu'), 'hover-cpu', cpuSeries, 100, 80, (v) => `${v.toFixed(1)}%`);

  $('card-mem').dataset.alert = (s.memory_load_percent || 0) >= 85 ? 'true' : 'false';
  $('perf-mem-val').textContent = `${s.memory_load_percent || 0}%`;
  $('perf-mem-sub').textContent = d.ram_sub(ramUsed.toFixed(1), ramTot.toFixed(1));
  drawLineChart($('chart-mem'), 'hover-mem', memSeries, 100, 85, (v) => `${v.toFixed(0)}%`);

  const hasGpu = s.gpu_percent !== null && s.gpu_percent !== undefined;
  $('card-gpu').dataset.alert = hasGpu && s.gpu_percent >= 80 ? 'true' : 'false';
  $('perf-gpu-val').textContent = hasGpu ? `${s.gpu_percent.toFixed(1)}%` : '—';
  if (hasGpu) {
    const vram = Math.max(s.gpu_dedicated_used_bytes || 0, s.gpu_shared_used_bytes || 0) / 1048576;
    const engs = (data.snapshot.gpu_engines || []).slice(0, 3)
      .map((e) => `${e.name} ${(e.utilization_percent || 0).toFixed(0)}%`).join(' · ');
    $('perf-gpu-sub').textContent = engs ? `${d.gpu_sub(Math.round(vram))}  •  ${engs}` : d.gpu_sub(Math.round(vram));
  } else {
    $('perf-gpu-sub').textContent = d.no_gpu_counter;
  }
  drawLineChart($('chart-gpu'), 'hover-gpu', hasGpu ? gpuSeries : [], 100, 80, (v) => `${v.toFixed(1)}%`);

  const totalDisk = (s.total_io_read_bps || 0) + (s.total_io_write_bps || 0);
  $('perf-disk-val').textContent = fmtRate(totalDisk);
  $('perf-disk-sub').textContent = d.disk_sub(fmtRate(s.total_io_read_bps || 0), fmtRate(s.total_io_write_bps || 0));
  drawLineChart($('chart-disk'), 'hover-disk', diskSeries, Math.max(64, ...diskSeries), null, (v) => fmtRate(v * 1024));

  const totalNet = (s.net_rx_bps || 0) + (s.net_tx_bps || 0);
  $('perf-net-val').textContent = fmtRate(totalNet);
  $('perf-net-sub').textContent = d.net_sub(fmtRate(s.net_rx_bps || 0), fmtRate(s.net_tx_bps || 0));
  drawLineChart($('chart-net'), 'hover-net', netSeries, Math.max(32, ...netSeries), null, (v) => fmtRate(v * 1024));
  renderPerCore(data.snapshot.per_core_cpu_percent || []);

  store.latestProcs = data.snapshot.processes || [];
  store.creationTimeMap = new Map(Object.entries(data.creation_times || {}));
  if (store.modal.kind === 'inspect' && store.modal.pid !== null) {
    const mPid = store.modal.pid;
    const mCt = store.modal.creationTime;
    const liveP = store.latestProcs.find((p) =>
      p.identity.pid === mPid && (!mCt || exactCtOf(mPid, p) === mCt)
    );
    if (liveP && store.inspectTargetAlive) {
      if (!store.modal.creationTime) store.modal.creationTime = exactCtOf(mPid, liveP);
      store.inspectHistory.push(liveP.cpu_percent || 0);
      if (store.inspectHistory.length > 32) store.inspectHistory.shift();
      $('inspect-spark-val').textContent = `${(liveP.cpu_percent || 0).toFixed(1)}%`;
      drawInspectSparkline(store.inspectHistory);
    } else {
      store.inspectTargetAlive = false;
      store.inspectTargetHasPath = false;
      setEndConfirmState(false);
      $('inspect-path').textContent = d.inspect_exited;
    }
    syncInspectActionButtons(mPid, store.inspectTargetAlive && store.manualRestrainedPids.has(mPid));
    applyInspectActionEnablement();
  }
  renderProcessTable();
  renderAnalytics(data);
  renderActivity(data.decisions || []);
  renderDiagnostics(data);
  const dlCnt = (data.snapshot.wct_dependency && data.snapshot.wct_dependency.deadlock_cycle_pids)
    ? data.snapshot.wct_dependency.deadlock_cycle_pids.length : 0;
  $('nav-deadlock-count').textContent = dlCnt > 0 ? String(dlCnt) : '';
  if (store.view === 'wait_chains') renderWaitChainsPanel();
}

async function refreshState(force = false) {
  if (!force && (store.paused || store.tabHidden)) return;
  if (stateInFlight) {
    if (force) forceRefreshQueued = true;
    return;
  }
  stateInFlight = true;
  try {
    const res = await fetch('/api/state');
    const data = await res.json();
    if (!data.ok) {
      $('conn-status').dataset.state = 'error';
      $('conn-status-text').textContent = tr().conn_disconnected;
      setToast(data.error || tr().conn_disconnected);
      return;
    }
    store.lastData = data;
    renderDataSnapshot(data);
  } catch (err) {
    $('conn-status').dataset.state = 'error';
    $('conn-status-text').textContent = tr().conn_disconnected;
    setToast(`${err}`);
  } finally {
    stateInFlight = false;
    if (forceRefreshQueued) {
      forceRefreshQueued = false;
      refreshState(true);
    }
  }
}

// Wire module dependencies & DOM listeners cleanly.
configureMonitorViews({ openInspector });
configureSystemViews({ openInspector, refreshState });
configureInspector({ refreshState });
configureCommandPalette({
  setView,
  openInspector,
  toggleMode: toggleProtectionMode,
  restoreAll: triggerRestoreAll,
  togglePause: togglePauseSampling,
  toggleTheme,
  toggleLang,
  openWelcome,
});

bindChartHovers();
bindInspectorAndWelcomeEvents();
bindCommandPaletteEvents();

const filterInput = $('proc-filter');
const procTable = $('proc-table');
if (urlParams.get('q')) filterInput.value = urlParams.get('q');

procTable.addEventListener('command', (ev) => {
  if (ev.command === '--sort') handleSortButton(ev.source);
});
if (!('commandForElement' in HTMLButtonElement.prototype)) {
  for (const btn of procTable.tHead.querySelectorAll('button[command="--sort"]')) {
    btn.addEventListener('click', () => handleSortButton(btn));
  }
}

for (const btn of document.querySelectorAll('.nav-item')) {
  btn.addEventListener('click', () => setView(btn.dataset.view, false, true));
}
$('btn-theme').addEventListener('click', toggleTheme);
$('btn-welcome-theme').addEventListener('click', toggleTheme);
$('btn-lang').addEventListener('click', toggleLang);
$('btn-welcome-lang').addEventListener('click', toggleLang);
$('btn-mode').addEventListener('click', toggleProtectionMode);
$('btn-welcome-mode').addEventListener('click', toggleProtectionMode);
$('btn-restore').addEventListener('click', triggerRestoreAll);
$('btn-pause').addEventListener('click', togglePauseSampling);

$('btn-wait-refresh').addEventListener('click', () => {
  if (store.waitSelectedPid) loadWaitDetail(store.waitSelectedPid, store.waitSelectedCt);
  else renderWaitChainsPanel();
});
$('btn-startup-refresh').addEventListener('click', refreshStartup);
$('btn-services-refresh').addEventListener('click', refreshServices);
$('svc-filter-input').addEventListener('input', renderServicesTable);
for (const btn of document.querySelectorAll('#svc-filter-pills .pill-btn')) {
  btn.addEventListener('click', () => {
    store.servicesFilter = btn.dataset.flt || 'all';
    for (const b of document.querySelectorAll('#svc-filter-pills .pill-btn')) {
      b.setAttribute('aria-pressed', b === btn ? 'true' : 'false');
    }
    renderServicesTable();
  });
}
for (const btn of document.querySelectorAll('#proc-mode-seg .seg-btn')) {
  btn.addEventListener('click', () => {
    store.viewMode = btn.dataset.mode || 'grouped';
    for (const b of document.querySelectorAll('#proc-mode-seg .seg-btn')) {
      b.setAttribute('aria-pressed', b === btn ? 'true' : 'false');
    }
    renderProcessTable();
  });
}
for (const btn of document.querySelectorAll('#proc-cat-pills .pill-btn')) {
  btn.addEventListener('click', () => {
    store.category = btn.dataset.cat || 'all';
    for (const b of document.querySelectorAll('#proc-cat-pills .pill-btn')) {
      b.setAttribute('aria-pressed', b === btn ? 'true' : 'false');
    }
    renderProcessTable();
  });
}

const toggleSidebarCollapse = () => {
  const shell = $('app-shell');
  const next = shell.dataset.collapsed !== 'true';
  shell.dataset.collapsed = next ? 'true' : 'false';
  const d = tr();
  const lbl = next ? d.sidebar_expand : d.sidebar_collapse;
  $('btn-sidebar-collapse').title = lbl;
  $('btn-sidebar-collapse').setAttribute('aria-label', lbl);
  $('btn-sidebar-collapse').setAttribute('aria-expanded', next ? 'false' : 'true');
  requestAnimationFrame(() => moveNavIndicator(true));
};
if (typeof ResizeObserver === 'function') {
  new ResizeObserver(() => moveNavIndicator(true)).observe($('nav-list'));
}
$('app-shell').addEventListener('transitionend', (ev) => {
  if (ev.target === $('app-shell')) moveNavIndicator(true);
});
$('btn-sidebar-collapse').addEventListener('click', toggleSidebarCollapse);
$('brand-row').addEventListener('click', (e) => {
  if ($('app-shell').dataset.collapsed === 'true' && !e.target.closest('#btn-sidebar-collapse')) {
    toggleSidebarCollapse();
  }
});
$('btn-sidebar-search').addEventListener('click', openCommandPalette);

document.addEventListener('keydown', (e) => {
  if ((e.ctrlKey || e.metaKey) && !e.altKey && (e.key === 'k' || e.key === 'K')) {
    e.preventDefault();
    if (store.modal.kind === 'palette') {
      const dlg = $('cmd-dialog');
      if (dlg.open) dlg.close();
    } else {
      openCommandPalette();
    }
    return;
  }
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if (store.modal.kind !== 'none') return;
  const tag = (e.target && e.target.tagName) ? e.target.tagName.toLowerCase() : '';
  if (tag === 'input' || tag === 'textarea' || tag === 'select') return;
  if (e.key === '/') {
    e.preventDefault();
    if (store.view !== 'processes') setView('processes', false, true);
    filterInput.focus();
    filterInput.select();
  } else if (e.key >= '1' && e.key <= '9') {
    setView(VIEW_ORDER[Number(e.key) - 1], false, true);
  } else if (e.key === 'p' || e.key === 'P') {
    togglePauseSampling();
  } else if (e.key === 't' || e.key === 'T') {
    toggleTheme();
  } else if (e.key === 'l' || e.key === 'L') {
    toggleLang();
  }
});

$('btn-show-more').addEventListener('click', () => {
  store.showAllRows = !store.showAllRows;
  renderProcessTable();
});
$('mobile-sort').addEventListener('change', (ev) => {
  store.sortKey = ev.target.value;
  store.sortDir = (store.sortKey === 'name' || store.sortKey === 'pid') ? 'ascending' : 'descending';
  applySortHeaders();
  syncUrl(false);
  renderProcessTable();
});
filterInput.addEventListener('input', () => { syncUrl(false); renderProcessTable(); });
$('btn-clear-filter').addEventListener('click', () => {
  filterInput.value = '';
  syncUrl(false);
  renderProcessTable();
  filterInput.focus();
});
$('btn-ports-listen').addEventListener('click', () => {
  store.portsListeningOnly = !store.portsListeningOnly;
  $('btn-ports-listen').classList.toggle('btn-active', store.portsListeningOnly);
  $('btn-ports-listen').textContent = store.portsListeningOnly ? tr().listening_only : tr().all_endpoints;
  refreshPorts();
});
$('btn-ports-refresh').addEventListener('click', refreshPorts);

window.addEventListener('storage', (ev) => {
  if (ev.key === 'color-scheme') {
    if (schemeMeta) schemeMeta.content = (ev.newValue === 'light' || ev.newValue === 'dark') ? ev.newValue : 'light dark';
    updateThemeUi();
  } else if (ev.key === 'taskgov.lang' && (ev.newValue === 'vi' || ev.newValue === 'en')) {
    store.lang = ev.newValue;
    applyLocale();
  }
});
systemDarkQuery.addEventListener('change', updateThemeUi);
window.addEventListener('resize', () => moveNavIndicator(true));
document.addEventListener('visibilitychange', () => {
  store.tabHidden = document.visibilityState === 'hidden';
  if (!store.tabHidden && !store.paused) refreshState();
});

applySortHeaders();
applyLocale();
setView(store.view, true, false);
refreshState();

const wantsWelcome = urlParams.get('welcome') === '1'
  || (() => { try { return !localStorage.getItem('taskgov.welcomed'); } catch (_) { return false; } })();
if (wantsWelcome) openWelcome();

setInterval(() => { if (!store.paused && !store.tabHidden) refreshState(); }, 1000);
setInterval(() => { if (!store.paused && !store.tabHidden && store.view === 'ports') refreshPorts(); }, 5000);
