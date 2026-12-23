// Shared reactive AppStore, closed-form spring loop, theme/URL sync, and dialog helpers.

import { VALID_SORTS, VALID_VIEWS, createSpring } from './domain.js';
import { DICT, detectInitialLang } from './i18n.js';

export const SVG_NS = 'http://www.w3.org/2000/svg';
export const $ = (id) => document.getElementById(id);

export const schemeMeta = document.querySelector('meta[name="color-scheme"]');
export const reducedMotionQuery = window.matchMedia('(prefers-reduced-motion: reduce)');
export const systemDarkQuery = window.matchMedia('(prefers-color-scheme: dark)');

export const urlParams = new URLSearchParams(window.location.search);

export const store = {
  view: VALID_VIEWS.has(urlParams.get('view')) ? urlParams.get('view') : 'processes',
  viewMode: 'grouped',
  category: 'all',
  expandedGroups: new Set(),
  sortKey: VALID_SORTS.has(urlParams.get('sort')) ? urlParams.get('sort') : 'cpu',
  sortDir: urlParams.get('dir') === 'asc' ? 'ascending' : 'descending',
  lang: detectInitialLang(urlParams),
  showAllRows: false,
  paused: false,
  portsListeningOnly: true,
  waitSelectedPid: null,
  waitSelectedCt: null,
  servicesFilter: 'all',
  servicesCache: [],
  startupCache: [],
  inspectTab: 'overview',
  dryRun: true,
  activeRestraints: 0,
  enforcedRestraints: 0,
  manualRestrainedPids: new Set(),
  inspectHistory: [],
  modal: { kind: 'none', step: 0, pid: null, creationTime: null },
  lastData: null,
  latestProcs: [],
  creationTimeMap: new Map(),
  toast: '',
  toastTone: '',
  toastUntil: 0,
  inspectSeq: 0,
  manualActionSeq: 0,
  inspectActionInFlight: false,
  inspectTargetAlive: true,
  inspectTargetHasPath: false,
  tabHidden: document.visibilityState === 'hidden',
};

export const rowCache = new Map();
export const chartDataMap = new Map();

export const springs = {
  navX: createSpring(0, { response: 0.24, dampingRatio: 0.90 }),
  navY: createSpring(0, { response: 0.24, dampingRatio: 0.90 }),
  navW: createSpring(0, { response: 0.24, dampingRatio: 0.94 }),
  navH: createSpring(0, { response: 0.24, dampingRatio: 0.94 }),
  rulerQ: createSpring(0, { response: 0.32, dampingRatio: 1.0, posEps: 0.005, velEps: 0.02 }),
  rulerBudget: 2,
  cpuBar: createSpring(0, { response: 0.34, dampingRatio: 0.96, posEps: 0.004, velEps: 0.02 }),
  memBar: createSpring(0, { response: 0.34, dampingRatio: 0.96, posEps: 0.004, velEps: 0.02 }),
  gpuBar: createSpring(0, { response: 0.34, dampingRatio: 0.96, posEps: 0.004, velEps: 0.02 }),
  respBar: createSpring(0, { response: 0.34, dampingRatio: 0.96, posEps: 0.004, velEps: 0.02 }),
  nekoAngle: createSpring(-14, { response: 0.38, dampingRatio: 0.95, posEps: 0.15, velEps: 0.6 }),
  rafId: 0,
  lastTs: 0,
  navInitialized: false,
  onRulerPaint: null,
};

export function tr() { return DICT[store.lang] || DICT.en; }

export function svgEl(tag, attrs) {
  const el = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, String(v));
  return el;
}

export function exactCtOf(pid, procObj) {
  const exact = store.creationTimeMap.get(String(pid));
  if (exact) return exact;
  if (procObj && procObj.identity && procObj.identity.creation_time_100ns !== undefined) {
    return String(procObj.identity.creation_time_100ns);
  }
  return '0';
}

export function iconUrlFor(pid, ct) {
  return `/api/icon?pid=${encodeURIComponent(pid)}&ct=${encodeURIComponent(ct || '0')}`;
}

export function makeAppIconImg(pid, ct) {
  const img = document.createElement('img');
  img.className = 'app-ico';
  img.alt = '';
  img.loading = 'lazy';
  img.decoding = 'async';
  img.src = iconUrlFor(pid, ct);
  return img;
}

export function resolvedScheme() {
  const c = schemeMeta ? schemeMeta.content : 'light dark';
  if (c === 'light' || c === 'dark') return c;
  return systemDarkQuery.matches ? 'dark' : 'light';
}

