//! Fase 4, M3: energía de los equipos (DISENO §5.6). Encender con Wake-on-LAN, reiniciar y apagar.
//! Encargo 55b: horario de apagado y encendido por equipo (este servidor se despierta con el reloj de la placa).
//! Reiniciar o apagar pide escribir el nombre del equipo. En otros equipos se usa `sudo -n systemctl`
//! (hace falta una línea en sudoers, que se explica si falta); en este servidor, el ayudante root.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Equipos que se apagaron o reiniciaron a propósito: no se avisa «dejó de responder» mientras tanto.
/// id → hasta cuándo (None = hasta que vuelva a responder).
static SILENCIO: Mutex<Option<HashMap<i64, Option<Instant>>>> = Mutex::new(None);

fn con<T: Default, X>(m: &Mutex<Option<T>>, f: impl FnOnce(&mut T) -> X) -> X {
    let mut g = m.lock().unwrap_or_else(|x| x.into_inner());
    f(g.get_or_insert_with(T::default))
}

/// ¿Callar «dejó de responder» para este equipo? `responde`: si en esta medida respondió (entonces se acaba el silencio de «apagado»).
pub(crate) fn en_silencio(id: i64, responde: bool) -> bool {
    con(&SILENCIO, |m| match m.get(&id).copied() {
        Some(Some(hasta)) if hasta > Instant::now() => true,
        Some(None) if !responde => true,
        Some(_) => {
            m.remove(&id);
            false
        }
        None => false,
    })
}

pub(crate) fn silenciar(id: i64, hasta: Option<Duration>) {
    con(&SILENCIO, |m| m.insert(id, hasta.map(|d| Instant::now() + d)));
}

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    // Añadidas con M3: en bases de antes fallan si ya existen, y no pasa nada.
    let _ = c.execute("ALTER TABLE equipos ADD COLUMN mac TEXT", []);
    let _ = c.execute("ALTER TABLE equipos ADD COLUMN difusion TEXT", []);
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS energia_historial (
           id INTEGER PRIMARY KEY, momento INTEGER NOT NULL, equipo INTEGER NOT NULL, equipo_nombre TEXT NOT NULL,
           accion TEXT NOT NULL, por TEXT NOT NULL, ok INTEGER NOT NULL, detalle TEXT);
         CREATE TABLE IF NOT EXISTS energia_horarios (
           equipo INTEGER PRIMARY KEY, apagar TEXT, dias_apagar TEXT NOT NULL DEFAULT '', encender TEXT,
           dias_encender TEXT NOT NULL DEFAULT '', activo INTEGER NOT NULL DEFAULT 1, por TEXT NOT NULL DEFAULT '',
           ultimo_apagar INTEGER, ultimo_encender INTEGER, creado INTEGER NOT NULL DEFAULT 0);",
    )
}

// ---------- MAC y Wake-on-LAN ----------

pub(crate) fn mac_valida(m: &str) -> Option<[u8; 6]> {
    let p: Vec<&str> = m.trim().split([':', '-']).collect();
    if p.len() != 6 {
        return None;
    }
    let mut b = [0u8; 6];
    for (i, x) in p.iter().enumerate() {
        if x.len() != 2 {
            return None;
        }
        b[i] = u8::from_str_radix(x, 16).ok()?;
    }
    (b != [0; 6] && b != [0xff; 6]).then_some(b)
}

/// Dirección de difusión de una red «192.168.0.115/24» → 192.168.0.255.
pub(crate) fn difusion(cidr: &str) -> Option<std::net::Ipv4Addr> {
    let (ip, pre) = cidr.split_once('/')?;
    let ip: std::net::Ipv4Addr = ip.parse().ok()?;
    let pre: u32 = pre.parse().ok().filter(|p| (8..=30).contains(p))?;
    let mascara = u32::MAX << (32 - pre);
    Some(std::net::Ipv4Addr::from(u32::from(ip) | !mascara))
}

/// Lo que mide el monitoreo: se guarda para poder encenderlo cuando esté apagado.
pub(crate) fn recordar(e: &Estado, id: i64, mac: &str, cidr: Option<&str>) {
    if id == 0 || mac_valida(mac).is_none() {
        return;
    }
    let dif = cidr.and_then(difusion).map(|d| d.to_string());
    let _ = e.0.datos.c().execute("UPDATE equipos SET mac=?1, difusion=COALESCE(?2, difusion) WHERE id=?3 AND (mac IS NULL OR mac<>?1 OR difusion IS NOT ?2)", params![mac.to_lowercase(), dif, id]);
}

