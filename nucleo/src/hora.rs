//! Fecha y hora del servidor (Ajustes → Fecha y hora): zona horaria, hora automática por internet (NTP) y poner la
//! fecha y la hora a mano. Leer lo hace el núcleo (`timedatectl show`, sin permisos); cambiar, el ayudante (root),
//! con la contraseña de quien lo pide. Al cambiar la zona se reinicia cron (lee la zona al arrancar) y, unos segundos
//! después, el propio Crewdeck (la hora local de sus tareas también se lee al arrancar).

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::process::Stdio;
use std::time::Duration;

/// Nombre de zona IANA con forma válida (`America/Mexico_City`, `UTC`, `Etc/GMT+7`); que exista lo dice `timedatectl`.
fn zona_valida(z: &str) -> bool {
    !z.is_empty()
        && z.len() <= 64
        && !z.starts_with('/')
        && !z.contains("..")
        && z.chars().all(|c| c.is_ascii_alphanumeric() || "/_+-".contains(c))
}

/// `AAAA-MM-DDTHH:MM[:SS]` (lo que da un `<input type="datetime-local">`) → `AAAA-MM-DD HH:MM:SS` para timedatectl.
fn fecha_valida(f: &str) -> Option<String> {
    let f = f.trim().replace('T', " ");
    let (d, t) = f.split_once(' ')?;
    let dp: Vec<u32> = d.split('-').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let mut tp: Vec<u32> = t.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    if dp.len() != 3 || !(2..=3).contains(&tp.len()) {
        return None;
    }
    if tp.len() == 2 {
        tp.push(0);
    }
    let (a, m, di, h, mi, s) = (dp[0], dp[1], dp[2], tp[0], tp[1], tp[2]);
    let dias = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if a % 4 == 0 && (a % 100 != 0 || a % 400 == 0) => 29,
        2 => 28,
        _ => return None,
    };
    ((2020..=2100).contains(&a) && (1..=dias).contains(&di) && h < 24 && mi < 60 && s < 60).then(|| format!("{a:04}-{m:02}-{di:02} {h:02}:{mi:02}:{s:02}"))
}

fn propiedades(s: &str) -> std::collections::HashMap<String, String> {
    s.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

async fn timedatectl(args: &[&str]) -> Option<String> {
    let o = tokio::process::Command::new("timedatectl").args(args).env("LANG", "C").stdin(Stdio::null()).output().await.ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).to_string())
}

pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let p = propiedades(&timedatectl(&["show"]).await.ok_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "No se pudo leer la hora del sistema (timedatectl)"))?);
    let zonas: Vec<String> = timedatectl(&["list-timezones"]).await.unwrap_or_default().lines().map(String::from).collect();
    let ahora = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    Ok(Json(json!({
        "zona": p.get("Timezone").cloned().unwrap_or_default(),
        "ntp": p.get("NTP").map(|x| x == "yes"),
        "sincronizada": p.get("NTPSynchronized").map(|x| x == "yes"),
        "puede_ntp": p.get("CanNTP").map(|x| x == "yes"),
        "rtc_local": p.get("LocalRTC").map(|x| x == "yes"),
        "ahora": ahora,
        "desfase": crate::tareas::desfase(&e),
        "zonas": zonas,
    })))
}

#[derive(Deserialize)]
pub struct Cambio {
    #[serde(default)]
    zona: Option<String>,
    #[serde(default)]
    ntp: Option<bool>,
    #[serde(default)]
    fecha: Option<String>,
    mi_contrasena: String,
}