export function renderThemeIcon(svg, isDark) {
  svg.replaceChildren();
  if (isDark) {
    svg.appendChild(svgEl('circle', { cx: 9, cy: 9, r: 3.3 }));
    for (const [x1, y1, x2, y2] of [
      [9, 2.2, 9, 4], [9, 14, 9, 15.8], [2.2, 9, 4, 9], [14, 9, 15.8, 9],
      [4.2, 4.2, 5.4, 5.4], [12.6, 12.6, 13.8, 13.8], [13.8, 4.2, 12.6, 5.4], [5.4, 12.6, 4.2, 13.8],
    ]) svg.appendChild(svgEl('line', { x1, y1, x2, y2 }));
  } else {
    svg.appendChild(svgEl('path', { d: 'M14.3 11.4A5.8 5.8 0 0 1 6.6 3.7a5.8 5.8 0 1 0 7.7 7.7Z' }));
  }
}

export function renderPauseIcon(svg, isPaused) {
  svg.replaceChildren();
  if (isPaused) {
    svg.appendChild(svgEl('polygon', { points: '6 4 14 9 6 14 6 4', fill: 'currentColor', stroke: 'none' }));
  } else {
    svg.appendChild(svgEl('line', { x1: 6.5, y1: 4.5, x2: 6.5, y2: 13.5 }));
    svg.appendChild(svgEl('line', { x1: 11.5, y1: 4.5, x2: 11.5, y2: 13.5 }));
  }
}

export function updateThemeUi() {
  const isDark = resolvedScheme() === 'dark';
  const d = tr();
  renderThemeIcon($('ico-theme'), isDark);
  renderThemeIcon($('ico-welcome-theme'), isDark);
  $('lbl-theme').textContent = isDark ? d.theme_light : d.theme_dark;
}

export function syncUrl(clearWelcome, explicitTheme) {
  const p = new URLSearchParams(window.location.search);
  const filterInput = $('proc-filter');
  if (clearWelcome) p.delete('welcome');
  if (store.view === 'processes') p.delete('view'); else p.set('view', store.view);
  if (store.sortKey === 'cpu' && store.sortDir === 'descending') { p.delete('sort'); p.delete('dir'); }
  else { p.set('sort', store.sortKey); p.set('dir', store.sortDir === 'ascending' ? 'asc' : 'desc'); }
  const q = filterInput ? filterInput.value.trim() : '';
  if (q) p.set('q', q); else p.delete('q');
  p.set('lang', store.lang);
  if (explicitTheme === 'light' || explicitTheme === 'dark') p.set('theme', explicitTheme);
  const qs = p.toString();
  const next = qs ? `${window.location.pathname}?${qs}` : window.location.pathname;
  try { history.replaceState(null, '', next); } catch (_) {}
}

export function toggleTheme() {
  const current = resolvedScheme();
  const target = current === 'dark' ? 'light' : 'dark';
  const sys = systemDarkQuery.matches ? 'dark' : 'light';
  try {
    if (target === sys) localStorage.removeItem('color-scheme');
    else localStorage.setItem('color-scheme', target);
  } catch (_) {}
  if (schemeMeta) schemeMeta.content = target === sys ? 'light dark' : target;
  updateThemeUi();
  syncUrl(false, target);
}

export function setToast(msg, tone = '') {
  store.toast = msg;
  store.toastTone = tone;
  store.toastUntil = Date.now() + 5000;
  const el = $('view-sub');
  el.textContent = msg;
  if (tone) el.dataset.tone = tone;
  else delete el.dataset.tone;
}

export function paintLivingTelemetry() {
  $('bar-cpu').style.transform = `scaleX(${Math.max(0, Math.min(1, springs.cpuBar.pos)).toFixed(4)})`;
  $('bar-mem').style.transform = `scaleX(${Math.max(0, Math.min(1, springs.memBar.pos)).toFixed(4)})`;
  $('bar-gpu').style.transform = `scaleX(${Math.max(0, Math.min(1, springs.gpuBar.pos)).toFixed(4)})`;
  $('bar-resp').style.transform = `scaleX(${Math.max(0, Math.min(1, springs.respBar.pos)).toFixed(4)})`;
  const deg = springs.nekoAngle.pos.toFixed(2);
  for (const node of document.querySelectorAll('.wiii-mark .neko-node')) {
    node.style.transform = `rotate(${deg}deg)`;
  }
}

