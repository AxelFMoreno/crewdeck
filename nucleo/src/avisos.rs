//! Avisos emergentes de los agentes (README, «Por hacer: avisos emergentes»): un canal general (SSE) con lo que pasa en
//! las salas mientras el usuario está en otra pantalla. Cada usuario recibe solo los de sus salas y los tipos que eligió.
//! También el aviso entre agentes por el límite de uso: al llegar (o estar por llegar) a su tope, Crewdeck lo anuncia al
//! momento en todas las salas del agente, y otra vez cuando vuelve a estar disponible.

use crate::api::{usuario_actual, Estado, R};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use tokio::sync::broadcast;

/// Tipos: aprobación pedida, límite de uso (llegó, por llegar o vuelve), sala en pausa, error del agente, el agente respondió.
pub const TIPOS: [&str; 5] = ["aprobacion", "limite", "pausa", "error", "respuesta"];

fn canal() -> &'static broadcast::Sender<(i64, Value)> {
    static C: OnceLock<broadcast::Sender<(i64, Value)>> = OnceLock::new();
    C.get_or_init(|| broadcast::channel(256).0)
}

/// Manda un aviso de la sala `sala` (sin nadie escuchando no pasa nada).
pub(crate) fn emitir(sala: i64, tipo: &str, mut datos: Value) {
    datos["tipo"] = json!(tipo);
    datos["sala"] = json!(sala);
    let _ = canal().send((sala, datos));
}

/// Aviso a partir de un mensaje recién publicado en una sala.
pub(crate) fn de_mensaje(sala: i64, m: &Value) {
    let tipo = match (m["de"]["tipo"].as_str(), m["tipo"].as_str()) {
        (_, Some("aprobacion")) => "aprobacion",
        (Some("agente"), Some("error")) => "error",
        (Some("agente"), Some("mensaje")) => "respuesta",
        _ => return,
    };
    let texto: String = m["texto"].as_str().unwrap_or("").chars().take(200).collect();
    emitir(sala, tipo, json!({ "agente": m["de"]["nombre"], "agente_id": m["de"]["id"], "texto": texto, "mensaje": m["id"], "aprobacion": m["aprobacion"] }));
}

// ---------- Preferencias ----------

fn preferencias(e: &Estado, usuario: i64) -> Value {
    let v = crate::accesos::preferencia(e, usuario, "avisos").unwrap_or(Value::Null);
    json!({
        "activo": v["activo"].as_bool().unwrap_or(false),
        "tipos": v["tipos"].as_array().cloned().unwrap_or_else(|| TIPOS.iter().map(|t| json!(t)).collect()),
        "sistema": v["sistema"].as_bool().unwrap_or(false),
    })
}

pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let mut p = preferencias(&e, u.id);
    p["disponibles"] = json!(TIPOS);
    Ok(Json(p))
}

#[derive(Deserialize)]
pub struct Cambio {
    activo: Option<bool>,
    tipos: Option<Vec<String>>,
    /// Notificación del sistema con la pestaña en segundo plano (el navegador la permite solo con HTTPS o localhost).
    sistema: Option<bool>,
}

pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let mut v = preferencias(&e, u.id);
    if let Some(a) = p.activo {
        v["activo"] = json!(a);
    }
    if let Some(t) = p.tipos {
        if t.iter().any(|x| !TIPOS.contains(&x.as_str())) {
            return Err(crate::api::error(axum::http::StatusCode::BAD_REQUEST, "Tipo de aviso no válido"));
        }
        v["tipos"] = json!(t);
    }
    if let Some(s) = p.sistema {
        v["sistema"] = json!(s);
    }
    crate::accesos::poner_preferencia(&e, u.id, "avisos", &v)?;
    Ok(Json(v))
}

/// ¿Puede ver esa sala? (lo mismo que el chat: administradores todas; miembros las suyas; invitados ninguna)
pub(crate) fn ve_sala(e: &Estado, u: &crate::datos::Usuario, sala: i64) -> bool {
    u.rol == "administrador"
        || (u.rol == "miembro"
            && e.0.datos.c().query_row("SELECT EXISTS(SELECT 1 FROM sala_usuario WHERE sala=?1 AND usuario=?2)", params![sala, u.id], |r| r.get::<_, bool>(0)).unwrap_or(false))
}

