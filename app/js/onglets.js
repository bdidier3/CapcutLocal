// Onglets a cote de « Projets » : Montage, Topaz, AUTO YTB, TikTok, VLC.
// Chaque outil est une page chargee a la premiere ouverture puis gardee en
// memoire (on retrouve son etat en revenant). Le montage reste intact dessous.

const PAGES = { topaz: 'outils/topaz.html', tiktok: 'outils/tiktok.html', vlc: 'outils/vlc.html' };
const NOMS = ['montage', 'topaz', 'ytb', 'tiktok', 'vlc'];

export function initOnglets({ home, pause }) {
  const vue = document.getElementById('vueOutil');
  const boutons = [...document.querySelectorAll('#onglets [data-onglet]')];
  const cadres = {};
  let actif = 'montage';
  let accueil = null;     // la page Projets etait-elle ouverte en quittant le montage ?

  function cadre(nom) {
    if (cadres[nom]) return cadres[nom];
    const c = document.createElement('div');
    c.style.cssText = 'position:absolute;inset:0';
    vue.appendChild(c);
    cadres[nom] = c;
    if (nom === 'ytb') demarrerYtb(c);
    else c.appendChild(iframe(PAGES[nom] + '?tk=' + encodeURIComponent(window.__TK || '')));
    return c;
  }

  function iframe(src) {
    const f = document.createElement('iframe');
    f.src = src;
    f.allow = 'clipboard-read; clipboard-write; autoplay; fullscreen';
    return f;
  }

  // AUTO YTB : son moteur Python demarre a la premiere ouverture
  async function demarrerYtb(c) {
    c.innerHTML = '<div class="chargement"><b>Demarrage d\'AUTO YTB...</b><span>Quelques secondes, la premiere fois.</span></div>';
    let r;
    try {
      const rep = await fetch('/api/ytb/demarrer?tk=' + encodeURIComponent(window.__TK || ''), { method: 'POST' });
      r = await rep.json();
    } catch (e) { r = { ok: false, error: e.message }; }
    if (!r.ok) {
      c.innerHTML = '';
      const d = document.createElement('div');
      d.className = 'chargement';
      d.innerHTML = '<b>AUTO YTB n\'a pas demarre</b><span></span><button class="btn">Reessayer</button>';
      d.querySelector('span').textContent = r.error || 'Erreur inconnue';
      d.querySelector('button').onclick = () => demarrerYtb(c);
      c.appendChild(d);
      return;
    }
    c.innerHTML = '';
    c.appendChild(iframe(r.url));
  }

  function ouvrir(nom) {
    if (!NOMS.includes(nom)) return;
    if (nom === actif) {
      if (nom !== 'montage') home.hide();
      return;
    }
    if (actif === 'montage') {
      accueil = home.visible ? !!home.forced : null;
      home.hide();
      try { pause(); } catch {}
    }
    actif = nom;
    for (const b of boutons) b.classList.toggle('on', b.dataset.onglet === nom);
    document.body.classList.toggle('en-outil', nom !== 'montage');
    if (nom === 'montage') {
      vue.classList.add('hidden');
      if (accueil !== null) home.show(accueil);
      accueil = null;
      return;
    }
    vue.classList.remove('hidden');
    const c = cadre(nom);
    for (const [n, x] of Object.entries(cadres)) x.style.display = n === nom ? '' : 'none';
    const f = c.querySelector('iframe');
    if (f) setTimeout(() => { try { f.contentWindow.focus(); } catch {} }, 50);
  }

  for (const b of boutons) b.onclick = () => ouvrir(b.dataset.onglet);
  window.ouvrirOnglet = ouvrir;
  Object.defineProperty(window, 'ongletActif', { get: () => actif });

  // lance par le widget du bureau : CutLocal.exe --onglet topaz
  const demande = new URLSearchParams(location.search).get('onglet');
  if (demande && demande !== 'montage') ouvrir(demande);
  return {
    ouvrir,
    get actif() { return actif; },
    // la page Projets doit s'ouvrir, mais un outil est affiche : on la montrera au retour
    retenirAccueil(force) { accueil = force; },
  };
}
