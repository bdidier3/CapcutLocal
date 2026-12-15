// CutLocal - application de bureau.
//
// Un seul executable : il demarre le serveur local (en Rust, sans Node) et
// ouvre l'interface dans une fenetre WebView2 — le moteur de Chrome deja
// present dans Windows. L'interface (WebCodecs + WebGL) est exactement la meme
// que dans le navigateur : encodage et decodage par la carte graphique.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dialogues;
mod dl;
mod icone;
mod localiser;
mod maj;
mod mux;
mod outils;
mod proxy;
mod serveur;
mod stockage;
mod tiktok;
mod topaz;
mod vlc;
mod vlcauto;
mod ytb;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::ControlFlow;
use tao::window::{Icon, WindowBuilder};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

/// %LOCALAPPDATA%\CutLocal
pub static DOSSIER_BASE: OnceLock<PathBuf> = OnceLock::new();

const PORT_PREFERE: u16 = 4677;

fn dossier_base() -> PathBuf {
    let local = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    local.join("CutLocal")
}

/// Ou ranger projets et cache. On reprend ceux de l'ancienne version (lancee
/// par CutLocal.bat) s'ils existent : les videos telechargees restent la ou
/// les projets les attendent.
fn dossier_donnees(base: &std::path::Path) -> PathBuf {
    if let Ok(d) = std::env::var("CUTLOCAL_DONNEES") {
        return PathBuf::from(d);
    }
    let ancien = base.join("app");
    if ancien.join("cache").is_dir() || ancien.join("projects").is_dir() {
        return ancien;
    }
    base.join("donnees")
}

/// ffmpeg et yt-dlp : ceux du lanceur (bin\) et ceux poses a cote de l'exe.
fn completer_path(base: &std::path::Path) {
    let mut dirs = vec![base.join("bin")];
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        dirs.push(d.join("bin"));
        dirs.push(d);
    }
    let actuel = std::env::var_os("PATH").unwrap_or_default();
    let mut tous: Vec<PathBuf> = dirs.into_iter().filter(|d| d.is_dir()).collect();
    tous.extend(std::env::split_paths(&actuel));
    if let Ok(p) = std::env::join_paths(tous) {
        // SAFETY : appele au demarrage, avant tout autre fil d'execution
        unsafe { std::env::set_var("PATH", p) };
    }
}

fn ecouter() -> (tiny_http::Server, u16) {
    let voulu = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT_PREFERE);
    for port in std::iter::once(voulu).chain(PORT_PREFERE + 1..PORT_PREFERE + 20) {
        if let Ok(s) = tiny_http::Server::http(("127.0.0.1", port)) {
            return (s, port);
        }
    }
    let s = tiny_http::Server::http("127.0.0.1:0").expect("impossible d'ouvrir un port local");
    let port = s.server_addr().to_ip().map(|a| a.port()).unwrap_or(0);
    (s, port)
}

/// CutLocal tourne-t-il deja ? Si oui, on lui demande de se montrer.
///
/// Une seconde instance ecouterait sur un autre port, donc une autre
/// « origine » pour le moteur web : elle ne verrait pas les projets.
fn reveiller_instance(port: u16, onglet: Option<&str>) -> bool {
    use std::io::{Read, Write};
    let adr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&adr, Duration::from_millis(400)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let req = format!("GET /api/montrer?onglet={} HTTP/1.0\r\n\r\n", onglet.unwrap_or(""));
    if s.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    r.contains("cutlocal-montre")
}

/// Pour que le serveur puisse ramener la fenetre au premier plan.
/// L'evenement porte l'onglet a ouvrir (« --onglet topaz » du widget).
pub static REVEIL: OnceLock<std::sync::Mutex<tao::event_loop::EventLoopProxy<Option<String>>>> = OnceLock::new();

/// Evenement interne : fermer proprement (apres une mise a jour).
pub const QUITTER: &str = "__quitter__";

pub const ONGLETS: &[&str] = &["montage", "topaz", "ytb", "tiktok", "vlc"];

/// « --onglet topaz » ou « --onglet=topaz »
fn onglet_demande() -> Option<String> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mut v = None;
    for (i, x) in a.iter().enumerate() {
        if let Some(o) = x.strip_prefix("--onglet=") {
            v = Some(o.to_string());
        } else if x == "--onglet" {
            v = a.get(i + 1).cloned();
        }
    }
    v.map(|o| o.to_lowercase()).filter(|o| ONGLETS.contains(&o.as_str()))
}