pub async fn cambiar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if let Some(z) = p.zona.as_deref() {
        if !zona_valida(z) {
            return Err(error(StatusCode::BAD_REQUEST, "Zona horaria no válida"));
        }
    }
    let fecha = match p.fecha.as_deref().filter(|f| !f.trim().is_empty()) {
        Some(f) => Some(fecha_valida(f).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Fecha u hora no válida"))?),
        None => None,
    };
    if fecha.is_some() && p.ntp == Some(true) {
        return Err(error(StatusCode::BAD_REQUEST, "Para poner la hora a mano, apaga la hora automática"));
    }
    if p.zona.is_none() && p.ntp.is_none() && fecha.is_none() {
        return Err(error(StatusCode::BAD_REQUEST, "No hay nada que cambiar"));
    }
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    // El ayudante vuelve a comprobar la contraseña (no se fía del núcleo: cambiar la hora afecta a los códigos 2FA,
    // los certificados y las fechas del historial de seguridad).
    let r = crate::ayudante::pedir("hora_cambiar", json!({ "zona": p.zona, "ntp": p.ntp, "fecha": fecha, "usuario": yo.usuario, "contrasena": p.mi_contrasena, "admins": crate::portero::admins_de(&e) }), Duration::from_secs(30))
        .await
        .map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} cambió la fecha y hora del servidor{}", yo.usuario, p.zona.as_deref().map(|z| format!(" (zona {z})")).unwrap_or_default()), json!({ "ruta": "ajustes" }));
    Ok(Json(r))
}

/// Raíz (ayudante). La zona debe estar en `timedatectl list-timezones`; la hora a mano solo con NTP apagado.
pub(crate) fn cambiar_root(a: &Value) -> Result<Value, String> {
    use crate::ayudante::orden;
    let antes = propiedades(&orden("timedatectl", &["show"], None).unwrap_or_default());
    let mut reiniciar = false;
    if let Some(z) = a["zona"].as_str() {
        if !zona_valida(z) || !orden("timedatectl", &["list-timezones"], None)?.lines().any(|l| l == z) {
            return Err("Esa zona horaria no existe en este sistema".into());
        }
        if antes.get("Timezone").map(String::as_str) != Some(z) {
            orden("timedatectl", &["set-timezone", z], None)?;
            reiniciar = true;
        }
    }
    if let Some(n) = a["ntp"].as_bool() {
        orden("timedatectl", &["set-ntp", if n { "true" } else { "false" }], None)?;
    }
    if let Some(f) = a["fecha"].as_str() {
        let f = fecha_valida(f).ok_or("Fecha u hora no válida")?;
        let ahora = propiedades(&orden("timedatectl", &["show"], None).unwrap_or_default());
        if ahora.get("NTP").map(String::as_str) == Some("yes") {
            return Err("Para poner la hora a mano, apaga la hora automática".into());
        }
        orden("timedatectl", &["set-time", &f], None)?;
    }
    if reiniciar {
        // cron lee la zona al arrancar (Debian/Ubuntu: cron; otras: crond). Si no está, no pasa nada.
        let _ = orden("systemctl", &["try-restart", "cron.service", "crond.service"], None);
        // Crewdeck también: dentro de unos segundos, para que esta respuesta llegue antes.
        let _ = orden("systemd-run", &["--on-active=3", "--unit=crewdeck-reinicio-hora", "--collect", "systemctl", "restart", "crewdeck.service"], None);
    }
    let p = propiedades(&orden("timedatectl", &["show"], None).unwrap_or_default());
    Ok(json!({ "zona": p.get("Timezone"), "ntp": p.get("NTP").map(|x| x == "yes"), "reinicia": reiniciar }))
}

#[cfg(test)]
mod pruebas {
    use super::*;
    #[test]
    fn zonas() {
        assert!(zona_valida("America/Mexico_City") && zona_valida("UTC") && zona_valida("Etc/GMT+7") && zona_valida("America/Argentina/Buenos_Aires"));
        assert!(!zona_valida("") && !zona_valida("../etc/passwd") && !zona_valida("/etc/x") && !zona_valida("a b") && !zona_valida("x;rm"));
    }
    #[test]
    fn fechas() {
        assert_eq!(fecha_valida("2026-12-31T12:05").as_deref(), Some("2026-12-31 12:05:00"));
        assert_eq!(fecha_valida("2028-02-29 23:59:59").as_deref(), Some("2028-02-29 23:59:59"));
        assert_eq!(fecha_valida("2027-02-29T10:00"), None);
        assert_eq!(fecha_valida("2026-13-01T10:00"), None);
        assert_eq!(fecha_valida("1999-01-01T10:00"), None);
        assert_eq!(fecha_valida("2026-01-01T24:00"), None);
        assert_eq!(fecha_valida("ayer"), None);
    }
}
