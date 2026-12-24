//! Fase 4, M5: UPS por NUT (DISENO §5.6). Lee uno o varios UPS con `upsc` (conectados a este servidor
//! o publicados por otro equipo con NUT, p. ej. un NAS), avisa si se va la luz y, si se activa,
//! apaga en orden los equipos elegidos cuando baja la batería (una vez por corte; este servidor, al final).

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::Duration;

const CADA: Duration = Duration::from_secs(15);
const AJUSTE: &str = "ups";

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Apagar {
    #[serde(default)]
    pub activo: bool,
    /// Apagar cuando la batería baje de este % (o cuando el UPS diga «batería baja»).
    #[serde(default = "treinta")]
    pub bateria: u8,
    /// Además, apagar tras estos minutos con batería (0 = no).
    #[serde(default)]
    pub minutos: u32,
    /// Equipos a apagar, en orden.
    #[serde(default)]
    pub equipos: Vec<i64>,
    /// Apagar también este servidor, al final.
    #[serde(default)]
    pub este_servidor: bool,
}
fn treinta() -> u8 {
    30
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Config {
    /// «nombre@equipo[:puerto]», p. ej. «ups@localhost» o «ups@192.168.0.50».
    #[serde(default)]
    pub fuentes: Vec<String>,
    #[serde(default)]
    pub apagar: Apagar,
}

#[derive(Clone, Default)]
struct Seguimiento {
    datos: HashMap<String, String>,
    error: Option<String>,
    fallos: u32,
    en_bateria_desde: Option<i64>,
    apagado_hecho: bool,
    medido: i64,
}

/// Tras arrancar, unos minutos sin apagados automáticos: si el equipo arranca con el UPS aún en batería,
/// que no entre en un bucle de encender y apagar sin dar tiempo a nadie a intervenir.
const GRACIA: Duration = Duration::from_secs(120);
static ARRANQUE: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

static ESTADO: Mutex<Option<HashMap<String, Seguimiento>>> = Mutex::new(None);

fn con<X>(f: impl FnOnce(&mut HashMap<String, Seguimiento>) -> X) -> X {
    let mut g = ESTADO.lock().unwrap_or_else(|x| x.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

pub(crate) fn fuente_valida(f: &str) -> bool {
    let Some((n, h)) = f.split_once('@') else { return false };
    !n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        && !h.is_empty() && h.len() <= 128 && !h.starts_with('-') && h.chars().all(|c| c.is_ascii_alphanumeric() || "_.-:[]".contains(c))
}

fn config(e: &Estado) -> Config {
    e.0.datos.ajuste(AJUSTE).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub(crate) fn analizar(t: &str) -> HashMap<String, String> {
    t.lines().filter_map(|l| l.split_once(": ")).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect()
}

/// (red, en batería, batería baja) según `ups.status` («OL», «OB DISCHRG», «OB LB»…).
pub(crate) fn estado(d: &HashMap<String, String>) -> (bool, bool, bool) {
    let s: Vec<&str> = d.get("ups.status").map(|s| s.split_whitespace().collect()).unwrap_or_default();
    (s.contains(&"OL"), s.contains(&"OB"), s.contains(&"LB"))
}

fn num(d: &HashMap<String, String>, k: &str) -> Option<f64> {
    d.get(k).and_then(|v| v.parse().ok())
}

/// ¿Toca el apagado ordenado?
pub(crate) fn toca_apagar(a: &Apagar, d: &HashMap<String, String>, en_bateria_s: i64) -> bool {
    let (_, bateria, baja) = estado(d);
    a.activo && bateria && (baja || num(d, "battery.charge").is_some_and(|c| c <= a.bateria as f64) || (a.minutos > 0 && en_bateria_s >= a.minutos as i64 * 60))
}

async fn leer(f: &str) -> Result<HashMap<String, String>, String> {
    let o = tokio::time::timeout(Duration::from_secs(10), tokio::process::Command::new("upsc").arg(f).kill_on_drop(true).output())
        .await
        .map_err(|_| "no respondió a tiempo".to_string())?
        .map_err(|_| "falta upsc (paquete nut-client)".to_string())?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().trim_start_matches("Error: ").to_string());
    }
    let d = analizar(&String::from_utf8_lossy(&o.stdout));
    if d.contains_key("ups.status") { Ok(d) } else { Err("el UPS no dio su estado".into()) }
}

pub fn al_arrancar(e: Estado) {
    ARRANQUE.get_or_init(std::time::Instant::now);
    tokio::spawn(async move {
        loop {
            let c = config(&e);
            con(|m| m.retain(|k, _| c.fuentes.contains(k)));
            for f in &c.fuentes {
                let r = leer(f).await;
                revisar(&e, &c, f, r).await;
            }
            tokio::time::sleep(CADA).await;
        }
    });
}

async fn revisar(e: &Estado, c: &Config, f: &str, r: Result<HashMap<String, String>, String>) {
    let ahora = crate::datos::ahora();
    let equipo = crate::sistema::nombre_equipo();
    let mut s = con(|m| m.get(f).cloned()).unwrap_or_default();
    s.medido = ahora;
    match r {
        Err(x) => {
            s.fallos += 1;
            s.error = Some(x.clone());
            // Tres lecturas seguidas sin datos (45 s): aviso.
            if s.fallos == 3 {
                crate::monitoreo::aviso_externo(e, 0, &equipo, &format!("ups:{f}:sin_datos"), true, &format!("no puedo leer el UPS {f} ({x})"), &format!("vuelvo a leer el UPS {f}"));
            }
        }
        Ok(d) => {
            if s.fallos >= 3 {
                crate::monitoreo::aviso_externo(e, 0, &equipo, &format!("ups:{f}:sin_datos"), false, "", &format!("vuelvo a leer el UPS {f}"));
            }
            s.fallos = 0;
            s.error = None;
            let (_, bateria, _) = estado(&d);
            let carga = num(&d, "battery.charge").map(|c| format!(" al {c:.0} %")).unwrap_or_default();
            let autonomia = num(&d, "battery.runtime").map(|r| format!(", unos {:.0} min", r / 60.0)).unwrap_or_default();
            if bateria {
                s.en_bateria_desde.get_or_insert(ahora);
            } else {
                s.en_bateria_desde = None;
                s.apagado_hecho = false;
            }
            crate::monitoreo::aviso_externo(e, 0, &equipo, &format!("ups:{f}:luz"), bateria, &format!("se fue la luz: el UPS {f} va con batería{carga}{autonomia}"), &format!("volvió la luz (UPS {f}{carga})"));
            let en_bateria = s.en_bateria_desde.map_or(0, |d| ahora - d);
            let en_gracia = ARRANQUE.get().is_some_and(|a| a.elapsed() < GRACIA);
            if !s.apagado_hecho && !en_gracia && toca_apagar(&c.apagar, &d, en_bateria) {
                s.apagado_hecho = true;
                let e = e.clone();
                let a = c.apagar.clone();
                let texto = format!("Batería del UPS {f}{carga}: apago en orden los equipos elegidos");
                tokio::spawn(async move { apagar_en_orden(&e, &a, &texto).await });
            }
            s.datos = d;
        }
    }
    con(|m| m.insert(f.to_string(), s));
}

async fn apagar_en_orden(e: &Estado, a: &Apagar, texto: &str) {
    crate::telegram::avisar_admins(e, texto);
    let mut resumen = vec![];
    for id in &a.equipos {
        let r = crate::energia::apagar_por_ups(e, *id).await;
        resumen.push(format!("{}: {}", id, if let Err(x) = &r { x.lines().next().unwrap_or("falló").to_string() } else { "apagando".into() }));
    }
    if a.este_servidor {
        crate::telegram::avisar_admins(e, &format!("Apago este servidor al final. {}", resumen.join("; ")));
        // Que dé tiempo a mandar el aviso.
        tokio::time::sleep(Duration::from_secs(5)).await;
        let _ = crate::energia::apagar_por_ups(e, 0).await;
    } else if !resumen.is_empty() {
        crate::telegram::avisar_admins(e, &format!("Apagado ordenado: {}", resumen.join("; ")));
    }
}

// ---------- API ----------

fn vista(f: &str, s: Option<&Seguimiento>) -> Value {
    let Some(s) = s else { return json!({ "fuente": f, "responde": null }) };
    let d = &s.datos;
    let (red, bateria, baja) = estado(d);
    let estado = if s.error.is_some() { "sin_datos" } else if baja { "bateria_baja" } else if bateria { "bateria" } else if red { "red" } else { "desconocido" };
    json!({
        "fuente": f, "responde": s.error.is_none(), "error": s.error, "medido": s.medido, "estado": estado, "estado_texto": d.get("ups.status"),
        "carga": num(d, "battery.charge"), "autonomia_s": num(d, "battery.runtime"), "consumo_pct": num(d, "ups.load"),
        "voltaje": num(d, "input.voltage"), "modelo": d.get("ups.model").or(d.get("device.model")), "marca": d.get("ups.mfr").or(d.get("device.mfr")),
        "en_bateria_desde": s.en_bateria_desde, "apagado_hecho": s.apagado_hecho,
    })
}

pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let c = config(&e);
    let upsc = tokio::process::Command::new("upsc").arg("-V").output().await.is_ok();
    let ups: Vec<Value> = con(|m| c.fuentes.iter().map(|f| vista(f, m.get(f))).collect());
    Ok(Json(json!({ "upsc": upsc, "cada": CADA.as_secs(), "fuentes": c.fuentes, "apagar": c.apagar, "ups": ups })))
}

#[derive(Deserialize)]
pub struct Cambio {
    fuentes: Vec<String>,
    apagar: Apagar,
    mi_contrasena: String,
}

pub async fn poner(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let mut fuentes: Vec<String> = p.fuentes.iter().map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect();
    fuentes.dedup();
    if fuentes.len() > 8 || fuentes.iter().any(|f| !fuente_valida(f)) {
        return Err(error(StatusCode::BAD_REQUEST, "Cada UPS se escribe así: nombre@equipo (p. ej. ups@localhost o ups@192.168.0.50), hasta 8"));
    }
    let a = p.apagar;
    if !(5..=95).contains(&a.bateria) || a.minutos > 240 {
        return Err(error(StatusCode::BAD_REQUEST, "La batería va del 5 al 95 % y los minutos, de 0 a 240"));
    }
    let existen: Vec<i64> = crate::equipos::todos(&e).into_iter().filter(|x| !x.2).map(|x| x.0).collect();
    if a.equipos.iter().any(|x| !existen.contains(x)) {
        return Err(error(StatusCode::BAD_REQUEST, "Alguno de esos equipos no existe (este servidor va con «este_servidor»)"));
    }
    if a.activo && a.equipos.is_empty() && !a.este_servidor {
        return Err(error(StatusCode::BAD_REQUEST, "Elige qué equipos apagar"));
    }
    let mut equipos = vec![];
    for x in a.equipos {
        if !equipos.contains(&x) {
            equipos.push(x);
        }
    }
    for vieja in config(&e).fuentes.iter().filter(|f| !fuentes.contains(f)) {
        crate::monitoreo::cerrar_por_prefijo(&e, 0, &format!("ups:{vieja}:"));
    }
    let c = Config { fuentes, apagar: Apagar { equipos, ..a } };
    let _ = e.0.datos.poner_ajuste(AJUSTE, &serde_json::to_string(&c).unwrap_or_default());
    ver(State(e), h).await
}

#[derive(Deserialize)]
pub struct Buscar {
    #[serde(default)]
    equipo: String,
}

/// UPS que publica un equipo con NUT (`upsc -l`): por defecto, este servidor.
pub async fn buscar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Buscar>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let host = if p.equipo.trim().is_empty() { "localhost".to_string() } else { p.equipo.trim().to_string() };
    if !fuente_valida(&format!("x@{host}")) {
        return Err(error(StatusCode::BAD_REQUEST, "Dirección no válida"));
    }
    let o = tokio::time::timeout(Duration::from_secs(10), tokio::process::Command::new("upsc").args(["-l", &host]).kill_on_drop(true).output())
        .await
        .map_err(|_| error(StatusCode::GATEWAY_TIMEOUT, "Ese equipo no respondió"))?
        .map_err(|_| error(StatusCode::CONFLICT, "Falta upsc (paquete nut-client): reinstala Crewdeck"))?;
    if !o.status.success() {
        let m = String::from_utf8_lossy(&o.stderr).trim().trim_start_matches("Error: ").to_string();
        return Err(error(StatusCode::BAD_GATEWAY, &format!("No encontré NUT en {host}: {m}")));
    }
    let v: Vec<String> = String::from_utf8_lossy(&o.stdout).lines().map(|l| format!("{}@{host}", l.trim())).filter(|f| fuente_valida(f)).collect();
    Ok(Json(json!({ "equipo": host, "ups": v })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ups() {
        assert!(fuente_valida("ups@localhost") && fuente_valida("apc-1@192.168.0.50:3493") && fuente_valida("ups@[::1]"));
        assert!(!fuente_valida("ups") && !fuente_valida("@x") && !fuente_valida("u p@x") && !fuente_valida("ups@-x") && !fuente_valida("ups@x;rm"));
        let d = analizar("battery.charge: 25\nbattery.runtime: 600\nups.status: OB DISCHRG\nups.load: 40\nInit SSL without certificate database\n");
        assert_eq!(estado(&d), (false, true, false));
        let mut a = Apagar { activo: true, bateria: 30, ..Default::default() };
        assert!(toca_apagar(&a, &d, 10));
        a.bateria = 20;
        assert!(!toca_apagar(&a, &d, 10));
        a.minutos = 5;
        assert!(toca_apagar(&a, &d, 301) && !toca_apagar(&a, &d, 299));
        let baja = analizar("ups.status: OB LB\nbattery.charge: 60\n");
        assert!(toca_apagar(&Apagar { activo: true, bateria: 10, ..Default::default() }, &baja, 0));
        let red = analizar("ups.status: OL CHRG\nbattery.charge: 5\n");
        assert!(!toca_apagar(&a, &red, 0));
        a.activo = false;
        assert!(!toca_apagar(&a, &baja, 999));
    }
}
