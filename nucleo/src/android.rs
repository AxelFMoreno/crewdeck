//! Equipos Android por ADB (Plan de la fase 5, «Android, parte 1», A2): encontrar teléfonos y tablets (USB o
//! «Depuración inalámbrica» de Android 11+), emparejar con su código de 6 números, instalar la app de Crewdeck y dejarla
//! vinculada sola (código de un solo uso por los extras del intent). ADB solo hace falta para instalar: después la app
//! habla con Crewdeck como cualquier agente de equipo y se recomienda apagar la depuración.
//!
//! El adb de Crewdeck usa su propio puerto (5137) y sus llaves en `datos/android`, para no chocar con otro adb del equipo.

use crate::api::{admin, error, Estado, R};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const PAQUETE: &str = "app.crewdeck";
const PUERTO_ADB: &str = "5137";
/// De dónde se baja la app si no está en `datos/android` (como el instalador, con su suma). Por HTTP solo se baja si
/// la dirección se configuró a propósito con `CREWDECK_APK_URL` (p. ej. el Forgejo de la red de casa); si no, solo HTTPS.
/// Pendiente (auditoría 2026-12): publicar el APK en un origen HTTPS y fijar aquí esa dirección.
const URL_APK: &str = "https://github.com/AxelFMoreno/crewdeck/releases/latest/download/crewdeck-android.apk";
/// Suma sha256 del APK fijada al compilar (`CREWDECK_APK_SHA256=… cargo build`). Si está, manda sobre la que se baja.
const SUMA_APK: Option<&str> = option_env!("CREWDECK_APK_SHA256");

/// (dirección del APK, se permite http). http solo con la dirección configurada a propósito en el entorno.
fn origen_apk() -> (String, bool) {
    match std::env::var("CREWDECK_APK_URL").map(|u| u.trim().to_string()) {
        Ok(u) if u.starts_with("https://") || u.starts_with("http://") => (u, true),
        _ => (URL_APK.to_string(), false),
    }
}

/// La suma compilada, si es válida (64 hex).
fn suma_fijada() -> Option<String> {
    SUMA_APK.map(|s| s.trim().to_lowercase()).filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
}

fn dir(e: &Estado) -> std::path::PathBuf {
    e.0.config.datos.join("android")
}

async fn adb(e: &Estado, args: &[&str], entrada: Option<&str>, segundos: u64) -> Result<String, String> {
    let d = dir(e);
    let _ = std::fs::create_dir_all(&d);
    let mut c = tokio::process::Command::new("adb");
    c.args(args)
        .env("HOME", &d)
        .env("ANDROID_ADB_SERVER_PORT", PUERTO_ADB)
        .stdin(if entrada.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut h = c.spawn().map_err(|_| "Falta adb en este equipo (paquete «adb»; el instalador lo pone)".to_string())?;
    if let (Some(t), Some(mut si)) = (entrada, h.stdin.take()) {
        let _ = si.write_all(format!("{t}\n").as_bytes()).await;
    }
    match tokio::time::timeout(Duration::from_secs(segundos), h.wait_with_output()).await {
        Ok(Ok(o)) => {
            let s = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string();
            if o.status.success() { Ok(s) } else { Err(s.lines().last().unwrap_or("adb falló").to_string()) }
        }
        Ok(Err(x)) => Err(x.to_string()),
        Err(_) => Err("adb tardó demasiado".into()),
    }
}

fn serial_valido(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c))
}

fn ip_de_casa(h: &str) -> Option<std::net::Ipv4Addr> {
    h.trim().parse::<std::net::Ipv4Addr>().ok().filter(|ip| ip.is_private())
}

// ---------- Lectura de lo que dice adb ----------

/// `adb devices -l` → [(serial, estado, modelo, vía)]
fn analizar_dispositivos(t: &str) -> Vec<Value> {
    t.lines()
        .skip_while(|l| !l.starts_with("List of devices"))
        .skip(1)
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            let serial = p.next()?;
            let estado = p.next()?;
            let resto: Vec<&str> = p.collect();
            let campo = |k: &str| resto.iter().find_map(|x| x.strip_prefix(k)).map(|v| v.replace('_', " "));
            let via = if resto.iter().any(|x| x.starts_with("usb:")) { "usb" } else { "wifi" };
            serial_valido(serial).then(|| json!({ "serial": serial, "estado": estado, "modelo": campo("model:"), "via": via }))
        })
        .collect()
}