/// `GET /api/avisos/eventos`: SSE con los avisos (evento `aviso`). Si el usuario no los tiene activos, solo mantiene viva la conexión.
pub async fn eventos(State(e): State<Estado>, h: HeaderMap) -> R<Response> {
    let u = usuario_actual(&e, &h)?;
    Ok(Sse::new(flujo(&e, u)).keep_alive(KeepAlive::default()).into_response())
}

/// Lo que le llega a `u` de un aviso de la sala `sala` (None: no le toca). Lo usan el canal de la web y Web Push.
pub(crate) fn para(e: &Estado, u: &crate::datos::Usuario, sala: i64, mut datos: Value) -> Option<Value> {
    // Las preferencias se leen en cada aviso: si las cambia, vale al momento.
    let p = preferencias(e, u.id);
    let tipo = datos["tipo"].as_str().unwrap_or("").to_string();
    // Seguridad (modo blindado, TPM): a todos los administradores, siempre (el aviso rojo de la web y el teléfono).
    if tipo == "seguridad" {
        return (u.rol == "administrador").then_some(datos);
    }
    if !p["activo"].as_bool().unwrap_or(false) || !p["tipos"].as_array().is_some_and(|t| t.iter().any(|x| x == &json!(tipo))) || !ve_sala(e, u, sala) {
        return None;
    }
    // Las aprobaciones solo las resuelve un administrador.
    if tipo == "aprobacion" && u.rol != "administrador" {
        datos["aprobacion"] = Value::Null;
    }
    datos["sala_nombre"] = json!(e.0.datos.c().query_row("SELECT nombre FROM salas WHERE id=?1", [sala], |r| r.get::<_, String>(0)).unwrap_or_default());
    Some(datos)
}

/// Receptor del canal de avisos (Web Push).
pub(crate) fn suscribir() -> broadcast::Receiver<(i64, Value)> {
    canal().subscribe()
}

/// Avisos de un usuario como eventos «aviso» (los usan /api/avisos/eventos y el canal único /api/eventos).
pub(crate) fn flujo(e: &Estado, u: crate::datos::Usuario) -> impl tokio_stream::Stream<Item = Result<Event, std::convert::Infallible>> + Send + 'static {
    use tokio_stream::StreamExt;
    let rx = canal().subscribe();
    let e2 = e.clone();
    tokio_stream::wrappers::BroadcastStream::new(rx).filter_map(move |x| {
        let (sala, datos) = x.ok()?;
        para(&e2, &u, sala, datos).map(|d| Ok::<Event, std::convert::Infallible>(Event::default().event("aviso").data(d.to_string())))
    })
}

// ---------- Aviso entre agentes por el límite de uso ----------

/// agente → (nivel avisado: 1 = por llegar, 2 = llegó; hasta cuándo vale el aviso)
static AVISADOS: Mutex<Option<HashMap<i64, (u8, i64)>>> = Mutex::new(None);