pub(crate) fn paquete_magico(mac: [u8; 6]) -> Vec<u8> {
    let mut p = vec![0xffu8; 6];
    for _ in 0..16 {
        p.extend_from_slice(&mac);
    }
    p
}

pub(crate) fn despertar(mac: [u8; 6], dif: Option<&str>) -> Result<(), String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|x| x.to_string())?;
    s.set_broadcast(true).map_err(|x| x.to_string())?;
    let p = paquete_magico(mac);
    // Pruebas locales: CREWDECK_WOL_DESTINO=127.0.0.1:puerto manda el paquete solo ahí (sin difusión ni puertos de root).
    if let Some(d) = std::env::var("CREWDECK_WOL_DESTINO").ok().and_then(|d| d.parse::<std::net::SocketAddr>().ok()).filter(|d| d.ip().is_loopback()) {
        let mut enviado = false;
        for _ in 0..3 {
            enviado |= s.send_to(&p, d).is_ok();
        }
        return if enviado { Ok(()) } else { Err("No se pudo enviar el paquete de encendido".into()) };
    }
    let mut destinos = vec!["255.255.255.255".to_string()];
    if let Some(d) = dif {
        destinos.push(d.to_string());
    }
    let mut enviado = false;
    for d in &destinos {
        for puerto in [9, 7] {
            // Tres veces: es UDP y puede perderse.
            for _ in 0..3 {
                enviado |= s.send_to(&p, (d.as_str(), puerto)).is_ok();
            }
        }
    }
    if enviado { Ok(()) } else { Err("No se pudo enviar el paquete de encendido".into()) }
}

// ---------- Este servidor (root) ----------

/// El reloj de la placa que puede despertar al equipo (lo lee cualquiera; escribirlo, root con `rtcwake`).
pub(crate) const RTC: &str = "/sys/class/rtc/rtc0/wakealarm";
const MIN_DORMIR: i64 = 120;
const MAX_DORMIR: i64 = 8 * 86400;

/// `energia_dormir`: la hora de despertar llega del núcleo; solo un número entre 2 minutos y 8 días desde ahora.
pub(crate) fn validar_despertar(v: &Value, ahora: i64) -> Result<i64, String> {
    let t = v.as_i64().ok_or("La hora de despertar no es válida")?;
    if t < ahora + MIN_DORMIR || t > ahora + MAX_DORMIR {
        return Err("La hora de despertar debe estar entre 2 minutos y 8 días desde ahora".into());
    }
    Ok(t)
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    let que = match accion {
        "energia_reiniciar" => "reboot",
        "energia_apagar" => "poweroff",
        "energia_dormir" => {
            let t = validar_despertar(&a["despertar"], crate::datos::ahora())?;
            if !std::path::Path::new(RTC).exists() {
                return Err("Este equipo no tiene un reloj que pueda despertarlo".into());
            }
            // -m no: solo pone la alarma; el apagado va después, como el botón de Apagar.
            crate::ayudante::orden("rtcwake", &["-m", "no", "-t", &t.to_string()], None)?;
            "poweroff"
        }
        _ => return Err("acción desconocida".into()),
    };
    // Modo blindado: este reinicio lo pidió Crewdeck (no es «por fuera»).
    crate::guardia::marcar_reinicio();
    // Con unos segundos de margen para que la respuesta llegue a la web.
    let ok = std::process::Command::new("systemd-run").args(["--on-active=3", "--timer-property=AccuracySec=1s", "systemctl", que]).output().is_ok_and(|o| o.status.success());
    if !ok {
        std::process::Command::new("sh").args(["-c", &format!("sleep 3; systemctl {que}")]).spawn().map_err(|x| x.to_string())?;
    }
    Ok(json!({ "ok": true }))
}

// ---------- API ----------