/// `adb mdns services` → (emparejar, conectar): [{nombre, host, puerto}]
fn analizar_mdns(t: &str) -> (Vec<Value>, Vec<Value>) {
    let (mut emp, mut con) = (vec![], vec![]);
    for l in t.lines() {
        let p: Vec<&str> = l.split_whitespace().collect();
        if p.len() < 3 {
            continue;
        }
        let Some((h, pu)) = p[2].rsplit_once(':') else { continue };
        let (Some(ip), Ok(puerto)) = (ip_de_casa(h), pu.parse::<u16>()) else { continue };
        let v = json!({ "nombre": p[0], "host": ip.to_string(), "puerto": puerto });
        if p[1].starts_with("_adb-tls-pairing") {
            emp.push(v);
        } else if p[1].starts_with("_adb-tls-connect") {
            con.push(v);
        }
    }
    (emp, con)
}

pub async fn encontrados(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let disp = match adb(&e, &["devices", "-l"], None, 15).await {
        Ok(t) => analizar_dispositivos(&t),
        Err(m) if m.starts_with("Falta adb") => return Ok(Json(json!({ "adb": false, "error": m, "dispositivos": [], "emparejar": [], "conectar": [] }))),
        Err(_) => vec![],
    };
    let (emp, con) = adb(&e, &["mdns", "services"], None, 10).await.map(|t| analizar_mdns(&t)).unwrap_or_default();
    Ok(Json(json!({ "adb": true, "dispositivos": disp, "emparejar": emp, "conectar": con })))
}

#[derive(Deserialize)]
pub struct Emparejar {
    host: String,
    puerto: u16,
    codigo: String,
}

/// «Emparejar dispositivo con código de sincronización» de Android 11+: la IP, el puerto y el código salen en el teléfono.
pub async fn emparejar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Emparejar>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let ip = ip_de_casa(&p.host).ok_or_else(|| error(StatusCode::BAD_REQUEST, "La dirección del teléfono debe ser de la red de casa"))?;
    let c = p.codigo.trim();
    if c.len() != 6 || !c.chars().all(|x| x.is_ascii_digit()) {
        return Err(error(StatusCode::BAD_REQUEST, "El código son 6 números (sale en el teléfono)"));
    }
    // El código va por la entrada estándar: no se ve en la lista de procesos.
    let r = adb(&e, &["pair", &format!("{ip}:{}", p.puerto)], Some(c), 30).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("No se pudo emparejar: {m}")))?;
    if !r.contains("Successfully paired") {
        return Err(error(StatusCode::FORBIDDEN, "El teléfono no aceptó el código: revisa los números o vuelve a abrir «Emparejar con código»"));
    }
    // Y se conecta con el puerto de conexión que anuncia (es otro).
    tokio::time::sleep(Duration::from_secs(2)).await;
    let conectado = conectar_a(&e, ip, None).await.ok();
    Ok(Json(json!({ "emparejado": true, "serial": conectado })))
}

async fn conectar_a(e: &Estado, ip: std::net::Ipv4Addr, puerto: Option<u16>) -> Result<String, String> {
    let puerto = match puerto {
        Some(x) => x,
        None => {
            let (_, con) = analizar_mdns(&adb(e, &["mdns", "services"], None, 10).await.unwrap_or_default());
            con.iter().find(|v| v["host"] == ip.to_string()).and_then(|v| v["puerto"].as_u64()).map(|x| x as u16).ok_or("No encuentro su puerto de conexión: ábrelo en «Depuración inalámbrica» y escríbelo")?
        }
    };
    let s = format!("{ip}:{puerto}");
    let r = adb(e, &["connect", &s], None, 20).await?;
    if r.contains("connected to") { Ok(s) } else { Err(r) }
}

#[derive(Deserialize)]
pub struct Conectar {
    host: String,
    #[serde(default)]
    puerto: Option<u16>,
}

pub async fn conectar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Conectar>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let ip = ip_de_casa(&p.host).ok_or_else(|| error(StatusCode::BAD_REQUEST, "La dirección del teléfono debe ser de la red de casa"))?;
    let s = conectar_a(&e, ip, p.puerto).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("No se pudo conectar: {m}")))?;
    Ok(Json(json!({ "serial": s })))
}

// ---------- Instalar ----------

