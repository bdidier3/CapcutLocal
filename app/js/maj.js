// Bouton « Mettre a jour » (comme TicketTwirling) : l'application de bureau
// cherche la derniere version publiee sur GitHub ; tout le travail (questions,
// telechargement, redemarrage) se fait cote Rust (desktop/src/maj.rs).
// Ici, on affiche seulement l'etat du bouton.
const TK = encodeURIComponent(window.__TK || '');

export function initMaj() {
  const b = document.getElementById('btnMaj');
  const t = document.getElementById('majTexte');
  if (!b) return;
  let minuterie = 0;

  async function lire() {
    clearTimeout(minuterie);
    let e = null;
    try {
      const r = await fetch('/api/maj/etat?tk=' + TK);
      if (r.ok) e = await r.json();
    } catch {}
    if (!e) return; // pas l'application de bureau : pas de bouton
    b.classList.remove('hidden');
    t.textContent = e.texte;
    b.disabled = !!e.occupe;
    b.classList.toggle('dispo', !!e.dispo);
    b.title = e.aide + ' — version ' + e.version;
    // vite pendant le travail, sinon de temps en temps (verification au demarrage)
    minuterie = setTimeout(lire, e.occupe ? 400 : 15000);
  }

  b.addEventListener('click', async () => {
    b.disabled = true;
    try { await fetch('/api/maj/lancer?tk=' + TK, { method: 'POST' }); } catch {}
    lire();
  });
  lire();
  setTimeout(lire, 5000); // apres la verification discrete du demarrage
}