fn datos_equipo(e: &Estado, id: i64) -> R<(String, String, Option<String>, Option<String>)> {
    if id == 0 {
        return Ok((crate::sistema::nombre_equipo(), String::new(), None, None));
    }
    e.0.datos
        .c()
        .query_row("SELECT nombre, usuario, mac, difusion FROM equipos WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(|_| error(StatusCode::NOT_FOUND, "Ese equipo no existe"))
}

pub(crate) fn anotar(e: &Estado, id: i64, nombre: &str, accion: &str, por: &str, ok: bool, detalle: &str) {
    let _ = e.0.datos.c().execute(
        "INSERT INTO energia_historial (momento,equipo,equipo_nombre,accion,por,ok,detalle) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![crate::datos::ahora(), id, nombre, accion, por, ok as i64, (!detalle.is_empty()).then_some(detalle)],
    );
    let que = match accion {
        "encender" => "encender",
        "reiniciar" => "reiniciar",
        "apagar" => "apagar",
        x => x,
    };
    let texto = format!("{nombre}: {que} (por {por}){}{}", if ok { "" } else { ", falló" }, if detalle.is_empty() { String::new() } else { format!(": {detalle}") });
    crate::bitacora::anotar(e, "energia", &texto, serde_json::json!({ "equipo": id }));
}

#[derive(Deserialize)]
pub struct Orden {
    accion: String,
    /// Reiniciar o apagar: el nombre del equipo, escrito a mano.
    #[serde(default)]
    confirmar: String,
}

pub async fn ordenar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Orden>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let (nombre, usuario, mac, dif) = datos_equipo(&e, id)?;
    let accion = p.accion.as_str();
    match accion {
        "encender" => {
            if id == 0 {
                return Err(error(StatusCode::BAD_REQUEST, "Este servidor ya está encendido"));
            }
            let Some(m) = mac.as_deref().and_then(mac_valida) else {
                return Err(error(StatusCode::CONFLICT, "Aún no sé la MAC de ese equipo: se aprende sola cuando responde, o escríbela en su ficha"));
            };
            let r = despertar(m, dif.as_deref());
            anotar(&e, id, &nombre, "encender", &yo.usuario, r.is_ok(), r.as_ref().err().map(String::as_str).unwrap_or(""));
            r.map_err(|x| error(StatusCode::INTERNAL_SERVER_ERROR, &x))?;
            // Hasta que arranque, no avisar de que no responde.
            silenciar(id, Some(Duration::from_secs(5 * 60)));
            return Ok(Json(json!({ "ok": true, "mensaje": "Enviado el aviso de encendido. Si el equipo tiene activado Wake-on-LAN en la BIOS, arrancará en un momento." })));
        }
        "reiniciar" | "apagar" => {}
        _ => return Err(error(StatusCode::BAD_REQUEST, "La acción debe ser encender, reiniciar o apagar")),
    }
    if !p.confirmar.trim().eq_ignore_ascii_case(&nombre) {
        return Err(error(StatusCode::PRECONDITION_REQUIRED, &format!("Para {accion}, escribe el nombre del equipo ({nombre})")));
    }
    let r = ejecutar_energia(&e, id, &usuario, accion).await;
    anotar(&e, id, &nombre, accion, &yo.usuario, r.is_ok(), r.as_ref().err().map(String::as_str).unwrap_or(""));
    r.map_err(|x| error(StatusCode::BAD_GATEWAY, &x))?;
    silenciar(id, if accion == "reiniciar" { Some(Duration::from_secs(10 * 60)) } else { None });
    let mensaje = if accion == "reiniciar" { format!("{nombre} se está reiniciando") } else { format!("{nombre} se está apagando") };
    crate::telegram::avisar_admins(&e, &format!("{mensaje} (lo pidió {})", yo.usuario));
    Ok(Json(json!({ "ok": true, "mensaje": mensaje })))
}

