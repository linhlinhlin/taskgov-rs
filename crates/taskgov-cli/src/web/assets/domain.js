// Pure browser-independent domain logic for TaskGov Web Console (tested via `node --test`).

export const VALID_VIEWS = new Set([
  'processes', 'performance', 'analytics', 'wait_chains',
  'startup', 'services', 'activity', 'ports', 'diagnostics',
]);

export const VIEW_ORDER = [
  'processes', 'performance', 'analytics', 'wait_chains',
  'startup', 'services', 'activity', 'ports', 'diagnostics',
];

export const VALID_SORTS = new Set(['cpu', 'rss', 'io', 'pid', 'name']);

export const CURATED_NAMES = {
  'chrome.exe': 'Google Chrome', 'msedge.exe': 'Microsoft Edge', 'firefox.exe': 'Mozilla Firefox',
  'brave.exe': 'Brave Browser', 'opera.exe': 'Opera Browser', 'arc.exe': 'Arc Browser',
  'code.exe': 'Visual Studio Code', 'cursor.exe': 'Cursor', 'antigravity.exe': 'Antigravity',
  'devenv.exe': 'Visual Studio', 'idea64.exe': 'IntelliJ IDEA', 'explorer.exe': 'Windows Explorer',
  'wtm.exe': 'TaskGov', 'taskgov.exe': 'TaskGov', 'taskmgr.exe': 'Task Manager',
  'windowsterminal.exe': 'Windows Terminal', 'powershell.exe': 'Windows PowerShell',
  'pwsh.exe': 'PowerShell', 'cmd.exe': 'Command Prompt', 'notepad.exe': 'Notepad',
  'discord.exe': 'Discord', 'spotify.exe': 'Spotify', 'steam.exe': 'Steam',
  'steamwebhelper.exe': 'Steam', 'zalo.exe': 'Zalo', 'telegram.exe': 'Telegram',
  'slack.exe': 'Slack', 'ms-teams.exe': 'Microsoft Teams', 'teams.exe': 'Microsoft Teams',
  'obsidian.exe': 'Obsidian', 'figma.exe': 'Figma', 'blender.exe': 'Blender',
  'obs64.exe': 'OBS Studio', 'vlc.exe': 'VLC Media Player', 'onedrive.exe': 'Microsoft OneDrive',
  'node.exe': 'Node.js', 'python.exe': 'Python', 'pythonw.exe': 'Python',
  'cargo.exe': 'Cargo', 'rustc.exe': 'Rust Compiler', 'git.exe': 'Git',
  'docker desktop.exe': 'Docker Desktop', 'svchost.exe': 'Service Host',
  'dwm.exe': 'Desktop Window Manager', 'csrss.exe': 'Client Server Runtime',
  'lsass.exe': 'Local Security Authority', 'services.exe': 'Services & Controller App',
  'wininit.exe': 'Windows Start-Up App', 'winlogon.exe': 'Windows Logon App',
  'smss.exe': 'Windows Session Manager', 'system': 'NT Kernel & System',
  'system idle process': 'System Idle Process', 'registry': 'Windows Registry',
  'memory compression': 'Memory Compression', 'msmpeng.exe': 'Windows Defender',
  'securityhealthservice.exe': 'Windows Security Health', 'audiodg.exe': 'Windows Audio Graph',
  'fontdrvhost.exe': 'Font Driver Host', 'searchhost.exe': 'Windows Search',
  'searchindexer.exe': 'Windows Search Indexer', 'runtimebroker.exe': 'Runtime Broker',
  'startmenuexperiencehost.exe': 'Start Menu', 'shellexperiencehost.exe': 'Windows Shell Experience',
  'textinputhost.exe': 'Windows Input Experience', 'sihost.exe': 'Shell Infrastructure Host',
  'taskhostw.exe': 'Host Process for Windows Tasks', 'dllhost.exe': 'COM Surrogate',
  'conhost.exe': 'Console Window Host', 'openconsole.exe': 'OpenConsole',
  'ctfmon.exe': 'CTF Loader', 'spoolsv.exe': 'Print Spooler',
  'wmiprvse.exe': 'WMI Provider Host', 'tiworker.exe': 'Windows Modules Installer',
  'widgets.exe': 'Windows Widgets', 'widgetservice.exe': 'Windows Widgets Service',
  'phoneexperiencehost.exe': 'Phone Link', 'nvcontainer.exe': 'NVIDIA Container',
};

export const SYSTEM_EXES = new Set([
  'system', 'system idle process', 'registry', 'memory compression', 'smss.exe',
  'csrss.exe', 'wininit.exe', 'winlogon.exe', 'services.exe', 'lsass.exe', 'lsaiso.exe',
  'dwm.exe', 'svchost.exe', 'fontdrvhost.exe', 'audiodg.exe', 'msmpeng.exe',
  'spoolsv.exe', 'wmiprvse.exe', 'searchindexer.exe', 'tiworker.exe',
]);

