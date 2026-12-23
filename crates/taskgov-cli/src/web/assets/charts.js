// Interactive SVG charts, Conformal Latency budget ruler, per-core grid, and sparklines.

import { $, chartDataMap, svgEl, tr } from './state.js';

export function drawLineChart(svg, hoverId, values, maxVal, threshold, fmtHover) {
  svg.replaceChildren();
  const vb = svg.getAttribute('viewBox').split(' ').map(Number);
  const W = vb[2] || 420;
  const H = vb[3] || 114;
  const padX = 8, padY = 10;
  const plotW = W - padX * 2;
  const plotH = H - padY * 2;
  const denom = Math.max(maxVal, 1e-6);

  svg.appendChild(svgEl('line', {
    x1: padX, y1: padY + plotH, x2: padX + plotW, y2: padY + plotH,
    stroke: 'var(--hair)', 'stroke-width': 1,
  }));

  if (typeof threshold === 'number') {
    const ty = padY + plotH - Math.min(1, Math.max(0, threshold / denom)) * plotH;
    svg.appendChild(svgEl('line', {
      x1: padX, y1: ty.toFixed(1), x2: padX + plotW, y2: ty.toFixed(1),
      stroke: 'var(--hair-strong)', 'stroke-width': 1, 'stroke-dasharray': '4 4',
    }));
  }

  if (!values || !values.length) {
    chartDataMap.delete(svg.id);
    const hEl = $(hoverId);
    if (hEl) hEl.hidden = true;
    return;
  }

  const maxPts = 32;
  let sampled = values;
  if (values.length > maxPts) {
    sampled = [];
    for (let b = 0; b < maxPts; b++) {
      const s = Math.floor((b * values.length) / maxPts);
      const e = Math.max(s + 1, Math.min(values.length, Math.floor(((b + 1) * values.length) / maxPts)));
      let pk = 0;
      for (let i = s; i < e; i++) if (values[i] > pk) pk = values[i];
      sampled.push(pk);
    }
  }

  const pts = sampled.map((v, i) => {
    const fx = sampled.length === 1 ? 1 : i / (sampled.length - 1);
    const fy = Math.min(1, Math.max(0, v / denom));
    return [padX + fx * plotW, padY + plotH - fy * plotH, v];
  });

  const lastVal = sampled[sampled.length - 1] || 0;
  const isAlert = typeof threshold === 'number' && lastVal >= threshold;

  if (pts.length >= 2) {
    const polyPts = pts.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(' ');
    const baseY = (padY + plotH).toFixed(1);
    svg.appendChild(svgEl('polygon', {
      points: `${pts[0][0].toFixed(1)},${baseY} ${polyPts} ${pts[pts.length - 1][0].toFixed(1)},${baseY}`,
      fill: isAlert ? 'var(--signal)' : 'var(--ink-2)',
      'fill-opacity': '0.06',
    }));
    svg.appendChild(svgEl('polyline', {
      points: polyPts,
      fill: 'none',
      stroke: isAlert ? 'var(--signal)' : 'var(--ink)',
      'stroke-width': 1.8,
      'stroke-linejoin': 'round',
      'stroke-linecap': 'round',
    }));
  }

  const step = pts.length > 16 ? 2 : 1;
  pts.forEach(([x, y, v], idx) => {
    const isLast = idx === pts.length - 1;
    if (idx % step !== 0 && !isLast) return;
    const hot = typeof threshold === 'number' && v >= threshold;
    const sz = isLast ? 6 : 4;
    svg.appendChild(svgEl('rect', {
      x: (x - sz / 2).toFixed(1), y: (y - sz / 2).toFixed(1),
      width: sz, height: sz, fill: hot ? 'var(--signal)' : 'var(--ink)',
    }));
  });

  const guide = svgEl('line', {
    x1: 0, y1: padY, x2: 0, y2: padY + plotH,
    stroke: 'var(--focus)', 'stroke-width': 1, 'stroke-dasharray': '2 2', visibility: 'hidden',
  });
  const marker = svgEl('rect', {
    x: 0, y: 0, width: 7, height: 7, fill: 'var(--focus)', visibility: 'hidden',
  });
  svg.append(guide, marker);
  const prev = chartDataMap.get(svg.id);
  const hoverRatio = prev ? prev.hoverRatio : null;
  const meta = { pts, W, guide, marker, hoverEl: $(hoverId), fmtHover, hoverRatio };
  chartDataMap.set(svg.id, meta);
  if (hoverRatio !== null) applyChartHover(meta, hoverRatio);
}

export function applyChartHover(meta, ratio) {
  if (!meta || !meta.pts.length) return;
  const vx = ratio * meta.W;
  let bestIdx = 0, bestDist = Infinity;
  for (let i = 0; i < meta.pts.length; i++) {
    const dist = Math.abs(meta.pts[i][0] - vx);
    if (dist < bestDist) { bestDist = dist; bestIdx = i; }
  }
  const [px, py, val] = meta.pts[bestIdx];
  meta.guide.setAttribute('x1', px.toFixed(1));
  meta.guide.setAttribute('x2', px.toFixed(1));
  meta.guide.setAttribute('visibility', 'visible');
  meta.marker.setAttribute('x', (px - 3.5).toFixed(1));
  meta.marker.setAttribute('y', (py - 3.5).toFixed(1));
  meta.marker.setAttribute('visibility', 'visible');
  meta.hoverEl.textContent = meta.fmtHover(val);
  meta.hoverEl.hidden = false;
}

