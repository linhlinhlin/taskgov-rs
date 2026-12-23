// Process Inspector modal & 2-step Welcome onboarding modal with mutual exclusion.

import { fmtMib, friendlyNameOf } from './domain.js';
import { formatManualActionMsg } from './i18n.js';
import {
  $,
  attachDialogHandlers,
  closeDialogSmooth,
  exactCtOf,
  iconUrlFor,
  setToast,
  store,
  syncUrl,
  tr,
} from './state.js';
import { drawInspectSparkline } from './charts.js';
import { loadInspectorWaitTab } from './views_system.js';

let onRefreshState = async () => {};

export function configureInspector(deps) {
  if (deps && typeof deps.refreshState === 'function') onRefreshState = deps.refreshState;
}

export function updateWelcomeStepUi() {
  const d = tr();
  const step = store.modal.kind === 'welcome' ? store.modal.step : 0;
  $('welcome-step-0').hidden = step !== 0;
  $('welcome-step-1').hidden = step !== 1;
  $('dot-0').dataset.active = step === 0 ? 'true' : 'false';
  $('dot-1').dataset.active = step === 1 ? 'true' : 'false';
  $('btn-welcome-left').textContent = step === 0 ? d.skip : d.back;
  $('btn-welcome-right').textContent = step === 0 ? d.continue_btn : d.open_taskgov;
}

export function openWelcome() {
  const welcomeDialog = $('welcome-dialog');
  const inspectDialog = $('inspect-dialog');
  const cmdDialog = $('cmd-dialog');
  if (inspectDialog.open) inspectDialog.close();
  if (cmdDialog && cmdDialog.open) cmdDialog.close();
  welcomeDialog.removeAttribute('data-closing');
  welcomeDialog.returnValue = '';
  store.modal = { kind: 'welcome', step: 0, pid: null, creationTime: null };
  updateWelcomeStepUi();
  if (!welcomeDialog.open) welcomeDialog.showModal();
}

export function finishWelcome() {
  try { localStorage.setItem('taskgov.welcomed', '1'); } catch (_) {}
  store.modal = { kind: 'none', step: 0, pid: null, creationTime: null };
  syncUrl(true);
  closeDialogSmooth($('welcome-dialog'));
}

export function setEndConfirmState(armed) {
  $('btn-inspect-end').hidden = armed;
  $('btn-inspect-confirm-end').hidden = !armed;
  $('btn-inspect-confirm-tree').hidden = !armed;
  $('btn-inspect-cancel-end').hidden = !armed;
}

export function applyInspectActionEnablement() {
  const blocked = store.inspectActionInFlight || !store.inspectTargetAlive;
  $('btn-inspect-restrain').disabled = blocked;
  $('btn-inspect-trim').disabled = blocked;
  $('btn-inspect-folder').disabled = blocked || !store.inspectTargetHasPath;
  $('btn-inspect-dump').disabled = blocked;
  $('btn-inspect-end').disabled = blocked;
  $('btn-inspect-confirm-end').disabled = blocked;
  $('btn-inspect-confirm-tree').disabled = blocked;
  $('btn-inspect-cancel-end').disabled = blocked;
}

export function syncInspectActionButtons(pid, isRestrained) {
  const d = tr();
  const btn = $('btn-inspect-restrain');
  btn.dataset.enforcing = isRestrained ? 'true' : 'false';
  btn.dataset.pid = String(pid);
  btn.dataset.action = isRestrained ? 'restore' : 'restrain';
  $('lbl-inspect-restrain').textContent = isRestrained ? d.act_restore : d.act_restrain;
  $('btn-inspect-trim').dataset.pid = String(pid);
  $('btn-inspect-folder').dataset.pid = String(pid);
  $('btn-inspect-dump').dataset.pid = String(pid);
  $('btn-inspect-end').dataset.pid = String(pid);
  $('btn-inspect-confirm-end').dataset.pid = String(pid);
  $('btn-inspect-confirm-tree').dataset.pid = String(pid);
}

export function setInspectTab(which) {
  store.inspectTab = which;
  const isWait = which === 'wait';
  $('tab-inspect-overview').setAttribute('aria-selected', isWait ? 'false' : 'true');
  $('tab-inspect-wait').setAttribute('aria-selected', isWait ? 'true' : 'false');
  $('tabpanel-inspect-overview').hidden = isWait;
  $('tabpanel-inspect-wait').hidden = !isWait;
  if (isWait && store.modal.kind === 'inspect' && store.modal.pid !== null) {
    loadInspectorWaitTab(store.modal.pid, store.modal.creationTime);
  }
}