export const APP_EXES = new Set([
  'chrome.exe', 'msedge.exe', 'firefox.exe', 'brave.exe', 'opera.exe', 'arc.exe',
  'code.exe', 'cursor.exe', 'antigravity.exe', 'devenv.exe', 'idea64.exe',
  'explorer.exe', 'wtm.exe', 'taskgov.exe', 'windowsterminal.exe', 'powershell.exe',
  'pwsh.exe', 'cmd.exe', 'notepad.exe', 'discord.exe', 'spotify.exe', 'steam.exe',
  'zalo.exe', 'telegram.exe', 'slack.exe', 'ms-teams.exe', 'teams.exe', 'obsidian.exe',
  'figma.exe', 'blender.exe', 'obs64.exe', 'vlc.exe', 'docker desktop.exe', 'taskmgr.exe',
]);

export const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });

export function friendlyNameOf(exeName, desc) {
  if (desc && desc.trim()) return desc.trim();
  const low = String(exeName || '').trim().toLowerCase();
  if (CURATED_NAMES[low]) return CURATED_NAMES[low];
  const stem = String(exeName || '').trim().replace(/\.exe$/i, '');
  return stem ? stem.charAt(0).toUpperCase() + stem.slice(1) : 'Process';
}

export function classifyProc(p) {
  const low = String(p.name || '').trim().toLowerCase();
  if ((p.identity && p.identity.pid <= 4) || p.session_id === 0 || SYSTEM_EXES.has(low)) return 'system';
  if (p.is_foreground || APP_EXES.has(low)) return 'apps';
  return 'background';
}

// Closed-form damped harmonic oscillator matching Rust `Spring1D` exactly.
export function createSpring(initial, opts) {
  const response = (opts && opts.response) || 0.24;
  const zeta = (opts && opts.dampingRatio) || 0.92;
  const posEps = (opts && opts.posEps) || 0.15;
  const velEps = (opts && opts.velEps) || 0.8;
  const w0 = (Math.PI * 2) / Math.max(response, 0.01);
  const init = Number.isFinite(initial) ? initial : 0;
  return {
    pos: init, vel: 0, target: init,
    snap(v) { const safe = Number.isFinite(v) ? v : 0; this.pos = safe; this.target = safe; this.vel = 0; },
    setTarget(v) { if (Number.isFinite(v)) this.target = v; },
    isSettled() { return Math.abs(this.pos - this.target) <= posEps && Math.abs(this.vel) <= velEps; },
    step(dt) {
      if (this.isSettled()) { this.pos = this.target; this.vel = 0; return false; }
      const t = Math.min(Math.max(dt, 0.001), 0.1);
      const y0 = this.pos - this.target;
      const v0 = this.vel;
      let y, v;
      if (Math.abs(zeta - 1) < 1e-5) {
        const e = Math.exp(-w0 * t), c2 = v0 + w0 * y0;
        y = e * (y0 + c2 * t); v = e * (v0 - w0 * c2 * t);
      } else if (zeta < 1) {
        const wd = w0 * Math.sqrt(1 - zeta * zeta), e = Math.exp(-zeta * w0 * t);
        const s = Math.sin(wd * t), c = Math.cos(wd * t), b = (v0 + zeta * w0 * y0) / wd;
        y = e * (y0 * c + b * s);
        v = e * (v0 * c - (zeta * w0 * v0 + w0 * w0 * y0) * s / wd);
      } else {
        const g = w0 * Math.sqrt(zeta * zeta - 1), r1 = -zeta * w0 + g, r2 = -zeta * w0 - g;
        const c1 = (v0 - r2 * y0) / (2 * g), c2 = y0 - c1;
        const e1 = Math.exp(r1 * t), e2 = Math.exp(r2 * t);
        y = c1 * e1 + c2 * e2; v = c1 * r1 * e1 + c2 * r2 * e2;
      }
      this.pos = this.target + y; this.vel = v;
      if (this.isSettled()) { this.pos = this.target; this.vel = 0; return false; }
      return true;
    },
  };
}

export function fmtMib(b) { return `${(b / 1048576).toFixed(1)} MiB`; }

export function fmtRate(bps) {
  if (bps >= 1048576) return `${(bps / 1048576).toFixed(1)} MiB/s`;
  if (bps >= 1024) return `${(bps / 1024).toFixed(1)} KiB/s`;
  return `${bps} B/s`;
}

