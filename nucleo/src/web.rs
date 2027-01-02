//! Interfaz web embebida en el binario (carpeta `web/`).

use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../web/"]
pub(crate) struct Web;

/// Crewdeck Chat (encargo 52): la misma página que el panel, con su nombre, su manifest y rutas absolutas (vive en `/chat`).
fn pagina_chat(index: &str) -> String {
    index
        .replacen("<title>Crewdeck</title>", "<title>Crewdeck Chat</title>\n<link rel=\"manifest\" href=\"/chat.webmanifest\" crossorigin=\"use-credentials\">\n<meta name=\"theme-color\" content=\"#262624\">\n<link rel=\"icon\" href=\"/iconos/chat.svg\" type=\"image/svg+xml\">\n<link rel=\"apple-touch-icon\" href=\"/iconos/chat-192.png\">", 1)
        .replace("href=\"estilo.css", "href=\"/estilo.css")
        .replace("src=\"app.js", "src=\"/app.js")
        .replace("Cargando Crewdeck…", "Cargando Crewdeck Chat…")
        // Con el teclado abierto la página encoge (no se desplaza): la cabecera queda fija y el recuadro encima del teclado.
        .replacen("viewport-fit=cover\"", "viewport-fit=cover,interactive-widget=resizes-content\"", 1)
}

/// La CSP de las páginas, armada para esta petición (segunda auditoría 2026-12). La de `index.html` (meta) es la de
/// reserva; el navegador aplica las dos, así que vale la más estricta: websockets solo al propio equipo y marcos
/// solo del propio equipo (las apps de «Mis apps», cada una en su puerto) o del dominio de «Mis apps».
pub(crate) fn csp(h: &HeaderMap, dominio_apps: Option<&str>) -> String {
    let valido = |x: &str| !x.is_empty() && x.len() <= 255 && x.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c));
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).filter(|x| valido(x)).unwrap_or("");
    let nombre = host.rsplit_once(':').filter(|(a, p)| (!a.contains(':') || a.ends_with(']')) && p.chars().all(|c| c.is_ascii_digit())).map(|x| x.0).unwrap_or(host);
    // blob: para el visor 3D del chat (el STL se pasa a GLB en el navegador y model-viewer lo lee de un blob).
    let (mut conectar, mut marcos) = ("'self' blob:".to_string(), "'self'".to_string());
    if !host.is_empty() {
        conectar.push_str(&format!(" ws://{host} wss://{host}"));
        marcos.push_str(&format!(" http://{nombre}:* https://{nombre}:*"));
    }
    if let Some(d) = dominio_apps.filter(|d| valido(d)) {
        marcos.push_str(&format!(" https://{d}"));
    }
    format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src {conectar}; frame-src {marcos}; worker-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    )
}

fn chat(politica: String) -> Response {
    let Some(a) = Web::get("index.html") else { return (StatusCode::NOT_FOUND, "No existe").into_response() };
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
            (header::CACHE_CONTROL, "no-cache".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::X_FRAME_OPTIONS, "DENY".to_string()),
            (header::REFERRER_POLICY, "same-origin".to_string()),
            (header::CONTENT_SECURITY_POLICY, politica),
        ],
        pagina_chat(&String::from_utf8_lossy(&a.data)),
    )
        .into_response()
}

/// Panel instalable (PWA): su manifest, el icono de iPhone y el color de la barra. Solo por el dominio del panel.
fn pagina_pwa(index: &str) -> String {
    index.replacen(
        "<title>Crewdeck</title>",
        "<title>Crewdeck</title>\n<link rel=\"manifest\" href=\"/crewdeck.webmanifest\" crossorigin=\"use-credentials\">\n<meta name=\"theme-color\" content=\"#262624\">\n<meta name=\"apple-mobile-web-app-title\" content=\"Crewdeck\">\n<meta name=\"apple-mobile-web-app-status-bar-style\" content=\"black-translucent\">\n<link rel=\"icon\" href=\"/iconos/crewdeck.svg\" type=\"image/svg+xml\">\n<link rel=\"apple-touch-icon\" href=\"/iconos/crewdeck-180.png\">",
        1,
    )
}

