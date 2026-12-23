// Instant 0ms Power-User Command Palette (Ctrl+K) built on native <dialog closedby="any">.

import { VIEW_ORDER, filterCommandPaletteItems } from './domain.js';
import { $, attachDialogHandlers, closeDialogSmooth, store, tr } from './state.js';

let handlers = {
  setView: () => {},
  openInspector: () => {},
  toggleMode: () => {},
  restoreAll: () => {},
  togglePause: () => {},
  toggleTheme: () => {},
  toggleLang: () => {},
  openWelcome: () => {},
};

let currentItems = [];
let selectedIdx = 0;

export function configureCommandPalette(nextHandlers) {
  handlers = { ...handlers, ...nextHandlers };
}

function buildSources() {
  const d = tr();
  const views = VIEW_ORDER.map((v, i) => ({
    id: `view:${v}`,
    kind: 'view',
    view: v,
    title: d[`nav_${v}`] || v,
    sub: `${d.cmd_group_view} · #${i + 1}`,
    badge: String(i + 1),
    keywords: `${v} ${d[`nav_${v}`] || ''} ${i + 1}`,
  }));
  const commands = [
    { id: 'cmd:mode', kind: 'command', title: d.cmd_toggle_mode, sub: d.cmd_group_action, badge: 'Mode', keywords: 'protect observe enforce dry-run' },
    { id: 'cmd:restore', kind: 'command', title: d.cmd_restore_all, sub: d.cmd_group_action, badge: 'Reset', keywords: 'restore default priorities' },
    { id: 'cmd:pause', kind: 'command', title: d.cmd_toggle_pause, sub: d.cmd_group_action, badge: 'P', keywords: 'pause resume sampling freeze' },
    { id: 'cmd:theme', kind: 'command', title: d.cmd_toggle_theme, sub: d.cmd_group_action, badge: 'T', keywords: 'light dark theme color' },
    { id: 'cmd:lang', kind: 'command', title: d.cmd_toggle_lang, sub: d.cmd_group_action, badge: 'L', keywords: 'vietnamese english vi en language' },
    { id: 'cmd:welcome', kind: 'command', title: d.cmd_open_welcome, sub: d.cmd_group_action, badge: '?', keywords: 'welcome guide onboarding help' },
  ];
  return { views, commands };
}

function renderList() {
  const d = tr();
  const listEl = $('cmd-list');
  const countEl = $('cmd-count');
  const query = $('cmd-input').value || '';
  const { views, commands } = buildSources();
  currentItems = filterCommandPaletteItems(query, views, commands, store.latestProcs);
  if (selectedIdx >= currentItems.length) selectedIdx = Math.max(0, currentItems.length - 1);

  listEl.replaceChildren();
  countEl.textContent = String(currentItems.length);

  if (!currentItems.length) {
    const empty = document.createElement('li');
    empty.className = 'cmd-empty';
    empty.textContent = d.cmd_empty;
    listEl.appendChild(empty);
    return;
  }

  currentItems.forEach((item, idx) => {
    const li = document.createElement('li');
    li.className = 'cmd-item';
    li.setAttribute('role', 'option');
    li.setAttribute('aria-selected', idx === selectedIdx ? 'true' : 'false');
    li.dataset.idx = String(idx);

    const main = document.createElement('div');
    main.className = 'cmd-item-main';
    const title = document.createElement('div');
    title.className = 'cmd-item-title';
    title.textContent = item.title;
    const sub = document.createElement('div');
    sub.className = 'cmd-item-sub';
    sub.textContent = item.sub;
    main.append(title, sub);

    const badge = document.createElement('span');
    badge.className = 'cmd-item-badge';
    badge.textContent = item.kind === 'process' ? d.cmd_group_proc : item.badge;

    li.append(main, badge);
    li.addEventListener('pointermove', () => {
      if (selectedIdx !== idx) {
        selectedIdx = idx;
        updateSelectionAttr();
      }
    });
    li.addEventListener('click', () => executeItem(item));
    listEl.appendChild(li);
  });
}

function updateSelectionAttr() {
  const listEl = $('cmd-list');
  for (const child of listEl.children) {
    const isSel = Number(child.dataset.idx) === selectedIdx;
    child.setAttribute('aria-selected', isSel ? 'true' : 'false');
    if (isSel) child.scrollIntoView({ block: 'nearest' });
  }
}

function executeItem(item) {
  const dlg = $('cmd-dialog');
  if (dlg.open) {
    dlg.returnValue = '';
    dlg.close();
  }
  store.modal = { kind: 'none', step: 0, pid: null, creationTime: null };
  if (!item) return;
  if (item.kind === 'view') {
    handlers.setView(item.view, false, true);
  } else if (item.kind === 'process') {
    handlers.openInspector(item.pid);
  } else if (item.id === 'cmd:mode') {
    handlers.toggleMode();
  } else if (item.id === 'cmd:restore') {
    handlers.restoreAll();
  } else if (item.id === 'cmd:pause') {
    handlers.togglePause();
  } else if (item.id === 'cmd:theme') {
    handlers.toggleTheme();
  } else if (item.id === 'cmd:lang') {
    handlers.toggleLang();
  } else if (item.id === 'cmd:welcome') {
    handlers.openWelcome();
  }
}

export function openCommandPalette() {
  const dlg = $('cmd-dialog');
  const welcomeDialog = $('welcome-dialog');
  const inspectDialog = $('inspect-dialog');
  if (welcomeDialog.open) welcomeDialog.close();
  if (inspectDialog.open) inspectDialog.close();
  dlg.removeAttribute('data-closing');
  dlg.returnValue = '';
  store.modal = { kind: 'palette', step: 0, pid: null, creationTime: null };
  const input = $('cmd-input');
  input.placeholder = tr().cmd_placeholder;
  input.value = '';
  selectedIdx = 0;
  renderList();
  if (!dlg.open) dlg.showModal();
  input.focus();
}

export function bindCommandPaletteEvents() {
  const dlg = $('cmd-dialog');
  const input = $('cmd-input');
  attachDialogHandlers(dlg, true);

  input.addEventListener('input', () => {
    selectedIdx = 0;
    renderList();
  });
  input.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (currentItems.length) {
        selectedIdx = (selectedIdx + 1) % currentItems.length;
        updateSelectionAttr();
      }
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (currentItems.length) {
        selectedIdx = (selectedIdx - 1 + currentItems.length) % currentItems.length;
        updateSelectionAttr();
      }
    } else if (e.key === 'Home') {
      e.preventDefault();
      selectedIdx = 0;
      updateSelectionAttr();
    } else if (e.key === 'End') {
      e.preventDefault();
      selectedIdx = Math.max(0, currentItems.length - 1);
      updateSelectionAttr();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (currentItems[selectedIdx]) executeItem(currentItems[selectedIdx]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      closeDialogSmooth(dlg, true);
    }
  });
  dlg.addEventListener('close', () => {
    if (store.modal.kind === 'palette') {
      store.modal = { kind: 'none', step: 0, pid: null, creationTime: null };
    }
  });
}