export function fmtUptime(secs, lang) {
  const s = Math.max(0, Number(secs) || 0);
  const days = Math.floor(s / 86400);
  const hrs = Math.floor((s % 86400) / 3600);
  const mins = Math.floor((s % 3600) / 60);
  if (lang === 'vi') {
    if (days > 0) return `${days} ngày ${hrs}g ${mins}p`;
    if (hrs > 0) return `${hrs}g ${String(mins).padStart(2, '0')}p`;
    return `${mins} phút`;
  }
  if (days > 0) return `${days}d ${hrs}h ${mins}m`;
  if (hrs > 0) return `${hrs}h ${String(mins).padStart(2, '0')}m`;
  return `${mins}m`;
}

export function pctSorted(arr, p) {
  if (!arr.length) return 0;
  const i = Math.min(arr.length - 1, Math.round((arr.length - 1) * p));
  return arr[i];
}

export function metricOf(p, key) {
  switch (key) {
    case 'pid': return p.identity.pid;
    case 'name': return p.name || '';
    case 'cpu': return p.cpu_percent || 0;
    case 'rss': return p.working_set_bytes || 0;
    case 'io': return (p.io_read_bytes_per_sec || 0) + (p.io_write_bytes_per_sec || 0);
    default: return 0;
  }
}

export function buildProcessTreeRows(procs) {
  const byPid = new Map();
  for (const p of procs) byPid.set(p.identity.pid, p);
  const children = new Map();
  const roots = [];
  for (const p of procs) {
    const pid = p.identity.pid;
    const ppid = p.parent_pid;
    const parent = (pid !== 0 && ppid !== pid) ? byPid.get(ppid) : null;
    const valid = parent && (
      parent.identity.creation_time_100ns === 0 ||
      p.identity.creation_time_100ns === 0 ||
      parent.identity.creation_time_100ns <= p.identity.creation_time_100ns
    );
    if (valid) {
      if (!children.has(ppid)) children.set(ppid, []);
      children.get(ppid).push(p);
    } else {
      roots.push(p);
    }
  }
  const subtreeCpu = new Map();
  const visited = new Set();
  const calcSub = (p) => {
    const pid = p.identity.pid;
    if (visited.has(pid)) return p.cpu_percent || 0;
    visited.add(pid);
    let s = p.cpu_percent || 0;
    for (const c of (children.get(pid) || [])) s += calcSub(c);
    subtreeCpu.set(pid, s);
    return s;
  };
  for (const r of roots) calcSub(r);
  const sortedRoots = roots.toSorted((a, b) =>
    (subtreeCpu.get(b.identity.pid) || 0) - (subtreeCpu.get(a.identity.pid) || 0)
    || (b.working_set_bytes || 0) - (a.working_set_bytes || 0)
  );
  const out = [];
  const seen = new Set();
  const walk = (p, depth) => {
    const pid = p.identity.pid;
    if (seen.has(pid)) return;
    seen.add(pid);
    out.push({ isGroup: false, proc: p, indent: Math.min(depth, 5) });
    const ch = (children.get(pid) || []).toSorted((a, b) =>
      (subtreeCpu.get(b.identity.pid) || 0) - (subtreeCpu.get(a.identity.pid) || 0)
    );
    for (const c of ch) walk(c, depth + 1);
  };
  for (const r of sortedRoots) walk(r, 0);
  return out;
}

export function buildDisplayEntries(filtered, opts) {
  const { viewMode, sortKey, sortDir, expandedGroups, manualRestrainedPids } = opts;
  const factor = sortDir === 'ascending' ? 1 : -1;
  const isText = sortKey === 'name';
  const compareProcs = (a, b) => {
    const av = metricOf(a, sortKey), bv = metricOf(b, sortKey);
    const cmp = isText ? collator.compare(av, bv) : (av - bv);
    if (cmp !== 0) return factor * cmp;
    return ((b.working_set_bytes || 0) - (a.working_set_bytes || 0))
      || (a.identity.pid - b.identity.pid);
  };

  if (viewMode === 'flat') {
    return filtered.toSorted(compareProcs).map((p) => ({ isGroup: false, proc: p, indent: 0 }));
  }
  if (viewMode === 'tree') {
    return buildProcessTreeRows(filtered);
  }

  const buckets = new Map();
  for (const p of filtered) {
    const key = String(p.name || '').toLowerCase();
    if (!buckets.has(key)) buckets.set(key, []);
    buckets.get(key).push(p);
  }
  const groups = [];
  for (const [key, rawList] of buckets.entries()) {
    const list = rawList.toSorted(compareProcs);
    const rep = list[0];
    let cpu = 0, rss = 0, io = 0, fg = false, high = false, res = false;
    for (const p of list) {
      cpu += p.cpu_percent || 0;
      rss += p.working_set_bytes || 0;
      io += (p.io_read_bytes_per_sec || 0) + (p.io_write_bytes_per_sec || 0);
      if (p.is_foreground) fg = true;
      if ((p.cpu_percent || 0) >= 25 || (p.lavd && p.lavd.class === 'batch_hog')) high = true;
      if (manualRestrainedPids.has(p.identity.pid)) res = true;
    }
    if (cpu >= 25) high = true;
    groups.push({
      key, list, rep, cpu, rss, io, fg, high, res,
      friendly: friendlyNameOf(rep.name, null),
    });
  }
  const sortedGroups = groups.toSorted((a, b) => {
    let cmp = 0;
    if (sortKey === 'name') cmp = collator.compare(a.friendly, b.friendly);
    else if (sortKey === 'pid') cmp = a.rep.identity.pid - b.rep.identity.pid;
    else if (sortKey === 'rss') cmp = a.rss - b.rss;
    else if (sortKey === 'io') cmp = a.io - b.io;
    else cmp = a.cpu - b.cpu;
    if (cmp !== 0) return factor * cmp;
    return (b.rss - a.rss) || a.key.localeCompare(b.key) || (a.rep.identity.pid - b.rep.identity.pid);
  });
  const out = [];
  for (const g of sortedGroups) {
    if (g.list.length === 1) {
      out.push({ isGroup: false, proc: g.list[0], indent: 0, inGroupedView: true });
    } else {
      const expanded = expandedGroups.has(g.key);
      out.push({ isGroup: true, group: g, expanded, indent: 0 });
      if (expanded) {
        for (const child of g.list) out.push({ isGroup: false, proc: child, indent: 1 });
      }
    }
  }
  return out;
}