/// Reinicia o apaga un equipo (0 = este servidor). Sin confirmar ni anotar: eso lo hace quien llama.
pub(crate) async fn ejecutar_energia(e: &Estado, id: i64, usuario: &str, accion: &str) -> Result<(), String> {
    if id == 0 {
        return crate::ayudante::pedir(&format!("energia_{accion}"), json!({}), Duration::from_secs(20)).await.map(|_| ());
    }
    if crate::equipo_agente::es_agente(e, id) {
        return crate::equipo_agente::ordenar(id, accion, "", 30).await.map(|_| ());
    }
    let que = if accion == "reiniciar" { "reboot" } else { "poweroff" };
    let (codigo, salida) = crate::equipos::ejecutar(e, id, &format!("sudo -n /usr/bin/systemctl {que}"), 20).await;
    if let Some(l) = salida.lines().find(|l| l.trim_start().starts_with("sudo:")) {
        // Pide contraseña, no está en sudoers o no tiene permiso para systemctl.
        Err(format!(
            "El usuario {usuario} no puede {accion} sin contraseña ({}). Crewdeck puede darle ese permiso con «Arreglar».",
            l.trim()
        ))
    } else if codigo == 0 || codigo == 255 || codigo == -1 {
        // 255/-1: la conexión se cortó porque el equipo ya se está apagando.
        Ok(())
    } else {
        Err(salida.trim().lines().last().unwrap_or("falló").to_string())
    }
}

/// Apagado ordenado (UPS): apaga, anota, silencia y devuelve el resultado.
pub(crate) async fn apagar_por_ups(e: &Estado, id: i64) -> Result<(), String> {
    let (nombre, usuario, _, _) = datos_equipo(e, id).map_err(|x| x.1.clone())?;
    let r = ejecutar_energia(e, id, &usuario, "apagar").await;
    anotar(e, id, &nombre, "apagar", "UPS", r.is_ok(), r.as_ref().err().map(String::as_str).unwrap_or(""));
    if r.is_ok() {
        silenciar(id, None);
    }
    r
}

#[derive(Deserialize)]
pub struct NuevaMac {
    #[serde(default)]
    mac: String,
}

/// Escribir a mano la MAC (vacía = olvidarla).
pub async fn poner_mac(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<NuevaMac>) -> R<Json<Value>> {
    admin(&e, &h)?;
    datos_equipo(&e, id)?;
    let mac = p.mac.trim().to_lowercase();
    if !mac.is_empty() && mac_valida(&mac).is_none() {
        return Err(error(StatusCode::BAD_REQUEST, "La MAC se escribe así: aa:bb:cc:dd:ee:ff"));
    }
    let _ = e.0.datos.c().execute("UPDATE equipos SET mac=?1 WHERE id=?2", params![(!mac.is_empty()).then_some(&mac), id]);
    Ok(Json(json!({ "id": id, "mac": (!mac.is_empty()).then_some(mac) })))
}

#[derive(Deserialize)]
pub struct FiltroHistorial {
    #[serde(default)]
    equipo: Option<i64>,
    #[serde(default)]
    limite: Option<i64>,
}

pub async fn historial(State(e): State<Estado>, h: HeaderMap, Query(q): Query<FiltroHistorial>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let c = e.0.datos.c();
    let mut s = c
        .prepare("SELECT id,momento,equipo,equipo_nombre,accion,por,ok,detalle FROM energia_historial WHERE (?1 IS NULL OR equipo=?1) ORDER BY id DESC LIMIT ?2")
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer el historial"))?;
    let v: Vec<Value> = s
        .query_map(params![q.equipo, q.limite.unwrap_or(50).clamp(1, 200)], |r| {
            Ok(json!({ "id": r.get::<_, i64>(0)?, "momento": r.get::<_, i64>(1)?, "equipo": { "id": r.get::<_, i64>(2)?, "nombre": r.get::<_, String>(3)? },
                       "accion": r.get::<_, String>(4)?, "por": r.get::<_, String>(5)?, "ok": r.get::<_, i64>(6)? == 1, "detalle": r.get::<_, Option<String>>(7)? }))
        })
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    Ok(Json(json!({ "historial": v })))
}

// ---------- Horario de apagado y encendido (encargo 55b) ----------