export async function runManualAction(pid, action) {
  const actSeq = ++store.manualActionSeq;
  const expectedCt = store.modal.creationTime;
  const fb = $('inspect-feedback');
  const stillViewing = () => actSeq === store.manualActionSeq
    && store.modal.kind === 'inspect'
    && store.modal.pid === pid
    && store.modal.creationTime === expectedCt;
  store.inspectActionInFlight = true;
  applyInspectActionEnablement();
  try {
    const payload = { pid, action };
    if (expectedCt) payload.creation_time_str = expectedCt;
    const res = await fetch('/api/process-action', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
    });
    const out = await res.json();
    const msg = formatManualActionMsg(out, tr());
    setToast(msg, out.ok ? 'ok' : 'err');
    if (out.manually_restrained) store.manualRestrainedPids.add(pid);
    else if (out.ok || out.code === 'not_restrained') store.manualRestrainedPids.delete(pid);
    if (stillViewing()) {
      fb.textContent = msg;
      fb.dataset.ok = out.ok ? 'true' : 'false';
      fb.hidden = false;
      if (out.code === 'identity_mismatch') {
        store.inspectTargetAlive = false;
        store.inspectTargetHasPath = false;
        setEndConfirmState(false);
      }
      syncInspectActionButtons(pid, store.manualRestrainedPids.has(pid));
    }
    await onRefreshState(true);
    if (out.ok && (action === 'terminate' || action === 'terminate_tree')) {
      if (stillViewing()) {
        store.inspectTargetAlive = false;
        setEndConfirmState(false);
        closeDialogSmooth($('inspect-dialog'));
      }
      return;
    }
    if (stillViewing() && store.inspectTargetAlive) {
      await refreshInspectorDetails(pid);
    }
  } catch (err) {
    setToast(`${err}`, 'err');
    if (stillViewing()) {
      fb.textContent = `${err}`;
      fb.dataset.ok = 'false';
      fb.hidden = false;
    }
  } finally {
    if (stillViewing()) {
      store.inspectActionInFlight = false;
      applyInspectActionEnablement();
    }
  }
}

export async function refreshInspectorDetails(pid) {
  const seq = ++store.inspectSeq;
  const anchoredCt = store.modal.creationTime;
  try {
    const res = await fetch(`/api/inspect?pid=${encodeURIComponent(pid)}`);
    const data = await res.json();
    if (seq !== store.inspectSeq || store.modal.kind !== 'inspect' || store.modal.pid !== pid) return;
    const curD = tr();
    const p = data.process;
    const liveCt = data.creation_time_str || (p ? exactCtOf(pid, p) : null);
    const identityRecycled = Boolean(anchoredCt && liveCt && liveCt !== anchoredCt);
    const aliveMatch = Boolean(p) && !identityRecycled && (store.inspectTargetAlive || !anchoredCt);
    const isRestrained = aliveMatch && Boolean(data.is_manually_restrained);
    if (aliveMatch) {
      if (isRestrained) store.manualRestrainedPids.add(pid);
      else store.manualRestrainedPids.delete(pid);
    }
    syncInspectActionButtons(pid, isRestrained);
    const grid = $('inspect-stats');
    grid.replaceChildren();
    if (aliveMatch && p) {
      if (!store.modal.creationTime && liveCt) store.modal.creationTime = liveCt;
      store.inspectTargetAlive = true;
      store.inspectTargetHasPath = Boolean(p.image_path);
      const ico = $('inspect-icon');
      const nextSrc = iconUrlFor(pid, liveCt || '0');
      if (ico.getAttribute('src') !== nextSrc) ico.src = nextSrc;
      const friendly = friendlyNameOf(p.name, data.file_description);
      $('inspect-title').textContent = friendly.toLowerCase() === p.name.toLowerCase()
        ? `${p.name} (PID ${pid})`
        : `${friendly} • ${p.name} (PID ${pid})`;
      $('inspect-path').textContent = p.image_path || curD.inspect_protected;
      $('inspect-spark-val').textContent = `${(p.cpu_percent || 0).toFixed(1)}%`;
      if (!store.inspectHistory.length) store.inspectHistory.push(p.cpu_percent || 0);
      drawInspectSparkline(store.inspectHistory);
      const stats = [
        [curD.metric_cpu, `${(p.cpu_percent || 0).toFixed(1)}%`],
        [curD.metric_memory, fmtMib(p.working_set_bytes || 0)],
        [curD.metric_gpu, `${(p.gpu_percent || 0).toFixed(1)}% (${fmtMib(Math.max(p.gpu_dedicated_bytes || 0, p.gpu_shared_bytes || 0))})`],
        [curD.stat_threads, `${p.thread_count || 0} (${(p.thread_states && p.thread_states.waiting_sync) || 0}S)`],
        [curD.stat_handles, String(p.handle_count || 0)],
        [curD.stat_pf, `${Math.round(p.page_fault_rate_per_sec || 0)}/s`],
      ];
      for (const [k, v] of stats) {
        const box = document.createElement('div');
        const lbl = document.createElement('div'); lbl.className = 'inspect-stat-lbl'; lbl.textContent = k;
        const val = document.createElement('div'); val.className = 'inspect-stat-val'; val.textContent = v;
        box.append(lbl, val);
        grid.appendChild(box);
      }
    } else {
      store.inspectTargetAlive = false;
      store.inspectTargetHasPath = false;
      setEndConfirmState(false);
      if (!p || identityRecycled) $('inspect-path').textContent = curD.inspect_exited;
    }
    applyInspectActionEnablement();
    const hList = $('inspect-handles');
    hList.replaceChildren();
    if (aliveMatch && data.handles && data.handles.by_type && data.handles.by_type.length) {
      const maxC = Math.max(1, ...data.handles.by_type.map((t) => t.count || 0));
      data.handles.by_type.slice(0, 10).forEach((t, idx) => {
        const row = document.createElement('div'); row.className = 'handle-row';
        const name = document.createElement('span'); name.textContent = t.type_name;
        const track = document.createElement('div'); track.className = 'handle-track';
        const fill = document.createElement('div'); fill.className = 'handle-fill';
        if (idx === 0) fill.dataset.top = 'true';
        fill.style.width = `${Math.min(100, Math.max(4, Math.round(((t.count || 0) / maxC) * 100)))}%`;
        track.appendChild(fill);
        const cnt = document.createElement('span'); cnt.className = 'txt-right'; cnt.textContent = String(t.count);
        row.append(name, track, cnt);
        hList.appendChild(row);
      });
    } else {
      const note = document.createElement('div');
      note.className = 'inspect-path';
      note.textContent = curD.inspect_no_handles;
      hList.appendChild(note);
    }
  } catch (err) {
    if (seq === store.inspectSeq) $('inspect-path').textContent = `${err}`;
  }
}