/// La app: `CREWDECK_APK`, o la guardada en `datos/android`, o se baja de las versiones comprobando su suma.
async fn apk(e: &Estado) -> R<std::path::PathBuf> {
    if let Ok(p) = std::env::var("CREWDECK_APK") {
        let p = std::path::PathBuf::from(p);
        if p.is_file() {
            return Ok(p);
        }
    }
    let destino = dir(e).join("crewdeck-android.apk");
    if destino.is_file() {
        return Ok(destino);
    }
    let tmp = dir(e).join("crewdeck-android.apk.bajando");
    let (url, con_http) = origen_apk();
    if !url.starts_with("https://") && !con_http {
        return Err(error(StatusCode::BAD_GATEWAY, "La app de Crewdeck para Android solo se baja por HTTPS: deja el APK en la carpeta de datos (android/crewdeck-android.apk) o configura CREWDECK_APK_URL"));
    }
    let proto = if con_http { "=http,https" } else { "=https" };
    let bajar = |url: String, a: std::path::PathBuf| async move {
        tokio::process::Command::new("curl").args(["-fsSL", "--max-time", "300", "--proto", proto, "--proto-redir", proto, "-o"]).arg(&a).arg(&url).status().await.is_ok_and(|s| s.success())
    };
    let suma = dir(e).join("crewdeck-android.apk.sha256");
    let fijada = suma_fijada();
    if !bajar(url.clone(), tmp.clone()).await || (fijada.is_none() && !bajar(format!("{url}.sha256"), suma.clone()).await) {
        return Err(error(StatusCode::BAD_GATEWAY, "No se pudo bajar la app de Crewdeck para Android"));
    }
    // La suma compilada en el binario manda: la que viene del mismo sitio no protege si alguien lo suplanta.
    let esperada = fijada.unwrap_or_else(|| std::fs::read_to_string(&suma).unwrap_or_default().split_whitespace().next().unwrap_or("").to_lowercase());
    let real = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(std::fs::read(&tmp).unwrap_or_default()));
    if esperada.len() != 64 || esperada != real {
        let _ = std::fs::remove_file(&tmp);
        return Err(error(StatusCode::BAD_GATEWAY, "La app descargada está dañada o fue alterada"));
    }
    std::fs::rename(&tmp, &destino).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar la app"))?;
    Ok(destino)
}

#[derive(Deserialize)]
pub struct Instalar {
    serial: String,
    #[serde(default)]
    modos: Vec<String>,
    #[serde(default)]
    nombre: String,
    /// Dirección de Crewdeck que usará la app (por defecto, la de este equipo en la red del teléfono).
    #[serde(default)]
    servidor: Option<String>,
}

fn url_valida(u: &str) -> bool {
    let r = u.strip_prefix("http://").or_else(|| u.strip_prefix("https://"));
    r.is_some_and(|r| !r.is_empty() && u.len() <= 200 && r.chars().all(|c| c.is_ascii_alphanumeric() || ".:-[]/".contains(c)))
}

fn mi_ip_hacia(destino: std::net::Ipv4Addr) -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect((destino, 9)).ok()?;
    Some(s.local_addr().ok()?.ip())
}

