//! Encargo 52: Crewdeck Chat (PLAN-FASE7 §52; DISENO §5.32). La app de solo chat vive en `/chat` (la misma `app.js`
//! en modo chat) y se puede publicar sola por el túnel con su propio dominio (`tunel_dominio_chat`). Por ese dominio
//! solo pasan la app y la parte de la API que usa el chat; lo demás es del panel. Aprobar por ahí pide el PIN de
//! aprobaciones (el mismo de Telegram) y lo peligroso no se aprueba.

use crate::api::{admin, error, usuario_actual, Estado, R};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::{IpAddr, SocketAddr};

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS pines (usuario INTEGER PRIMARY KEY REFERENCES usuarios(id) ON DELETE CASCADE, hash TEXT NOT NULL);")
}

fn ajuste(e: &Estado, clave: &str) -> Option<String> {
    e.0.datos.ajuste(clave).filter(|d| !d.is_empty())
}

fn host(h: &HeaderMap) -> String {
    let host = h.get("host").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    // Sin el puerto (y sin tocar una IPv6 entre corchetes).
    match host.rsplit_once(':') {
        Some((a, p)) if p.chars().all(|c| c.is_ascii_digit()) && (!a.contains(':') || a.ends_with(']')) => a.to_string(),
        _ => host,
    }
}

/// ¿Llegó por el dominio del chat? Por su `Host`, o por el túnel (cloudflared pone `Cf-Connecting-Ip`) con un `Host`
/// que no es el del panel: si Cloudflare reescribe el `Host`, se trata como chat (falla cerrado).
fn es_por_chat(dominio_chat: Option<&str>, dominio_panel: Option<&str>, host: &str, por_tunel: bool) -> bool {
    let Some(chat) = dominio_chat else { return false };
    host == chat || (por_tunel && dominio_panel != Some(host))
}

pub(crate) fn por_chat(e: &Estado, h: &HeaderMap) -> bool {
    es_por_chat(ajuste(e, "tunel_dominio_chat").as_deref(), ajuste(e, "tunel_dominio").as_deref(), &host(h), h.contains_key("cf-connecting-ip"))
}

/// Lo que pasa por el dominio del chat.
pub(crate) fn permitida(m: &Method, r: &str) -> bool {
    let get = m == Method::GET;
    if get && (matches!(r, "/chat" | "/chat/" | "/app.js" | "/estilo.css" | "/chat.webmanifest" | "/chat-sw.js") || r.starts_with("/iconos/") || r.starts_with("/vendor/")) {
        return !r.contains("..");
    }
    match r {
        "/api/estado" | "/api/eventos" | "/api/agentes" | "/api/usuarios" | "/api/aprobaciones" | "/api/chat/app" => get,
        "/api/sesion" => m == Method::POST || m == Method::DELETE,
        "/api/yo" => get || m == Method::PATCH,
        "/api/yo/avisos" => get || m == Method::PUT,
        // Notificaciones Web Push de la app instalada.
        "/api/pwa" | "/api/push/clave" => get,
        "/api/push/suscripcion" => m == Method::POST || m == Method::DELETE,
        "/api/push/probar" => m == Method::POST,
        "/api/adjuntos" => m == Method::POST,
        "/api/salas/importar" => false,
        _ => {
            r.starts_with("/api/salas") && (r.len() == 10 || r.as_bytes()[10] == b'/')
                || r.starts_with("/api/adjuntos/")
                || (m == Method::POST && r.strip_prefix("/api/aprobaciones/").is_some_and(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit())))
        }
    }
}

/// Capa: por el dominio del chat, solo el chat.
pub async fn capa(State(e): State<Estado>, req: Request, sigue: Next) -> Response {
    if !por_chat(&e, req.headers()) {
        return sigue.run(req).await;
    }
    let (m, r) = (req.method().clone(), req.uri().path().to_string());
    if permitida(&m, &r) {
        return sigue.run(req).await;
    }
    if r.starts_with("/api/") {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "Desde Crewdeck Chat solo se usa el chat: esto se hace en el panel", "motivo": "solo_chat" }))).into_response();
    }
    Redirect::to("/chat").into_response()
}

// ---------- PIN de aprobaciones ----------

fn pin_valido(p: &str) -> bool {
    (4..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit())
}

/// El hash del PIN de aprobaciones: el propio o, si no hay, el de Telegram de antes.
pub(crate) fn hash_pin(e: &Estado, usuario: i64) -> Option<String> {
    e.0.datos
        .c()
        .query_row(
            "SELECT COALESCE((SELECT hash FROM pines WHERE usuario=?1), (SELECT pin FROM telegram_chats WHERE usuario=?1 AND pin IS NOT NULL LIMIT 1))",
            [usuario],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .ok()
        .flatten()
        .flatten()
}

/// Comprueba el PIN para aprobar desde el chat: 428 si falta, 403 si no es (cuenta para el bloqueo).
pub(crate) fn exigir_pin(e: &Estado, ip: IpAddr, usuario: i64, pin: &str) -> R<()> {
    if crate::api::bloqueado(e, ip) || crate::api::cuenta_bloqueada(e, "pin", usuario) {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos. Espera 15 minutos."));
    }
    let Some(hash) = hash_pin(e, usuario) else {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "Para aprobar desde Crewdeck Chat pon un PIN en el panel (Ajustes → Cuenta y seguridad)".into(), Some(json!({ "motivo": "sin_pin" }))));
    };
    if pin.trim().is_empty() {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "Escribe tu PIN para aprobar".into(), Some(json!({ "motivo": "pin" }))));
    }
    if !crate::api::verificar(pin.trim(), &hash) {
        crate::api::anotar_fallo(e, ip);
        crate::api::anotar_fallo_cuenta(e, "pin", usuario);
        return Err(crate::api::Error(StatusCode::FORBIDDEN, "El PIN no es correcto".into(), Some(json!({ "motivo": "pin" }))));
    }
    Ok(())
}