export async function openInspector(pid) {
  const d = tr();
  const welcomeDialog = $('welcome-dialog');
  const inspectDialog = $('inspect-dialog');
  const cmdDialog = $('cmd-dialog');
  if (welcomeDialog.open) welcomeDialog.close();
  if (cmdDialog && cmdDialog.open) cmdDialog.close();
  inspectDialog.removeAttribute('data-closing');
  inspectDialog.returnValue = '';
  store.manualActionSeq++;
  store.inspectActionInFlight = false;
  const liveProc = store.latestProcs.find((p) => p.identity.pid === pid);
  const anchoredCt = liveProc ? exactCtOf(pid, liveProc) : null;
  store.modal = { kind: 'inspect', step: 0, pid, creationTime: anchoredCt };
  store.inspectHistory = [];
  store.inspectTargetAlive = Boolean(liveProc);
  store.inspectTargetHasPath = Boolean(liveProc && liveProc.image_path);
  setEndConfirmState(false);
  applyInspectActionEnablement();
  const ico = $('inspect-icon');
  ico.src = iconUrlFor(pid, anchoredCt || '0');
  ico.hidden = false;
  if (liveProc) store.inspectHistory.push(liveProc.cpu_percent || 0);
  $('inspect-title').textContent = liveProc ? `${friendlyNameOf(liveProc.name, null)} (PID ${pid})` : `PID ${pid}`;
  $('inspect-path').textContent = d.inspect_loading;
  $('inspect-feedback').hidden = true;
  $('inspect-stats').replaceChildren();
  $('inspect-handles').replaceChildren();
  $('inspect-affinity-row').replaceChildren();
  $('inspect-chains').replaceChildren();
  $('inspect-threads').replaceChildren();
  setInspectTab('overview');
  $('inspect-spark-val').textContent = liveProc ? `${(liveProc.cpu_percent || 0).toFixed(1)}%` : '—';
  drawInspectSparkline(store.inspectHistory);
  syncInspectActionButtons(pid, store.manualRestrainedPids.has(pid));
  if (!inspectDialog.open) inspectDialog.showModal();
  await refreshInspectorDetails(pid);
}