pub async fn servir(uri: Uri, h: HeaderMap, dominio_apps: Option<String>, pwa: bool) -> Response {
    let politica = csp(&h, dominio_apps.as_deref());
    let ruta = uri.path().trim_start_matches('/');
    if ruta.starts_with("api/") {
        return (StatusCode::NOT_FOUND, axum::Json(serde_json::json!({ "error": "No existe" }))).into_response();
    }
    let ruta = match ruta {
        "" => "index.html",
        "chat" | "chat/" => "chat.html",
        r => r,
    };
    if ruta == "chat.html" {
        return chat(politica);
    }
    match Web::get(ruta).or_else(|| if ruta.contains('.') { None } else { Web::get("index.html") }) {
        Some(a) => {
            // Los módulos .mjs (pdf.js del visor de documentos) tienen que ir como JavaScript o el navegador no los carga.
            let tipo = if ruta.ends_with(".mjs") { mime_guess::mime::TEXT_JAVASCRIPT } else { mime_guess::from_path(if Web::get(ruta).is_some() { ruta } else { "index.html" }).first_or_octet_stream() };
            let cache = if ruta.ends_with(".html") || ruta.ends_with("sw.js") || ruta.ends_with(".webmanifest") { "no-cache" } else { "public, max-age=3600" };
            let mut r = (
                [
                    (header::CONTENT_TYPE, tipo.as_ref().to_string()),
                    (header::CACHE_CONTROL, cache.to_string()),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                    (header::X_FRAME_OPTIONS, "DENY".to_string()),
                    (header::REFERRER_POLICY, "same-origin".to_string()),
                ],
                if pwa && tipo.essence_str() == "text/html" { pagina_pwa(&String::from_utf8_lossy(&a.data)).into_bytes() } else { a.data.into_owned() },
            )
                .into_response();
            if tipo.essence_str() == "text/html" {
                if let Ok(v) = header::HeaderValue::from_str(&politica) {
                    r.headers_mut().insert(header::CONTENT_SECURITY_POLICY, v);
                }
            }
            r
        }
        None => (StatusCode::NOT_FOUND, "No existe").into_response(),
    }
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn pagina_del_chat() {
        let i = super::Web::get("index.html").expect("index.html");
        let c = super::pagina_chat(&String::from_utf8_lossy(&i.data));
        assert!(c.contains("interactive-widget=resizes-content") && c.contains("<title>Crewdeck Chat</title>") && c.contains("/chat.webmanifest\" crossorigin=\"use-credentials\"") && c.contains("src=\"/app.js") && c.contains("href=\"/estilo.css"));
        assert!(!c.contains("src=\"app.js") && !c.contains("href=\"estilo.css"));
        for f in ["chat.webmanifest", "chat-sw.js", "iconos/chat.svg", "iconos/chat-192.png", "iconos/chat-512.png"] {
            assert!(super::Web::get(f).is_some(), "falta web/{f}");
        }
    }

    /// PWA del panel: manifest con credenciales (Cloudflare Access), icono de iPhone; y los archivos existen.
    #[test]
    fn pagina_del_panel_instalable() {
        let i = super::Web::get("index.html").expect("index.html");
        let c = super::pagina_pwa(&String::from_utf8_lossy(&i.data));
        assert!(c.contains("<link rel=\"manifest\" href=\"/crewdeck.webmanifest\" crossorigin=\"use-credentials\">") && c.contains("apple-touch-icon"));
        assert_eq!(c.matches("rel=\"manifest\"").count(), 1);
        for f in ["crewdeck.webmanifest", "sw.js", "iconos/crewdeck.svg", "iconos/crewdeck-180.png", "iconos/crewdeck-192.png", "iconos/crewdeck-512.png", "iconos/crewdeck-maskable.png"] {
            assert!(super::Web::get(f).is_some(), "falta web/{f}");
        }
        let m: serde_json::Value = serde_json::from_slice(&super::Web::get("crewdeck.webmanifest").unwrap().data).unwrap();
        assert_eq!((m["start_url"].as_str(), m["scope"].as_str(), m["display"].as_str()), (Some("/"), Some("/"), Some("standalone")));
    }

    #[test]
    fn csp_por_peticion() {
        let mut h = super::HeaderMap::new();
        h.insert(super::header::HOST, "192.168.1.5:8080".parse().unwrap());
        let c = super::csp(&h, Some("apps.casa.com"));
        assert!(c.contains("connect-src 'self' blob: ws://192.168.1.5:8080 wss://192.168.1.5:8080;"), "{c}");
        assert!(c.contains("frame-src 'self' http://192.168.1.5:* https://192.168.1.5:* https://apps.casa.com;"), "{c}");
        assert!(c.contains("frame-ancestors 'none'") && !c.contains(" ws: ") && !c.contains(" http: "), "{c}");
        h.insert(super::header::HOST, "[fd00::1]:8080".parse().unwrap());
        assert!(super::csp(&h, None).contains("http://[fd00::1]:*"));
        // Un Host raro no se copia en la política.
        h.insert(super::header::HOST, "x; script-src *".parse().unwrap());
        let c = super::csp(&h, Some("a b"));
        assert!(c.contains("connect-src 'self' blob:;") && c.contains("frame-src 'self';"), "{c}");
    }

    /// Encargo 55a: cada diccionario de web/idiomas/ es un objeto JSON de texto a texto, con las mismas variables.
    #[test]
    fn diccionarios() {
        let mut hay = 0;
        for f in super::Web::iter().filter(|f| f.starts_with("idiomas/") && f.ends_with(".json")) {
            let b = super::Web::get(&f).unwrap();
            let v: serde_json::Value = serde_json::from_slice(&b.data).unwrap_or_else(|e| panic!("{f}: JSON no válido: {e}"));
            let o = v.as_object().unwrap_or_else(|| panic!("{f}: debe ser un objeto"));
            for (k, t) in o {
                let t = t.as_str().unwrap_or_else(|| panic!("{f}: «{k}» debe ser texto"));
                let vars = |s: &str| { let mut v: Vec<String> = s.split('{').skip(1).filter_map(|x| x.split_once('}').map(|y| y.0.to_string())).collect(); v.sort(); v };
                assert_eq!(vars(k), vars(t), "{f}: «{k}» cambia sus variables");
            }
            hay += 1;
        }
        assert!(hay >= 1, "falta web/idiomas/en.json");
    }
}