export function paintNavIndicator() {
  const navIndicator = $('nav-indicator');
  navIndicator.style.transform = `translate3d(${springs.navX.pos.toFixed(2)}px, ${springs.navY.pos.toFixed(2)}px, 0)`;
  navIndicator.style.width = `${springs.navW.pos.toFixed(2)}px`;
  navIndicator.style.height = `${springs.navH.pos.toFixed(2)}px`;
}

function tickSprings(ts) {
  const dt = springs.lastTs ? (ts - springs.lastTs) / 1000 : 1 / 60;
  springs.lastTs = ts;
  const movingNav = springs.navX.step(dt) | springs.navY.step(dt) | springs.navW.step(dt) | springs.navH.step(dt);
  paintNavIndicator();
  const movingLive = springs.cpuBar.step(dt) | springs.memBar.step(dt) | springs.gpuBar.step(dt) | springs.respBar.step(dt) | springs.nekoAngle.step(dt);
  paintLivingTelemetry();
  const movingRuler = springs.rulerQ.step(dt);
  if ((movingRuler || store.view === 'diagnostics') && springs.onRulerPaint) {
    springs.onRulerPaint($('diag-ruler'), springs.rulerQ.pos, springs.rulerBudget);
  }
  if (movingNav || movingLive || movingRuler) {
    springs.rafId = requestAnimationFrame(tickSprings);
  } else {
    springs.rafId = 0;
    springs.lastTs = 0;
  }
}

export function ensureSpringLoop() {
  if (!springs.rafId) {
    springs.lastTs = 0;
    springs.rafId = requestAnimationFrame(tickSprings);
  }
}

export function moveNavIndicator(instant) {
  const navIndicator = $('nav-indicator');
  const active = document.querySelector(`.nav-item[data-view="${store.view}"]`);
  if (!active || !navIndicator) return;
  const x = active.offsetLeft;
  const y = active.offsetTop;
  const w = active.offsetWidth;
  const h = active.offsetHeight;
  if (instant || !springs.navInitialized || reducedMotionQuery.matches) {
    springs.navX.snap(x); springs.navY.snap(y); springs.navW.snap(w); springs.navH.snap(h);
    springs.navInitialized = true;
    navIndicator.dataset.ready = 'true';
    paintNavIndicator();
    return;
  }
  springs.navX.setTarget(x); springs.navY.setTarget(y);
  springs.navW.setTarget(w); springs.navH.setTarget(h);
  navIndicator.dataset.ready = 'true';
  ensureSpringLoop();
}

let cachedDisplayTransition;
function canTransitionDisplay() {
  if (cachedDisplayTransition !== undefined) return cachedDisplayTransition;
  if (!window.CSS?.supports?.('transition-behavior', 'allow-discrete') || !document.body) return false;
  const probe = document.createElement('div');
  probe.style.transition = 'display 1s allow-discrete';
  probe.style.display = 'block';
  document.body.appendChild(probe);
  getComputedStyle(probe).display;
  probe.style.display = 'none';
  cachedDisplayTransition = getComputedStyle(probe).display === 'block';
  probe.remove();
  return cachedDisplayTransition;
}

export async function closeDialogSmooth(dlg, instant = false) {
  if (!dlg.open) return;
  const nativeTopExit = window.CSS?.supports?.('overlay', 'auto') && canTransitionDisplay();
  if (!instant && !nativeTopExit && !reducedMotionQuery.matches) {
    dlg.setAttribute('data-closing', '');
    const anims = dlg.getAnimations({ subtree: true });
    if (anims.length) {
      await Promise.race([
        Promise.allSettled(anims.map((a) => a.finished)),
        new Promise((r) => setTimeout(r, 350)),
      ]);
    }
    if (!dlg.hasAttribute('data-closing')) return;
    dlg.removeAttribute('data-closing');
  }
  if (dlg.open) {
    dlg.returnValue = '';
    dlg.close();
  }
}

export function attachDialogHandlers(dlg, instant = false) {
  dlg.addEventListener('cancel', (ev) => {
    ev.preventDefault();
    closeDialogSmooth(dlg, instant);
  });
  if ('closedBy' in HTMLDialogElement.prototype) return;
  const isOutside = (e) => {
    const r = dlg.getBoundingClientRect();
    return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
  };
  let downOut = false;
  dlg.addEventListener('pointerdown', (e) => { downOut = isOutside(e); });
  dlg.addEventListener('pointerup', (e) => {
    if (downOut && isOutside(e)) closeDialogSmooth(dlg, instant);
    downOut = false;
  });
  dlg.addEventListener('pointercancel', () => { downOut = false; });
}