export function bindInspectorAndWelcomeEvents() {
  const welcomeDialog = $('welcome-dialog');
  const inspectDialog = $('inspect-dialog');
  attachDialogHandlers(welcomeDialog);
  attachDialogHandlers(inspectDialog);

  $('btn-inspect-restrain').addEventListener('click', () => {
    const pid = Number($('btn-inspect-restrain').dataset.pid);
    const action = $('btn-inspect-restrain').dataset.action || 'restrain';
    setEndConfirmState(false);
    if (Number.isFinite(pid)) runManualAction(pid, action);
  });
  $('btn-inspect-trim').addEventListener('click', () => {
    const pid = Number($('btn-inspect-trim').dataset.pid);
    setEndConfirmState(false);
    if (Number.isFinite(pid)) runManualAction(pid, 'trim');
  });
  $('btn-inspect-folder').addEventListener('click', async () => {
    const pid = Number($('btn-inspect-folder').dataset.pid);
    if (!Number.isFinite(pid)) return;
    const actSeq = ++store.manualActionSeq;
    const stillViewing = () => actSeq === store.manualActionSeq && store.modal.kind === 'inspect' && store.modal.pid === pid;
    setEndConfirmState(false);
    store.inspectActionInFlight = true;
    applyInspectActionEnablement();
    try {
      const res = await fetch('/api/open-location', {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ pid }),
      });
      const out = await res.json();
      const d = tr();
      const msg = out.ok ? d.action_folder_ok : (out.code === 'no_path' ? d.action_folder_none : (out.error || 'Failed'));
      setToast(msg, out.ok ? 'ok' : 'err');
      if (stillViewing()) {
        const fb = $('inspect-feedback');
        fb.textContent = msg;
        fb.dataset.ok = out.ok ? 'true' : 'false';
        fb.hidden = false;
      }
    } catch (err) {
      setToast(`${err}`, 'err');
      if (stillViewing()) {
        const fb = $('inspect-feedback');
        fb.textContent = `${err}`;
        fb.dataset.ok = 'false';
        fb.hidden = false;
      }
    } finally {
      if (stillViewing()) {
        store.inspectActionInFlight = false;
        applyInspectActionEnablement();
      }
    }
  });
  $('btn-inspect-end').addEventListener('click', () => {
    setEndConfirmState(true);
    $('btn-inspect-cancel-end').focus();
  });
  $('btn-inspect-cancel-end').addEventListener('click', () => setEndConfirmState(false));
  $('btn-inspect-confirm-end').addEventListener('click', async () => {
    const pid = Number($('btn-inspect-confirm-end').dataset.pid);
    setEndConfirmState(false);
    if (Number.isFinite(pid)) await runManualAction(pid, 'terminate');
  });
  $('btn-inspect-confirm-tree').addEventListener('click', async () => {
    const pid = Number($('btn-inspect-confirm-tree').dataset.pid);
    setEndConfirmState(false);
    if (Number.isFinite(pid)) await runManualAction(pid, 'terminate_tree');
  });
  $('btn-inspect-dump').addEventListener('click', async () => {
    const pid = Number($('btn-inspect-dump').dataset.pid);
    setEndConfirmState(false);
    if (Number.isFinite(pid)) await runManualAction(pid, 'create_dump');
  });
  $('tab-inspect-overview').addEventListener('click', () => setInspectTab('overview'));
  $('tab-inspect-wait').addEventListener('click', () => setInspectTab('wait'));
  $('btn-open-welcome').addEventListener('click', openWelcome);
  $('btn-close-inspect').addEventListener('click', () => closeDialogSmooth(inspectDialog));

  $('btn-welcome-left').addEventListener('click', () => {
    if (store.modal.step === 0) finishWelcome();
    else { store.modal.step = 0; updateWelcomeStepUi(); }
  });
  $('btn-welcome-right').addEventListener('click', () => {
    if (store.modal.step === 0) { store.modal.step = 1; updateWelcomeStepUi(); }
    else finishWelcome();
  });
  welcomeDialog.addEventListener('close', () => {
    try { localStorage.setItem('taskgov.welcomed', '1'); } catch (_) {}
    if (store.modal.kind === 'welcome') store.modal = { kind: 'none', step: 0, pid: null, creationTime: null };
    syncUrl(true);
  });
  inspectDialog.addEventListener('close', () => {
    store.inspectSeq++;
    store.manualActionSeq++;
    store.inspectActionInFlight = false;
    setEndConfirmState(false);
    if (store.modal.kind === 'inspect') store.modal = { kind: 'none', step: 0, pid: null, creationTime: null };
  });
}