/// «HH:MM» → (hora, minuto).
pub(crate) fn leer_hora(s: &str) -> Option<(u32, u32)> {
    let (h, m) = s.split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// Días de la semana (0 = domingo … 6 = sábado), sin repetir, ordenados: «12345».
pub(crate) fn leer_dias(v: &[i64]) -> Option<String> {
    let mut d: Vec<i64> = v.to_vec();
    d.sort_unstable();
    d.dedup();
    (!d.is_empty() && d.len() == v.len() && d.iter().all(|x| (0..=6).contains(x))).then(|| d.iter().map(|x| x.to_string()).collect())
}

/// El cron de una hora y unos días: «0 1 * * 1,2,3,4,5».
pub(crate) fn cron_de(hora: &str, dias: &str) -> Option<crate::tareas::Cron> {
    let (h, m) = leer_hora(hora)?;
    if dias.is_empty() || !dias.chars().all(|c| ('0'..='6').contains(&c)) {
        return None;
    }
    let lista: Vec<String> = dias.chars().map(String::from).collect();
    crate::tareas::Cron::leer(&format!("{m} {h} * * {}", lista.join(","))).ok()
}

/// Cuándo despertar a este servidor si se apaga ahora: el siguiente «encender» entre 2 minutos y 8 días.
pub(crate) fn despertar_tras(enc: &crate::tareas::Cron, ahora: i64, off: i64) -> Option<i64> {
    enc.proximas(ahora + MIN_DORMIR - 60, off, 1).into_iter().next().filter(|t| *t <= ahora + MAX_DORMIR)
}

#[derive(Clone, Debug)]
struct Horario {
    equipo: i64,
    apagar: Option<String>,
    dias_apagar: String,
    encender: Option<String>,
    dias_encender: String,
    activo: bool,
    ultimo_apagar: Option<i64>,
    ultimo_encender: Option<i64>,
}

fn horarios(e: &Estado, solo: Option<i64>) -> Vec<Horario> {
    let c = e.0.datos.c();
    let Ok(mut s) = c.prepare("SELECT equipo,apagar,dias_apagar,encender,dias_encender,activo,ultimo_apagar,ultimo_encender FROM energia_horarios WHERE ?1 IS NULL OR equipo=?1") else {
        return vec![];
    };
    s.query_map([solo], |r| {
        Ok(Horario {
            equipo: r.get(0)?,
            apagar: r.get(1)?,
            dias_apagar: r.get(2)?,
            encender: r.get(3)?,
            dias_encender: r.get(4)?,
            activo: r.get::<_, i64>(5)? != 0,
            ultimo_apagar: r.get(6)?,
            ultimo_encender: r.get(7)?,
        })
    })
    .map(|f| f.flatten().collect())
    .unwrap_or_default()
}

fn dias_json(d: &str) -> Value {
    json!(d.chars().filter_map(|c| c.to_digit(10)).collect::<Vec<_>>())
}

fn vista_horario(e: &Estado, id: i64, mac: bool) -> Value {
    let (ahora, off) = (crate::datos::ahora(), crate::tareas::desfase(e));
    let rtc = id == 0 && std::path::Path::new(RTC).exists();
    let h = horarios(e, Some(id)).into_iter().next();
    let prox = |hora: &Option<String>, dias: &str| hora.as_deref().and_then(|x| cron_de(x, dias)).and_then(|c| c.proximas(ahora, off, 1).into_iter().next());
    json!({
        "horario": h.as_ref().map(|h| json!({
            "apagar": h.apagar, "dias_apagar": dias_json(&h.dias_apagar),
            "encender": h.encender, "dias_encender": dias_json(&h.dias_encender), "activo": h.activo,
            "proximo_apagar": if h.activo { prox(&h.apagar, &h.dias_apagar) } else { None },
            "proximo_encender": if h.activo { prox(&h.encender, &h.dias_encender) } else { None },
        })),
        "este_servidor": id == 0,
        "rtc": rtc,
        "mac": mac,
        // Este servidor se enciende solo si tiene reloj; los demás, con su MAC.
        "puede_encender": if id == 0 { rtc } else { mac },
    })
}

pub async fn ver_horario(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let (_, _, mac, _) = datos_equipo(&e, id)?;
    Ok(Json(vista_horario(&e, id, mac.as_deref().and_then(mac_valida).is_some())))
}

#[derive(Deserialize)]
pub struct NuevoHorario {
    apagar: Option<String>,
    #[serde(default)]
    dias_apagar: Vec<i64>,
    encender: Option<String>,
    #[serde(default)]
    dias_encender: Vec<i64>,
    #[serde(default = "si")]
    activo: bool,
    #[serde(default)]
    mi_contrasena: String,
}
fn si() -> bool {
    true
}

/// Lo que se guarda: (apagar, días, encender, días). Valida sin tocar nada.
fn validar_horario(p: &NuevoHorario, id: i64, rtc: bool, mac: bool) -> Result<(Option<String>, String, Option<String>, String), String> {
    let una = |hora: &Option<String>, dias: &[i64], que: &str| -> Result<(Option<String>, String), String> {
        match hora.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
            None => Ok((None, String::new())),
            Some(x) => {
                let (h, m) = leer_hora(x).ok_or(format!("La hora de {que} debe ser HH:MM (por ejemplo 01:00)"))?;
                let d = leer_dias(dias).ok_or(format!("Elige al menos un día para {que}"))?;
                Ok((Some(format!("{h:02}:{m:02}")), d))
            }
        }
    };
    let (ap, da) = una(&p.apagar, &p.dias_apagar, "apagar")?;
    let (en, de) = una(&p.encender, &p.dias_encender, "encender")?;
    if ap.is_none() && en.is_none() {
        return Err("Pon al menos una hora: de apagar o de encender".into());
    }
    if en.is_some() {
        if id == 0 && !rtc {
            return Err("Este servidor no tiene un reloj que pueda despertarlo: solo se puede programar el apagado".into());
        }
        if id == 0 && ap.is_none() {
            return Err("Este servidor solo se puede encender solo si el horario también lo apaga".into());
        }
        if id != 0 && !mac {
            return Err("Aún no sé la MAC de ese equipo: sin ella no se puede encender por la red".into());
        }
    }
    if ap.is_some() && ap == en && da == de {
        return Err("Apagar y encender no pueden ser a la misma hora".into());
    }
    Ok((ap, da, en, de))
}