export function bindChartHovers() {
  for (const id of ['chart-cpu', 'chart-mem', 'chart-gpu', 'chart-disk', 'chart-net']) {
    const svg = $(id);
    if (!svg) continue;
    svg.addEventListener('pointermove', (e) => {
      const meta = chartDataMap.get(id);
      if (!meta || !meta.pts.length) return;
      const r = svg.getBoundingClientRect();
      if (r.width <= 0) return;
      meta.hoverRatio = Math.min(1, Math.max(0, (e.clientX - r.left) / r.width));
      applyChartHover(meta, meta.hoverRatio);
    });
    svg.addEventListener('pointerleave', () => {
      const meta = chartDataMap.get(id);
      if (!meta) return;
      meta.hoverRatio = null;
      meta.guide.setAttribute('visibility', 'hidden');
      meta.marker.setAttribute('visibility', 'hidden');
      meta.hoverEl.hidden = true;
    });
  }
}

export function drawBudgetRuler(svg, qHat, budget) {
  svg.replaceChildren();
  const W = 600;
  const scaleMax = Math.max(budget * 2, 2);
  const fillW = Math.min(1, Math.max(0, qHat / scaleMax)) * W;
  const budgetX = Math.min(1, Math.max(0, budget / scaleMax)) * W;
  const over = qHat > budget;
  svg.appendChild(svgEl('rect', { x: 0, y: 7, width: W, height: 8, rx: 4, fill: 'var(--hair)' }));
  if (fillW > 0) {
    svg.appendChild(svgEl('rect', {
      x: 0, y: 7, width: Math.max(6, fillW).toFixed(1), height: 8, rx: 4,
      fill: over ? 'var(--signal)' : 'var(--ink)',
    }));
  }
  svg.appendChild(svgEl('line', {
    x1: budgetX.toFixed(1), y1: 2, x2: budgetX.toFixed(1), y2: 20,
    stroke: 'var(--ink-muted)', 'stroke-width': 1.5,
  }));
}

export function drawInspectSparkline(values) {
  const svg = $('inspect-spark');
  svg.replaceChildren();
  if (!values || !values.length) return;
  const W = 420, H = 54, padX = 6, padY = 6;
  const plotW = W - padX * 2, plotH = H - padY * 2;
  const maxV = Math.min(100, Math.max(15, ...values));
  const lastV = values[values.length - 1] || 0;
  const hot = lastV >= 25;
  const stroke = hot ? 'var(--signal)' : 'var(--focus)';
  const pts = values.map((v, i) => {
    const fx = values.length === 1 ? 1 : i / (values.length - 1);
    const fy = Math.min(1, Math.max(0, v / maxV));
    return [padX + fx * plotW, padY + plotH - fy * plotH];
  });
  if (pts.length >= 2) {
    const poly = pts.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(' ');
    const base = (padY + plotH).toFixed(1);
    svg.appendChild(svgEl('polygon', {
      points: `${pts[0][0].toFixed(1)},${base} ${poly} ${pts[pts.length - 1][0].toFixed(1)},${base}`,
      fill: stroke, 'fill-opacity': '0.12',
    }));
    svg.appendChild(svgEl('polyline', {
      points: poly, fill: 'none', stroke, 'stroke-width': 1.8, 'stroke-linecap': 'round', 'stroke-linejoin': 'round',
    }));
  }
  const [lx, ly] = pts[pts.length - 1];
  svg.appendChild(svgEl('circle', { cx: lx.toFixed(1), cy: ly.toFixed(1), r: 3, fill: stroke }));
}

export function renderPerCore(cores) {
  const card = $('card-per-core');
  const grid = $('per-core-grid');
  if (!cores || !cores.length) {
    card.hidden = true;
    return;
  }
  card.hidden = false;
  const peak = Math.max(0, ...cores);
  $('perf-core-meta').textContent = tr().perf_core_meta(Math.round(peak), cores.length);
  grid.replaceChildren();
  cores.slice(0, 32).forEach((val, idx) => {
    const pct = Math.min(100, Math.max(0, Number(val) || 0));
    const cell = document.createElement('div'); cell.className = 'core-bar-cell';
    const track = document.createElement('div'); track.className = 'core-track';
    const fill = document.createElement('div'); fill.className = 'core-fill';
    fill.dataset.hot = pct >= 85 ? 'true' : 'false';
    fill.style.height = `${Math.max(4, Math.round(pct))}%`;
    track.appendChild(fill);
    const lbl = document.createElement('div'); lbl.className = 'core-lbl';
    const k = document.createElement('span'); k.textContent = `C${idx}`;
    const v = document.createElement('span'); v.textContent = `${Math.round(pct)}%`;
    lbl.append(k, v);
    cell.append(track, lbl);
    grid.appendChild(cell);
  });
}