pub async fn ver_pin(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let yo = usuario_actual(&e, &h)?;
    let propio = e.0.datos.c().query_row("SELECT 1 FROM pines WHERE usuario=?1", [yo.id], |_| Ok(())).is_ok();
    Ok(Json(json!({ "pin": hash_pin(&e, yo.id).is_some(), "propio": propio })))
}

#[derive(Deserialize)]
pub struct PonerPin {
    #[serde(default)]
    pin: String,
    mi_contrasena: String,
}

pub async fn poner_pin(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<PonerPin>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let pin = p.pin.trim();
    if !pin_valido(pin) {
        return Err(error(StatusCode::BAD_REQUEST, "El PIN son de 4 a 8 números"));
    }
    let hash = crate::api::hashear(pin)?;
    e.0.datos
        .c()
        .execute("INSERT INTO pines (usuario,hash) VALUES (?1,?2) ON CONFLICT(usuario) DO UPDATE SET hash=excluded.hash", params![yo.id, hash])
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} cambió su PIN de aprobaciones", yo.usuario), json!({ "ruta": "ajustes" }));
    Ok(Json(json!({ "pin": true, "propio": true })))
}

pub async fn quitar_pin(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<PonerPin>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let _ = e.0.datos.c().execute("DELETE FROM pines WHERE usuario=?1", [yo.id]);
    crate::bitacora::anotar(&e, "sistema", &format!("{} quitó su PIN de aprobaciones", yo.usuario), json!({ "ruta": "ajustes" }));
    Ok(Json(json!({ "pin": hash_pin(&e, yo.id).is_some(), "propio": false })))
}

// ---------- Lo que la app necesita saber ----------

/// IPv4 de este equipo en la red de casa (la de la ruta por defecto).
fn ip_de_casa() -> Option<String> {
    let o = std::process::Command::new("ip").args(["-4", "route", "get", "1.1.1.1"]).output().ok()?;
    let s = String::from_utf8_lossy(&o.stdout);
    let mut p = s.split_whitespace();
    while let Some(x) = p.next() {
        if x == "src" {
            return p.next().filter(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok()).map(String::from);
        }
    }
    None
}

/// `GET /api/chat/app` → `{por_chat, panel, pin}`. `panel`: a dónde lleva «Abrir el panel».
pub async fn app(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let yo = usuario_actual(&e, &h)?;
    let chat = por_chat(&e, &h);
    let panel = if !chat {
        Some("/".to_string())
    } else if let Some(d) = ajuste(&e, "tunel_dominio") {
        Some(format!("https://{d}/"))
    } else {
        ip_de_casa().map(|ip| format!("http://{ip}:{}/", e.0.config.puerto))
    };
    Ok(Json(json!({ "por_chat": chat, "panel": panel, "pin": hash_pin(&e, yo.id).is_some() })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn rutas_del_chat() {
        let (g, p) = (Method::GET, Method::POST);
        for r in ["/chat", "/chat/", "/app.js", "/estilo.css", "/chat.webmanifest", "/chat-sw.js", "/iconos/chat-192.png", "/api/estado", "/api/salas", "/api/salas/3/mensajes", "/api/eventos", "/api/chat/app", "/api/aprobaciones"] {
            assert!(permitida(&g, r), "{r}");
        }
        for r in ["/api/sesion", "/api/salas", "/api/salas/3/mensajes", "/api/adjuntos", "/api/aprobaciones/12"] {
            assert!(permitida(&p, r), "POST {r}");
        }
        for (m, r) in [(&g, "/"), (&g, "/index.html"), (&g, "/api/sistema"), (&g, "/api/equipos"), (&p, "/api/salas/importar"), (&g, "/api/salasx"), (&p, "/api/aprobaciones/x"),
            (&p, "/api/yo/pin"), (&g, "/api/yo/sesiones"), (&p, "/api/yo/contrasena"), (&g, "/api/tunel"), (&g, "/iconos/../api"), (&p, "/api/tareas"), (&Method::DELETE, "/api/yo")] {
            assert!(!permitida(m, r), "{m} {r}");
        }
        assert!(permitida(&Method::PATCH, "/api/yo") && permitida(&Method::DELETE, "/api/sesion") && permitida(&Method::DELETE, "/api/salas/2"));
    }

    #[test]
    fn cuando_es_por_chat() {
        let (c, pn) = (Some("chat.casa.com"), Some("crew.casa.com"));
        assert!(!es_por_chat(None, pn, "chat.casa.com", true), "sin dominio del chat, nada cambia");
        assert!(es_por_chat(c, pn, "chat.casa.com", true) && es_por_chat(c, pn, "chat.casa.com", false));
        assert!(!es_por_chat(c, pn, "crew.casa.com", true), "el panel por su dominio");
        assert!(!es_por_chat(c, pn, "192.168.0.10", false), "en casa");
        assert!(es_por_chat(c, pn, "localhost", true), "Host reescrito por el túnel: falla cerrado");
        assert!(es_por_chat(c, None, "crew.casa.com", true), "sin panel publicado, todo lo del túnel es chat");
    }

    #[test]
    fn pin() {
        assert!(pin_valido("1234") && pin_valido("12345678"));
        assert!(!pin_valido("123") && !pin_valido("123456789") && !pin_valido("12a4") && !pin_valido(""));
    }
}
