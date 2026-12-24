//! Monitor en un teléfono o tablet (Plan de la fase 5, «Android, parte 1», A3): la app, con su token de agente de
//! equipo, pide una **entrada de un solo uso** (60 s) y su vista web la canjea por una cookie aparte
//! (`crewdeck_monitor`) que solo sirve para leer el monitoreo. Un administrador lo activa o lo quita por equipo; al
//! quitarlo (o al quitar el equipo) las sesiones de monitor dejan de valer.

use crate::api::{admin, error, Estado, R};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const COOKIE: &str = "crewdeck_monitor";
const DURA: i64 = 30 * 24 * 3600;
const ENTRADA: Duration = Duration::from_secs(60);

static ENTRADAS: Mutex<Option<HashMap<String, (i64, Instant)>>> = Mutex::new(None);

fn entradas<X>(f: impl FnOnce(&mut HashMap<String, (i64, Instant)>) -> X) -> X {
    let mut g = ENTRADAS.lock().unwrap_or_else(|x| x.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    m.retain(|_, (_, hasta)| *hasta > Instant::now());
    f(m)
}

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    let _ = c.execute("ALTER TABLE equipos ADD COLUMN monitor INTEGER NOT NULL DEFAULT 0", []);
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS monitor_sesiones (
           huella TEXT PRIMARY KEY, equipo INTEGER NOT NULL REFERENCES equipos(id) ON DELETE CASCADE,
           creada INTEGER NOT NULL, expira INTEGER NOT NULL);",
    )
}

fn huella(t: &str) -> String {
    hex::encode(Sha256::digest(t.as_bytes()))
}

fn aleatorio() -> String {
    use rand::RngCore;
    let mut b = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

/// El equipo de la sesión de monitor de esta petición (si vale).
pub(crate) fn monitor_actual(e: &Estado, h: &HeaderMap) -> Option<(i64, String)> {
    let t = h.get(header::COOKIE)?.to_str().ok()?.split(';').find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        (k == COOKIE && v.len() == 64).then(|| v.to_string())
    })?;
    e.0.datos
        .c()
        .query_row(
            "SELECT q.id, q.nombre FROM monitor_sesiones s JOIN equipos q ON q.id=s.equipo
             WHERE s.huella=?1 AND s.expira>?2 AND q.monitor=1 AND q.via='agente' AND q.token IS NOT NULL",
            params![huella(&t), crate::datos::ahora()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()
}

/// Lecturas del monitoreo: un administrador o un monitor.
pub(crate) fn admin_o_monitor(e: &Estado, h: &HeaderMap) -> R<()> {
    if monitor_actual(e, h).is_some() {
        return Ok(());
    }
    admin(e, h).map(|_| ())
}

/// `POST /api/equipo-agente/monitor` (la app, con su token) → `{entrada}`.
pub async fn pedir_entrada(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let id = crate::equipo_agente::agente(&e, &h)?;
    let activo: bool = e.0.datos.c().query_row("SELECT monitor FROM equipos WHERE id=?1", [id], |r| r.get(0)).unwrap_or(false);
    if !activo {
        return Err(error(StatusCode::FORBIDDEN, "El monitor no está activado para este equipo: actívalo en Crewdeck (Equipos)"));
    }
    let c = aleatorio();
    entradas(|m| m.insert(huella(&c), (id, Instant::now() + ENTRADA)));
    Ok(Json(json!({ "entrada": c, "caduca_en": ENTRADA.as_secs() })))
}

#[derive(Deserialize)]
pub struct Entrar {
    c: String,
}

/// `GET /api/monitor/entrar?c=…` → cookie de monitor y a la vista del monitor.
pub async fn entrar(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Entrar>) -> Response {
    let Some((equipo, _)) = entradas(|m| m.remove(&huella(&q.c))) else {
        return error(StatusCode::FORBIDDEN, "Esta entrada ya se usó o caducó: vuelve a abrir el monitor desde la app").into_response();
    };
    let t = aleatorio();
    let ahora = crate::datos::ahora();
    let c = e.0.datos.c();
    let _ = c.execute("DELETE FROM monitor_sesiones WHERE expira<=?1", [ahora]);
    if c.execute("INSERT INTO monitor_sesiones (huella,equipo,creada,expira) VALUES (?1,?2,?3,?4)", params![huella(&t), equipo, ahora, ahora + DURA]).is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo abrir el monitor").into_response();
    }
    drop(c);
    let https = h.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https");
    let cookie = format!("{COOKIE}={t}; Path=/; HttpOnly; SameSite=Strict; Max-Age={DURA}{}", if https { "; Secure" } else { "" });
    let mut r = (StatusCode::SEE_OTHER, [(header::LOCATION, "/?v=monitor")]).into_response();
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        r.headers_mut().insert(header::SET_COOKIE, v);
    }
    r
}

/// `GET /api/monitor/yo` → `{equipo, nombre}` (401 si no es una sesión de monitor).
pub async fn yo(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let (id, nombre) = monitor_actual(&e, &h).ok_or_else(|| error(StatusCode::UNAUTHORIZED, "No es un monitor: ábrelo desde la app de Crewdeck"))?;
    Ok(Json(json!({ "equipo": id, "nombre": nombre })))
}

#[derive(Deserialize)]
pub struct Activar {
    activo: bool,
}

/// `PUT /api/equipos/{id}/monitor {activo}` (admin). Al quitarlo se cierran sus sesiones.
pub async fn activar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Activar>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    let c = e.0.datos.c();
    let nombre: String = c
        .query_row("SELECT nombre FROM equipos WHERE id=?1 AND via='agente'", [id], |r| r.get(0))
        .map_err(|_| error(StatusCode::NOT_FOUND, "Ese equipo no existe o no tiene la app / el agente de equipo"))?;
    let _ = c.execute("UPDATE equipos SET monitor=?2 WHERE id=?1", params![id, p.activo as i64]);
    if !p.activo {
        let _ = c.execute("DELETE FROM monitor_sesiones WHERE equipo=?1", [id]);
    }
    drop(c);
    crate::bitacora::anotar(&e, "equipo", &format!("{} {} el monitor en {nombre}", u.usuario, if p.activo { "activó" } else { "quitó" }), json!({ "ruta": "equipos", "equipo": id }));
    Ok(Json(json!({ "monitor": p.activo })))
}

/// Para el instalador por ADB: activar el monitor si se eligió ese modo.
pub(crate) fn marcar(e: &Estado, id: i64) {
    let _ = e.0.datos.c().execute("UPDATE equipos SET monitor=1 WHERE id=?1", [id]);
}