export function parseBigMask(hexVal, numVal, fallback) {
  try {
    if (typeof hexVal === 'string' && hexVal.trim()) return BigInt(hexVal.trim());
    if (numVal !== null && numVal !== undefined) return BigInt(numVal);
  } catch (_) {}
  return fallback;
}

export function fuzzyScore(haystack, query) {
  const q = String(query || '').trim().toLowerCase();
  if (!q) return 1;
  const h = String(haystack || '').toLowerCase();
  if (h.startsWith(q)) return 4;
  if (h.includes(q)) return 3;
  // Lightweight ordered subsequence match for power-user navigation.
  let qi = 0;
  for (let i = 0; i < h.length && qi < q.length; i++) {
    if (h[i] === q[qi]) qi++;
  }
  return qi === q.length ? 1 : 0;
}

export function filterCommandPaletteItems(query, views, commands, processes) {
  const q = String(query || '').trim().toLowerCase();
  const scoredViews = [];
  for (const v of views) {
    const sc = Math.max(fuzzyScore(v.title, q), fuzzyScore(`${v.title} ${v.keywords || ''}`, q));
    if (sc > 0) scoredViews.push({ sc, item: v });
  }
  const orderedViews = q ? scoredViews.toSorted((a, b) => b.sc - a.sc) : scoredViews;

  const scoredCmds = [];
  for (const c of commands) {
    const sc = Math.max(fuzzyScore(c.title, q), fuzzyScore(`${c.title} ${c.keywords || ''}`, q));
    if (sc > 0) scoredCmds.push({ sc, item: c });
  }
  const orderedCmds = q ? scoredCmds.toSorted((a, b) => b.sc - a.sc) : scoredCmds;

  const matchedProcs = [];
  for (const p of processes || []) {
    const pid = p.identity ? p.identity.pid : 0;
    if (!pid) continue;
    const friendly = friendlyNameOf(p.name, null);
    const nameStr = String(p.name || '');
    const sc = Math.max(
      fuzzyScore(nameStr, q),
      fuzzyScore(friendly, q),
      fuzzyScore(`${friendly} ${nameStr} pid ${pid}`, q),
    );
    if (sc === 0) continue;
    matchedProcs.push({
      sc,
      cpu: p.cpu_percent || 0,
      rss: p.working_set_bytes || 0,
      item: {
        id: `proc:${pid}`,
        kind: 'process',
        pid,
        title: friendly.toLowerCase() === nameStr.toLowerCase()
          ? (nameStr || `PID ${pid}`)
          : `${friendly} (${nameStr})`,
        sub: `PID ${pid} · ${(p.cpu_percent || 0).toFixed(1)}% CPU · ${fmtMib(p.working_set_bytes || 0)}`,
        badge: 'Inspect',
      },
    });
  }
  const orderedProcs = matchedProcs.toSorted((a, b) => (b.sc - a.sc) || (b.cpu - a.cpu) || (b.rss - a.rss));

  const maxProcs = q ? 12 : 6;
  return [
    ...orderedViews.map((x) => x.item),
    ...orderedCmds.map((x) => x.item),
    ...orderedProcs.slice(0, maxProcs).map((x) => x.item),
  ];
}