pub async fn poner_horario(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<NuevoHorario>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let (nombre, _, mac, _) = datos_equipo(&e, id)?;
    let mac = mac.as_deref().and_then(mac_valida).is_some();
    let rtc = id == 0 && std::path::Path::new(RTC).exists();
    let (ap, da, en, de) = validar_horario(&p, id, rtc, mac).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    e.0.datos
        .c()
        .execute(
            "INSERT INTO energia_horarios (equipo,apagar,dias_apagar,encender,dias_encender,activo,por,creado) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(equipo) DO UPDATE SET apagar=?2,dias_apagar=?3,encender=?4,dias_encender=?5,activo=?6,por=?7",
            params![id, ap, da, en, de, p.activo as i64, yo.usuario, crate::datos::ahora()],
        )
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar el horario"))?;
    let que = [ap.as_ref().map(|x| format!("apagar a las {x}")), en.as_ref().map(|x| format!("encender a las {x}"))].into_iter().flatten().collect::<Vec<_>>().join(" y ");
    crate::bitacora::anotar(&e, "energia", &format!("{} puso el horario de {nombre}: {que}{}", yo.usuario, if p.activo { "" } else { " (en pausa)" }), json!({ "equipo": id }));
    Ok(Json(vista_horario(&e, id, mac)))
}

pub async fn quitar_horario(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let (nombre, _, mac, _) = datos_equipo(&e, id)?;
    let n = e.0.datos.c().execute("DELETE FROM energia_horarios WHERE equipo=?1", [id]).unwrap_or(0);
    if n > 0 {
        crate::bitacora::anotar(&e, "energia", &format!("{} quitó el horario de {nombre}", yo.usuario), json!({ "equipo": id }));
    }
    Ok(Json(vista_horario(&e, id, mac.as_deref().and_then(mac_valida).is_some())))
}

/// Segundos locales → «lunes a las 08:00».
fn hora_local(t: i64) -> String {
    const DIAS: [&str; 7] = ["domingo", "lunes", "martes", "miércoles", "jueves", "viernes", "sábado"];
    let (d, x) = (t.div_euclid(86400), t.rem_euclid(86400));
    format!("{} a las {:02}:{:02}", DIAS[(d + 4).rem_euclid(7) as usize], x / 3600, x / 60 % 60)
}

