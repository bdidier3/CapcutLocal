// Petites aides partagees par les pages outils (affichees dans le montage).
export const TK = (() => {
  try { if (parent && parent.__TK) return parent.__TK; } catch {}
  return new URLSearchParams(location.search).get('tk') || '';
})();

export const $ = (s) => document.querySelector(s);

export async function api(chemin, { methode = 'GET', corps, params = {} } = {}) {
  const q = new URLSearchParams({ ...params, tk: TK });
  const r = await fetch(chemin + '?' + q, {
    method: methode,
    headers: corps ? { 'Content-Type': 'application/json' } : {},
    body: corps ? JSON.stringify(corps) : undefined,
  });
  const t = await r.text();
  try { return JSON.parse(t); } catch { throw new Error(t || ('HTTP ' + r.status)); }
}
export const poster = (chemin, corps, params) => api(chemin, { methode: 'POST', corps, params });

export const duree = (s) => {
  s = Math.max(0, Math.round(s || 0));
  const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60, x = String(s % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${x}` : `${m}:${x}`;
};
export const taille = (b) => {
  if (!b) return '—';
  const u = ['o', 'Ko', 'Mo', 'Go']; let i = 0;
  while (b >= 1024 && i < 3) { b /= 1024; i++; }
  return (i >= 2 ? b.toFixed(1) : Math.round(b)) + ' ' + u[i];
};
export const echapper = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
export const ouvrir = (p) => poster('/api/open', null, { p });
export const reveler = (p) => poster('/api/reveal', null, { p });

// F5 recharge aussi depuis une page outil
addEventListener('keydown', (e) => {
  if (e.key === 'F5') { e.preventDefault(); location.reload(); }
});