pub async fn instalar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Instalar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if !serial_valido(&p.serial) {
        return Err(error(StatusCode::BAD_REQUEST, "Dispositivo no válido"));
    }
    let modos: Vec<String> = p.modos.iter().filter(|m| ["monitor", "vigilante"].contains(&m.as_str())).cloned().collect();
    let modos = if modos.is_empty() { vec!["vigilante".to_string()] } else { modos };
    let servidor = match p.servidor.as_deref().map(|s| s.trim().trim_end_matches('/')) {
        Some(s) if url_valida(s) => s.to_string(),
        Some(_) => return Err(error(StatusCode::BAD_REQUEST, "La dirección de Crewdeck empieza por http:// o https://")),
        None => {
            // Por Wi-Fi, la IP del teléfono sale del serial; por USB, la de la red de casa (ruta por defecto).
            let destino = p.serial.split(':').next().and_then(ip_de_casa).unwrap_or(std::net::Ipv4Addr::new(1, 1, 1, 1));
            let ip = mi_ip_hacia(destino).ok_or_else(|| error(StatusCode::BAD_GATEWAY, "No sé por qué dirección me ve el teléfono: escríbela"))?;
            format!("http://{ip}:{}", e.0.config.puerto)
        }
    };
    let s = p.serial.as_str();
    let estado = adb(&e, &["-s", s, "get-state"], None, 10).await.unwrap_or_default();
    if estado.trim() != "device" {
        return Err(error(StatusCode::CONFLICT, "El teléfono no está listo: acepta «¿Permitir depuración?» en su pantalla"));
    }
    let nombre = if p.nombre.trim().is_empty() {
        let n = adb(&e, &["-s", s, "shell", "settings", "get", "global", "device_name"], None, 10).await.unwrap_or_default();
        let n = if n.trim().is_empty() || n.trim() == "null" { adb(&e, &["-s", s, "shell", "getprop", "ro.product.model"], None, 10).await.unwrap_or_default() } else { n };
        n.trim().chars().filter(|c| c.is_alphanumeric() || " -_.".contains(*c)).take(60).collect::<String>()
    } else {
        p.nombre.trim().chars().take(60).collect()
    };
    let ruta = apk(&e).await?;
    let ruta_s = ruta.to_string_lossy().to_string();
    let r = adb(&e, &["-s", s, "install", "-r", &ruta_s], None, 300).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("No se pudo instalar la app: {m}")))?;
    if !r.contains("Success") {
        return Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo instalar la app: {}", r.lines().last().unwrap_or(""))));
    }
    // Avisos de la app y fuera de la optimización de batería (si no, Android la duerme).
    let _ = adb(&e, &["-s", s, "shell", "pm", "grant", PAQUETE, "android.permission.POST_NOTIFICATIONS"], None, 15).await;
    let _ = adb(&e, &["-s", s, "shell", "dumpsys", "deviceidle", "whitelist", &format!("+{PAQUETE}")], None, 15).await;
    let codigo = crate::equipo_agente::nuevo_codigo(&nombre);
    let desde = crate::datos::ahora();
    let r = adb(
        &e,
        &["-s", s, "shell", "am", "start", "-n", &format!("{PAQUETE}/.Principal"), "--es", "servidor", &servidor, "--es", "codigo", &codigo, "--es", "modos", &modos.join(",")],
        None,
        20,
    )
    .await;
    if let Err(m) = r {
        crate::equipo_agente::olvidar_codigo(&codigo);
        return Err(error(StatusCode::BAD_GATEWAY, &format!("La app se instaló pero no se pudo abrir: {m}")));
    }
    // Espera a que la persona acepte en el teléfono «¿Vincular este teléfono?» (segunda auditoría: los extras ya no
    // vinculan solos) y se vincule.
    for _ in 0..120 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let nuevo: Option<(i64, String)> = e.0.datos.c().query_row("SELECT id,nombre FROM equipos WHERE via='agente' AND creado>=?1 ORDER BY id DESC LIMIT 1", [desde], |r| Ok((r.get(0)?, r.get(1)?))).ok();
        if let Some((id, n)) = nuevo {
            if modos.iter().any(|m| m == "monitor") {
                crate::monitor::marcar(&e, id);
            }
            crate::bitacora::anotar(&e, "equipo", &format!("{} instaló Crewdeck en el Android {n} por ADB ({})", yo.usuario, modos.join(" y ")), json!({ "ruta": "equipos", "equipo": id }));
            return Ok(Json(json!({ "id": id, "nombre": n, "servidor": servidor, "modos": modos })));
        }
    }
    crate::equipo_agente::olvidar_codigo(&codigo);
    Err(error(StatusCode::GATEWAY_TIMEOUT, &format!("La app se instaló pero no llegó a vincularse: ¿se aceptó «Vincular» en el teléfono y llega a {servidor}?")))
}

/// Al terminar: apaga la depuración inalámbrica del teléfono y lo desconecta (por USB, basta con desenchufarlo).
pub async fn terminar(State(e): State<Estado>, h: HeaderMap, Path(serial): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    if !serial_valido(&serial) {
        return Err(error(StatusCode::BAD_REQUEST, "Dispositivo no válido"));
    }
    let apagada = adb(&e, &["-s", &serial, "shell", "settings", "put", "global", "adb_wifi_enabled", "0"], None, 15).await.is_ok();
    if serial.contains(':') {
        let _ = adb(&e, &["disconnect", &serial], None, 10).await;
    }
    Ok(Json(json!({ "depuracion_inalambrica_apagada": apagada })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn analiza_adb() {
        let d = analizar_dispositivos("* daemon started successfully\nList of devices attached\nR5CW72Y6L5E            device usb:1-1 product:dm3qxxx model:SM_S918B device:dm3q transport_id:1\n192.168.0.50:37123     unauthorized transport_id:2\n\n");
        assert_eq!(d.len(), 2);
        assert_eq!(d[0]["modelo"], "SM S918B");
        assert_eq!(d[0]["via"], "usb");
        assert_eq!(d[1]["estado"], "unauthorized");
        assert_eq!(d[1]["via"], "wifi");
        let (e, c) = analizar_mdns("List of discovered mdns services\nadb-R5CW-abc\t_adb-tls-pairing._tcp\t192.168.0.50:41234\nadb-R5CW-abc\t_adb-tls-connect._tcp\t192.168.0.50:37123\nraro\t_adb-tls-connect._tcp\t8.8.8.8:5555\n");
        assert_eq!(e.len(), 1);
        assert_eq!(e[0]["puerto"], 41234);
        assert_eq!(c.len(), 1);
        assert!(serial_valido("192.168.0.50:37123") && !serial_valido("x; rm -rf /") && !serial_valido(""));
        assert!(url_valida("http://192.168.0.10:8080") && !url_valida("javascript:x"));
    }
}