async fn horario_apagar(e: &Estado, h: &Horario) {
    let Ok((nombre, usuario, _, _)) = datos_equipo(e, h.equipo) else { return };
    let r = if h.equipo == 0 {
        // Este servidor: si toca encender después, se pone la alarma del reloj antes de apagar.
        let off = crate::tareas::desfase(e);
        let despertar = h.encender.as_deref().and_then(|x| cron_de(x, &h.dias_encender)).and_then(|c| despertar_tras(&c, crate::datos::ahora(), off));
        let detalle = despertar.map(|t| format!("despierta el {}", hora_local(t + off))).unwrap_or_default();
        anotar(e, 0, &nombre, "apagar", "horario", true, &detalle);
        crate::telegram::avisar_admins(e, &format!("{nombre} se está apagando (horario){}", if detalle.is_empty() { String::new() } else { format!("; {detalle}") }));
        match despertar {
            Some(t) => crate::ayudante::pedir("energia_dormir", json!({ "despertar": t }), Duration::from_secs(20)).await.map(|_| ()),
            None => crate::ayudante::pedir("energia_apagar", json!({}), Duration::from_secs(20)).await.map(|_| ()),
        }
    } else {
        let r = ejecutar_energia(e, h.equipo, &usuario, "apagar").await;
        anotar(e, h.equipo, &nombre, "apagar", "horario", r.is_ok(), r.as_ref().err().map(String::as_str).unwrap_or(""));
        if r.is_ok() {
            silenciar(h.equipo, None);
            crate::telegram::avisar_admins(e, &format!("{nombre} se está apagando (horario)"));
        }
        return;
    };
    if let Err(m) = r {
        anotar(e, 0, &nombre, "apagar", "horario", false, &m);
    }
}

fn horario_encender(e: &Estado, h: &Horario) {
    let Ok((nombre, _, mac, dif)) = datos_equipo(e, h.equipo) else { return };
    let r = match mac.as_deref().and_then(mac_valida) {
        Some(m) => despertar(m, dif.as_deref()),
        None => Err("Aún no sé la MAC de ese equipo".into()),
    };
    anotar(e, h.equipo, &nombre, "encender", "horario", r.is_ok(), r.as_ref().err().map(String::as_str).unwrap_or(""));
    if r.is_ok() {
        silenciar(h.equipo, Some(Duration::from_secs(5 * 60)));
    }
}

fn revisar_horarios(e: &Estado, ahora: i64) {
    let minuto = ahora.div_euclid(60);
    let l = crate::tareas::local(minuto * 60 + crate::tareas::desfase(e));
    for h in horarios(e, None).into_iter().filter(|h| h.activo) {
        let toca = |hora: &Option<String>, dias: &str, ultimo: Option<i64>| ultimo != Some(minuto) && hora.as_deref().and_then(|x| cron_de(x, dias)).is_some_and(|c| c.toca(&l));
        // Este servidor se enciende con el reloj de la placa, no desde aquí.
        if h.equipo != 0 && toca(&h.encender, &h.dias_encender, h.ultimo_encender) {
            let _ = e.0.datos.c().execute("UPDATE energia_horarios SET ultimo_encender=?2 WHERE equipo=?1", params![h.equipo, minuto]);
            horario_encender(e, &h);
        }
        if toca(&h.apagar, &h.dias_apagar, h.ultimo_apagar) {
            let _ = e.0.datos.c().execute("UPDATE energia_horarios SET ultimo_apagar=?2 WHERE equipo=?1", params![h.equipo, minuto]);
            let (e2, h2) = (e.clone(), h.clone());
            tokio::spawn(async move { horario_apagar(&e2, &h2).await });
        }
    }
}