/// Fichiers deposes dans la fenetre : la page les envoie avec
/// chrome.webview.postMessageWithAdditionalObjects("cutlocal-chemins:<id>", [fichier]) ;
/// WebView2 nous donne alors leur vrai chemin, que la page relit sur /api/chemins.
#[cfg(windows)]
fn ecouter_chemins(vue: &wry::WebView) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2File, ICoreWebView2WebMessageReceivedEventArgs2};
    use webview2_com::{WebMessageReceivedEventHandler, take_pwstr};
    use windows_core::{Interface, PWSTR};
    use wry::WebViewExtWindows;
    let gestion = WebMessageReceivedEventHandler::create(Box::new(|_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut m = PWSTR::null();
        if unsafe { args.TryGetWebMessageAsString(&mut m) }.is_err() {
            return Ok(());
        }
        let m = take_pwstr(m);
        let Some(id) = m.strip_prefix("cutlocal-chemins:") else { return Ok(()) };
        let mut chemins = Vec::new();
        if let Ok(a2) = args.cast::<ICoreWebView2WebMessageReceivedEventArgs2>()
            && let Ok(objets) = unsafe { a2.AdditionalObjects() }
        {
            let mut n = 0u32;
            let _ = unsafe { objets.Count(&mut n) };
            for i in 0..n {
                if let Ok(f) = unsafe { objets.GetValueAtIndex(i) }.and_then(|u| u.cast::<ICoreWebView2File>()) {
                    let mut p = PWSTR::null();
                    if unsafe { f.Path(&mut p) }.is_ok() {
                        chemins.push(take_pwstr(p));
                    }
                }
            }
        }
        serveur::deposer(id, chemins);
        Ok(())
    }));
    let mut jeton = 0i64;
    if let Err(e) = unsafe { vue.webview().add_WebMessageReceived(&gestion, &mut jeton) } {
        outils::journal(&format!("depot de fichiers indisponible : {e}"));
    }
}