fn avisados<X>(f: impl FnOnce(&mut HashMap<i64, (u8, i64)>) -> X) -> X {
    let mut g = AVISADOS.lock().unwrap_or_else(|x| x.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

fn salas_del_agente(e: &Estado, agente: i64) -> Vec<i64> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT sala FROM sala_agente WHERE agente=?1") else { return vec![] };
    let v = q.query_map([agente], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
    v
}

fn hora(e: &Estado, momento: i64) -> String {
    e.0.datos.c().query_row("SELECT strftime('%H:%M del %d/%m', ?1, 'unixepoch', 'localtime')", [momento], |r| r.get(0)).unwrap_or_default()
}

fn anunciar(e: &Estado, agente: i64, nombre: &str, texto: &str) {
    for s in salas_del_agente(e, agente) {
        crate::chat::sistema_pub(e, s, texto);
        emitir(s, "limite", json!({ "agente": nombre, "agente_id": agente, "texto": texto }));
    }
}

/// «Por llegar»: queda el 10 % o menos de su tope de 5 h (o del día, o de la semana).
fn por_llegar(e: &Estado, agente: i64) -> Option<String> {
    let t = e.0.datos.topes(agente);
    let u = e.0.datos.uso(agente);
    for (tope, usado, que) in [(t.tope_5h, u.turnos_5h, "5 horas"), (t.tope_dia, u.turnos_dia, "el día"), (t.tope_semana, u.turnos_semana, "7 días")] {
        if let Some(m) = tope.filter(|m| *m >= 5) {
            let quedan = m - usado;
            if quedan > 0 && quedan * 10 <= m {
                return Some(format!("le quedan {quedan} de {m} turnos en {que}"));
            }
        }
    }
    None
}

/// Tras cada turno de un agente. `limite_cuenta`: el error del turno dice que la cuenta se quedó sin uso
/// (con la hora de vuelta si la trae).
pub(crate) fn tras_turno(e: &Estado, agente: i64, nombre: &str, limite_cuenta: Option<Option<i64>>) {
    let ahora = crate::datos::ahora();
    let ya = avisados(|m| m.get(&agente).copied().filter(|(_, hasta)| *hasta > ahora));
    let pausa = e.0.datos.pausa(agente).filter(|_| e.0.datos.topes(agente).al_tope == "pausar");
    let llego = match (pausa, limite_cuenta) {
        (Some((motivo, vuelve)), _) => Some((motivo, Some(vuelve))),
        (None, Some(vuelve)) => Some(("su cuenta se quedó sin uso".to_string(), vuelve)),
        _ => None,
    };
    if let Some((motivo, vuelve)) = llego {
        if ya.is_some_and(|(n, _)| n == 2) {
            return;
        }
        let cuando = vuelve.map(|v| format!("Vuelve a estar disponible a las {}", hora(e, v))).unwrap_or_else(|| "Aún no se sabe cuándo vuelve".into());
        anunciar(e, agente, nombre, &format!("{nombre} no puede seguir: {}. {cuando}. Los demás sigan sin él: no le pidan acciones ni esperen algo de él; lo que le escriban le llegará cuando vuelva.", motivo.to_lowercase()));
        let hasta = vuelve.unwrap_or(ahora + 3600);
        avisados(|m| m.insert(agente, (2, hasta)));
        // Aviso de vuelta.
        if let Some(v) = vuelve {
            let (e, nombre) = (e.clone(), nombre.to_string());
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs((v - crate::datos::ahora()).clamp(1, 8 * 86400) as u64 + 5)).await;
                if e.0.datos.pausa(agente).filter(|_| e.0.datos.topes(agente).al_tope == "pausar").is_none() {
                    avisados(|m| m.remove(&agente));
                    anunciar(&e, agente, &nombre, &format!("{nombre} vuelve a estar disponible."));
                }
            });
        }
        return;
    }
    if ya.is_some() {
        return;
    }
    if let Some(queda) = por_llegar(e, agente) {
        anunciar(e, agente, nombre, &format!("{nombre} está por llegar a su tope: {queda}. Repartan el trabajo pensando que pronto tendrá que parar."));
        avisados(|m| m.insert(agente, (1, ahora + 5 * 3600)));
    }
}

/// ¿El error de un turno es el límite de uso de la cuenta? Devuelve la hora de vuelta si la trae
/// (Claude Code: «Claude AI usage limit reached|1797600000»).
pub(crate) fn limite_en_error(texto: &str) -> Option<Option<i64>> {
    let t = texto.to_lowercase();
    let es = (t.contains("usage limit") || t.contains("limit reached") || t.contains("rate limit") || t.contains("quota")) && !t.contains("context");
    if !es {
        return None;
    }
    let vuelve = texto.split('|').nth(1).and_then(|x| x.trim().chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<i64>().ok()).filter(|v| *v > 1_600_000_000);
    Some(vuelve)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn limite() {
        assert_eq!(limite_en_error("Claude AI usage limit reached|1797600000"), Some(Some(1797600000)));
        assert_eq!(limite_en_error("5-hour limit reached ∙ resets 11pm"), Some(None));
        assert_eq!(limite_en_error("API Error: 429 rate limit"), Some(None));
        assert_eq!(limite_en_error("No conversation found"), None);
        assert_eq!(limite_en_error("context limit reached"), None);
    }
}
