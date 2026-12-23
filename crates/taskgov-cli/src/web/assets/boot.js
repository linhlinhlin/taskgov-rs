(() => {
  'use strict';
  try {
    const m = document.querySelector('meta[name="color-scheme"]');
    const q = new URLSearchParams(location.search).get('theme');
    const saved = (q === 'light' || q === 'dark') ? q : localStorage.getItem('color-scheme');
    if (m) m.content = (saved === 'light' || saved === 'dark') ? saved : 'light dark';
  } catch (_) {}
})();