fn erreur_fatale(msg: &str) -> ! {
    outils::journal(msg);
    rfd::MessageDialog::new()
        .set_title("CutLocal")
        .set_description(msg)
        .set_level(rfd::MessageLevel::Error)
        .show();
    std::process::exit(1);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // verification d'une mise a jour telechargee (maj.rs)
    if args.iter().any(|a| a == "--version") {
        println!("{}", maj::VERSION);
        return;
    }
    let apres_maj = args.iter().any(|a| a == "--apres-maj");

    let base = dossier_base();
    let _ = std::fs::create_dir_all(&base);
    let _ = DOSSIER_BASE.set(base.clone());
    completer_path(&base);

    let donnees = dossier_donnees(&base);
    let cache = donnees.join("cache");
    let projets = donnees.join("projects");
    let _ = std::fs::create_dir_all(&cache);
    let _ = std::fs::create_dir_all(&projets);

    let jeton = std::env::var("CUTLOCAL_TOKEN").unwrap_or_else(|_| outils::jeton());
    let app_disque = std::env::var("CUTLOCAL_APP").ok().map(PathBuf::from);
    let etat = Arc::new(serveur::Etat::new(jeton.clone(), cache.clone(), projets, app_disque));

    // menage et preparatifs, sans retarder l'ouverture de la fenetre
    {
        let cache = cache.clone();
        std::thread::spawn(move || {
            proxy::balayer(&cache);
            localiser::charger(&cache);
            dl::detecter(false);
            vlcauto::lancer();
            loop {
                stockage::borner(&cache);
                std::thread::sleep(std::time::Duration::from_secs(300));
            }
        });
    }

    let sans_fenetre = std::env::var("CUTLOCAL_SANS_FENETRE").is_ok();
    let voulu = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT_PREFERE);
    let onglet = onglet_demande();
    if apres_maj {
        // l'ancienne version se ferme (elle enregistre le projet) : on l'attend
        let adr = std::net::SocketAddr::from(([127, 0, 0, 1], voulu));
        let debut = Instant::now();
        while debut.elapsed() < Duration::from_secs(20)
            && std::net::TcpStream::connect_timeout(&adr, Duration::from_millis(300)).is_ok()
        {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    if !sans_fenetre && reveiller_instance(voulu, onglet.as_deref()) {
        return;
    }
    std::thread::spawn(maj::nettoyer);
    if apres_maj {
        maj::annoncer();
    } else if !sans_fenetre {
        maj::verifier_au_demarrage();
    }
    let event_loop = tao::event_loop::EventLoopBuilder::<Option<String>>::with_user_event().build();
    let _ = REVEIL.set(std::sync::Mutex::new(event_loop.create_proxy()));

    let (serveur, port) = ecouter();
    {
        let etat = etat.clone();
        std::thread::spawn(move || {
            for req in serveur.incoming_requests() {
                let etat = etat.clone();
                std::thread::spawn(move || serveur::traiter(&etat, req));
            }
        });
    }
    let mut url = format!("http://127.0.0.1:{port}/?tk={jeton}");
    if let Some(o) = &onglet {
        url.push_str(&format!("&onglet={o}"));
    }

    // mode sans fenetre : pour tester l'interface dans un navigateur
    if sans_fenetre {
        println!("CutLocal : {url}");
        loop {
            std::thread::park();
        }
    }

    let icone = Icon::from_rgba(icone::dessiner(64), 64, 64).ok();
    let fenetre = WindowBuilder::new()
        .with_title("CutLocal")
        .with_window_icon(icone)
        .with_inner_size(tao::dpi::LogicalSize::new(1440.0, 900.0))
        .with_min_inner_size(tao::dpi::LogicalSize::new(800.0, 560.0))
        .with_maximized(true)
        .build(&event_loop)
        .unwrap_or_else(|e| erreur_fatale(&format!("Impossible de creer la fenetre : {e}")));

    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        dialogues::FENETRE.store(fenetre.hwnd(), std::sync::atomic::Ordering::Relaxed);
    }

    let mut contexte = WebContext::new(Some(base.join("webview")));
    let origine = format!("http://127.0.0.1:{port}/");
    let constructeur = WebViewBuilder::new_with_web_context(&mut contexte)
        .with_url(&url)
        .with_autoplay(true)
        .with_clipboard(true)
        .with_focused(true)
        // F5 / Ctrl+R rechargent la page (les autres raccourcis du navigateur
        // sont coupes : l'application a les siens)
        .with_initialization_script(
            "addEventListener('keydown', (e) => { if (e.key === 'F5' || (e.ctrlKey && (e.key === 'r' || e.key === 'R'))) { e.preventDefault(); location.reload(); } }, true);",
        )
        .with_devtools(cfg!(debug_assertions) || std::env::var("CUTLOCAL_DEVTOOLS").is_ok())
        // un lien externe s'ouvre dans le navigateur, pas dans l'application
        .with_new_window_req_handler(move |u, _| {
            if !u.starts_with(&origine) {
                outils::ouvrir_cible(&u);
            }
            NewWindowResponse::Deny
        });
    #[cfg(windows)]
    let constructeur = {
        use wry::WebViewBuilderExtWindows;
        let c = constructeur.with_browser_accelerator_keys(false);
        // tests automatises : piloter la fenetre depuis un script
        match std::env::var("CUTLOCAL_DEBUG_PORT") {
            Ok(p) => c.with_additional_browser_args(format!(
                "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
                 --autoplay-policy=no-user-gesture-required --remote-debugging-port={p}"
            )),
            Err(_) => c,
        }
    };
    let vue = constructeur.build(&fenetre).unwrap_or_else(|e| {
        erreur_fatale(&format!(
            "Le moteur d'affichage WebView2 est introuvable ou n'a pas demarre ({e}).\n\n\
             Installez « Microsoft Edge WebView2 Runtime » (gratuit, sur le site de Microsoft) puis relancez CutLocal."
        ))
    });

    #[cfg(windows)]
    ecouter_chemins(&vue);

    let etat_fin = etat.clone();
    let mut fermeture: Option<Instant> = None;
    event_loop.run(move |event, _, control_flow| {
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } if fermeture.is_none() => {
                // On laisse a l'interface le temps d'enregistrer le projet (elle le
                // fait sur « beforeunload »), fenetre deja masquee : la fermeture
                // parait immediate.
                let _ = vue.evaluate_script("window.dispatchEvent(new Event('beforeunload'))");
                fenetre.set_visible(false);
                let fin = Instant::now() + Duration::from_millis(1500);
                fermeture = Some(fin);
                *control_flow = ControlFlow::WaitUntil(fin);
            }
            Event::UserEvent(Some(ref q)) if q == QUITTER && fermeture.is_none() => {
                // mise a jour installee : meme fermeture que la croix
                let _ = vue.evaluate_script("window.dispatchEvent(new Event('beforeunload'))");
                fenetre.set_visible(false);
                let fin = Instant::now() + Duration::from_millis(1500);
                fermeture = Some(fin);
                *control_flow = ControlFlow::WaitUntil(fin);
            }
            Event::UserEvent(onglet) if fermeture.is_none() => {
                fenetre.set_visible(true);
                fenetre.set_minimized(false);
                fenetre.set_focus();
                if let Some(o) = onglet.filter(|o| ONGLETS.contains(&o.as_str())) {
                    let _ = vue.evaluate_script(&format!("window.ouvrirOnglet && window.ouvrirOnglet('{o}')"));
                }
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) if fermeture.is_some() => {
                serveur::tout_abandonner(&etat_fin);
                *control_flow = ControlFlow::Exit;
            }
            _ => {
                if let Some(fin) = fermeture {
                    *control_flow = ControlFlow::WaitUntil(fin);
                } else {
                    *control_flow = ControlFlow::Wait;
                }
            }
        }
    });
}