/// Cada minuto, en el segundo 2 (las tareas van en el 1).
pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        loop {
            let s = crate::datos::ahora().rem_euclid(60);
            tokio::time::sleep(Duration::from_secs((62 - s).rem_euclid(60).max(1) as u64)).await;
            revisar_horarios(&e, crate::datos::ahora());
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn horario_y_despertar() {
        assert_eq!(leer_hora("1:05"), Some((1, 5)));
        assert_eq!(leer_hora("23:59"), Some((23, 59)));
        for malo in ["24:00", "12:60", "12", "12:5", "a:00", "", "-1:00", "123:00"] {
            assert_eq!(leer_hora(malo), None, "{malo}");
        }
        assert_eq!(leer_dias(&[5, 1, 3]), Some("135".into()));
        assert_eq!(leer_dias(&[]), None);
        assert_eq!(leer_dias(&[1, 1]), None);
        assert_eq!(leer_dias(&[7]), None);
        assert!(cron_de("01:00", "12345").is_some() && cron_de("01:00", "").is_none() && cron_de("01:00", "7").is_none());
        // 2026-12-21 (lunes) 00:30 UTC, sin desfase: encender a las 08:00 de lunes a viernes → hoy 08:00.
        let lunes = 1_797_811_200 + 1800;
        let c = cron_de("08:00", "12345").unwrap();
        assert_eq!(despertar_tras(&c, lunes, 0), Some(1_797_811_200 + 8 * 3600));
        // Desde el viernes a las 9:00, el siguiente es el lunes.
        let viernes = 1_797_811_200 + 4 * 86400 + 9 * 3600;
        assert_eq!(despertar_tras(&c, viernes, 0), Some(1_797_811_200 + 7 * 86400 + 8 * 3600));
        // Con desfase (UTC-7): las 08:00 locales son las 15:00 UTC.
        assert_eq!(despertar_tras(&c, lunes, -7 * 3600), Some(1_797_811_200 + 15 * 3600));
        // A menos de 2 minutos del encendido de hoy: el de mañana.
        let casi = 1_797_811_200 + 8 * 3600 - 60;
        assert_eq!(despertar_tras(&c, casi, 0), Some(1_797_811_200 + 86400 + 8 * 3600));
    }

    #[test]
    fn hora_en_palabras() {
        assert_eq!(hora_local(1_797_811_200 + 8 * 3600 + 5 * 60), "lunes a las 08:05");
    }

    #[test]
    fn validar_lo_que_llega_a_root() {
        let ahora = 1_000_000;
        assert_eq!(validar_despertar(&json!(ahora + 3600), ahora), Ok(ahora + 3600));
        for malo in [json!(ahora + 60), json!(ahora + 9 * 86400), json!(-5), json!("1000000"), json!(null), json!(1.5)] {
            assert!(validar_despertar(&malo, ahora).is_err(), "{malo}");
        }
        assert!(atender_root("energia_dormir", &json!({ "despertar": "mañana" })).is_err());
        assert!(atender_root("energia_otra", &json!({})).is_err());
    }

    #[test]
    fn validar_horario_de_la_api() {
        let p = |ap: Option<&str>, en: Option<&str>| NuevoHorario { apagar: ap.map(String::from), dias_apagar: vec![1, 2, 3, 4, 5], encender: en.map(String::from), dias_encender: vec![1, 2, 3, 4, 5], activo: true, mi_contrasena: String::new() };
        assert_eq!(validar_horario(&p(Some("1:00"), Some("08:00")), 0, true, false).unwrap().0.as_deref(), Some("01:00"));
        assert!(validar_horario(&p(None, None), 3, false, true).is_err());
        assert!(validar_horario(&p(Some("01:00"), Some("08:00")), 0, false, false).unwrap_err().contains("reloj"));
        assert!(validar_horario(&p(None, Some("08:00")), 0, true, false).unwrap_err().contains("también lo apaga"));
        assert!(validar_horario(&p(Some("01:00"), Some("08:00")), 3, false, false).unwrap_err().contains("MAC"));
        assert!(validar_horario(&p(Some("01:00"), None), 3, false, false).is_ok());
        assert!(validar_horario(&p(Some("01:00"), Some("1:00")), 3, false, true).is_err());
        assert!(validar_horario(&p(Some("25:00"), None), 3, false, true).is_err());
    }

    #[test]
    fn mac_y_difusion() {
        assert_eq!(mac_valida("84:47:09:04:BC:9F"), Some([0x84, 0x47, 0x09, 0x04, 0xbc, 0x9f]));
        assert!(mac_valida("84-47-09-04-bc-9f").is_some());
        assert!(mac_valida("00:00:00:00:00:00").is_none() && mac_valida("84:47:09:04:bc").is_none() && mac_valida("zz:47:09:04:bc:9f").is_none());
        assert_eq!(difusion("192.168.0.115/24").map(|d| d.to_string()).as_deref(), Some("192.168.0.255"));
        assert_eq!(difusion("10.1.2.3/16").map(|d| d.to_string()).as_deref(), Some("10.1.255.255"));
        assert!(difusion("10.1.2.3/32").is_none() && difusion("hola").is_none());
        let p = paquete_magico([1, 2, 3, 4, 5, 6]);
        assert_eq!(p.len(), 102);
        assert_eq!(&p[..6], &[0xff; 6]);
        assert_eq!(&p[96..], &[1, 2, 3, 4, 5, 6]);
    }
}
