//! Actualizaciones de Crewdeck (versión 1.0): del servidor y de las apps de Android.
//!
//! Cada versión publicada lleva un `version.json` (número, notas y la suma sha256 de cada binario y APK), firmado con
//! minisign si hay clave (`instalador/llave-actualizaciones.pub`, dentro del binario). Se baja de la dirección fija de
//! las descargas: la de «última versión» de las Releases de GitHub.
//!
//! - **Servidor.** El núcleo lo comprueba cada 12 h y el panel lo enseña. Al pulsar «Actualizar» solo pide al ayudante
//!   «actualiza a la X.Y.Z»: el ayudante (root, sin red) lanza un trabajo aparte con `systemd-run` que baja todo él
//!   mismo, comprueba firma y sumas, prueba el binario nuevo, guarda el anterior, cambia las unidades si hace falta,
//!   reinicia y, si la versión nueva no arranca, vuelve a la anterior. El núcleo nunca le pasa un archivo ni una ruta.
//! - **Apps de Android** (como hacen otras apps con su propio servidor): cada servidor sirve a sus teléfonos y tablets el APK
//!   de la última versión (lo baja una vez y comprueba su suma). La app compara su versionCode y ofrece instalarlo;
//!   Android solo acepta la actualización si va firmada con la misma llave que la app instalada.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::Duration;

/// Dónde están las descargas de la última versión publicada (GitHub Releases). Va fija en el binario (no la cambia la
/// copia pública: los binarios publicados se compilan aquí). `CREWDECK_URL` en /etc/crewdeck/crewdeck.env la cambia
/// (solo root), como en el instalador: para probar con un servidor propio.
pub const DESCARGAS: &str = "https://github.com/AxelFMoreno/crewdeck/releases/latest/download";
const LLAVE: &str = include_str!("../../instalador/llave-actualizaciones.pub");
const CADA: Duration = Duration::from_secs(12 * 3600);
const DIR_ROOT: &str = "/run/crewdeck-actualizar";
const UNIDAD: &str = "crewdeck-actualizar";
const BIN: &str = "/usr/local/bin/crewdeck";
const APPS: &[(&str, &str)] = &[("android", "Crewdeck"), ("monitor", "Crewdeck Monitor")];

fn descargas() -> String {
    std::env::var("CREWDECK_URL").ok().filter(|u| u.starts_with("https://") || u.starts_with("http://")).unwrap_or_else(|| DESCARGAS.to_string()).trim_end_matches('/').to_string()
}

/// La clave de las versiones: `None` si no hay (solo comentarios); `Some(Err)` si hay algo que no es una clave (y
/// entonces no se instala nada: mejor que saltarse la firma por un archivo mal pegado).
fn llave() -> Option<Result<crate::firma::Publica, String>> {
    let t: String = LLAVE.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n");
    (!t.trim().is_empty()).then(|| crate::firma::Publica::leer(&t))
}

/// `1.2.3` (con o sin «v» delante) → (1, 2, 3).
pub(crate) fn numero(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.strip_prefix('v').unwrap_or(v);
    let mut p = v.split('.');
    let x = (p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.parse().ok()?);
    (p.next().is_none() && v.len() <= 32).then_some(x)
}

fn sha256(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(b))
}

fn suma_valida(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// Comprueba `version.json` (firma si hay clave; forma de los campos) y lo devuelve.
fn comprobar_indice(datos: &[u8], firma: Option<&str>) -> Result<Value, String> {
    match llave() {
        Some(Err(m)) => return Err(format!("La clave de las actualizaciones de este Crewdeck no vale ({m}): no se instala nada")),
        Some(Ok(k)) => {
            let f = firma.ok_or("La versión publicada no trae firma (version.json.minisig)")?;
            k.verificar(datos, f).map_err(|m| format!("La firma de la versión publicada no es válida: {m}"))?;
        }
        None => {}
    }
    let v: Value = serde_json::from_slice(datos).map_err(|_| "version.json no es JSON válido".to_string())?;
    numero(v["version"].as_str().unwrap_or("")).ok_or("version.json no trae un número de versión válido")?;
    if let Some(b) = v["binarios"].as_object() {
        if b.values().any(|s| !s.as_str().is_some_and(suma_valida)) {
            return Err("version.json trae una suma de un binario que no es sha256".into());
        }
    }
    for (app, _) in APPS {
        let a = &v[*app];
        if !a.is_null() && (!a["sha256"].as_str().is_some_and(suma_valida) || !a["codigo"].is_u64() || !archivo_valido(a["archivo"].as_str().unwrap_or(""))) {
            return Err(format!("version.json trae mal la app «{app}»"));
        }
    }
    Ok(v)
}

fn archivo_valido(n: &str) -> bool {
    !n.is_empty() && n.len() <= 80 && n.ends_with(".apk") && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) && !n.starts_with('.')
}

/// Baja una dirección con curl (sin seguir a otros protocolos; tope de tamaño). Síncrono: el trabajo root y, desde el
/// núcleo, dentro de `spawn_blocking`.
fn bajar(url: &str, max: u64, a: Option<&std::path::Path>) -> Result<Vec<u8>, String> {
    let mut c = std::process::Command::new("curl");
    c.args(["-fsSL", "--max-time", "600", "--connect-timeout", "15", "--max-redirs", "5", "--max-filesize", &max.to_string(), "--proto", "=http,https", "--proto-redir", "=https", "-A", "Crewdeck"]);
    if let Some(r) = a {
        c.arg("-o").arg(r);
    }
    let o = c.arg("--url").arg(url).stdin(std::process::Stdio::null()).output().map_err(|e| format!("curl: {e}"))?;
    if !o.status.success() {
        return Err(format!("No se pudo bajar {url} ({})", String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("sin detalle")));
    }
    Ok(o.stdout)
}

/// La última versión publicada (comprobada).
fn ultima_publicada() -> Result<Value, String> {
    let base = descargas();
    let datos = bajar(&format!("{base}/version.json"), 1 << 20, None)?;
    let firma = match llave() {
        Some(_) => Some(String::from_utf8_lossy(&bajar(&format!("{base}/version.json.minisig"), 4096, None)?).to_string()),
        None => None,
    };
    comprobar_indice(&datos, firma.as_deref())
}

// =====================================================================================================================
// Núcleo
// =====================================================================================================================

#[derive(Default, Clone)]
struct Comprobado {
    indice: Option<Value>,
    cuando: i64,
    error: Option<String>,
}

static ULTIMA: Mutex<Option<Comprobado>> = Mutex::new(None);

fn leer_ultima() -> Comprobado {
    ULTIMA.lock().unwrap_or_else(|x| x.into_inner()).clone().unwrap_or_default()
}

async fn comprobar_ahora() -> Comprobado {
    let r = tokio::task::spawn_blocking(ultima_publicada).await.unwrap_or_else(|_| Err("La comprobación se cortó".into()));
    let mut g = ULTIMA.lock().unwrap_or_else(|x| x.into_inner());
    let antes = g.clone().unwrap_or_default();
    let nuevo = match r {
        Ok(v) => Comprobado { indice: Some(v), cuando: crate::datos::ahora(), error: None },
        // Si falla, se queda lo último bueno (y se dice que falló).
        Err(m) => Comprobado { indice: antes.indice, cuando: crate::datos::ahora(), error: Some(m) },
    };
    *g = Some(nuevo.clone());
    nuevo
}

fn hay_nueva(c: &Comprobado) -> bool {
    match (c.indice.as_ref().and_then(|v| numero(v["version"].as_str()?)), numero(crate::VERSION)) {
        (Some(n), Some(a)) => n > a,
        _ => false,
    }
}

/// Cada 12 h (la primera, al minuto de arrancar). Si hay una versión nueva, se avisa a los administradores una vez.
pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            let c = comprobar_ahora().await;
            if hay_nueva(&c) {
                let v = c.indice.as_ref().and_then(|x| x["version"].as_str()).unwrap_or("").to_string();
                if e.0.datos.ajuste("actualizacion_avisada").as_deref() != Some(v.as_str()) {
                    let _ = e.0.datos.poner_ajuste("actualizacion_avisada", &v);
                    crate::telegram::avisar_admins(&e, &format!("Hay una versión nueva de Crewdeck: {v}. Se instala desde Ajustes → Actualizaciones."));
                    crate::bitacora::anotar(&e, "sistema", &format!("Hay una versión nueva de Crewdeck: {v}"), json!({ "ruta": "ajustes/actualizaciones" }));
                }
            }
            tokio::time::sleep(CADA).await;
        }
    });
}

async fn trabajo() -> Value {
    if crate::plataforma::es_android() {
        return json!({ "fase": "nada" });
    }
    crate::ayudante::pedir("actualizar_estado", json!({}), Duration::from_secs(10)).await.unwrap_or_else(|_| json!({ "fase": "nada" }))
}

async fn resumen(c: &Comprobado) -> Value {
    let i = c.indice.clone().unwrap_or(Value::Null);
    json!({
        "actual": crate::VERSION,
        "ultima": i["version"],
        "hay": hay_nueva(c),
        "notas": i["notas"],
        "fecha": i["fecha"],
        "comprobado": if c.cuando > 0 { json!(c.cuando) } else { Value::Null },
        "error": c.error,
        "firmada": matches!(llave(), Some(Ok(_))),
        // En Crewdeck Lite (el teléfono como servidor) el núcleo va dentro de la app: se actualiza con ella.
        "con_la_app": crate::plataforma::es_android(),
        "trabajo": trabajo().await,
    })
}

/// `GET /api/actualizacion` (administradores).
pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    Ok(Json(resumen(&leer_ultima()).await))
}

/// `POST /api/actualizacion/comprobar` (administradores).
pub async fn comprobar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let c = comprobar_ahora().await;
    Ok(Json(resumen(&c).await))
}

#[derive(Deserialize)]
pub struct Aplicar {
    mi_contrasena: String,
}

/// `POST /api/actualizacion/aplicar {mi_contrasena}` (administradores): el ayudante instala la última versión.
pub async fn aplicar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Aplicar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    if crate::plataforma::es_android() {
        return Err(error(StatusCode::CONFLICT, "En Crewdeck Lite el servidor va dentro de la app: se actualiza al actualizar la app"));
    }
    let c = leer_ultima();
    if !hay_nueva(&c) {
        return Err(error(StatusCode::CONFLICT, "No hay una versión más nueva que instalar: pulsa «Comprobar»"));
    }
    let v = c.indice.as_ref().and_then(|x| x["version"].as_str()).unwrap_or("").to_string();
    let r = crate::ayudante::pedir("actualizar_lanzar", json!({ "version": v }), Duration::from_secs(20)).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} mandó actualizar Crewdeck de {} a {v}", yo.usuario, crate::VERSION), Value::Null);
    Ok(Json(r))
}

// ---------- APK para los teléfonos y tablets ----------

/// Un teléfono o tablet vinculado (su token de agente) o una persona con sesión.
fn dispositivo_o_usuario(e: &Estado, h: &HeaderMap) -> R<()> {
    if crate::equipo_agente::agente(e, h).is_ok() {
        return Ok(());
    }
    crate::api::usuario_actual(e, h).map(|_| ())
}

/// `GET /api/apps-android/version` → `{android: {version, codigo, tamano}, monitor: {…}}` de la última versión.
pub async fn apps_version(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    dispositivo_o_usuario(&e, &h)?;
    let c = leer_ultima();
    let i = c.indice.unwrap_or(Value::Null);
    let mut o = serde_json::Map::new();
    for (app, _) in APPS {
        let a = &i[*app];
        if a.is_object() {
            o.insert(app.to_string(), json!({ "version": a["version"], "codigo": a["codigo"], "tamano": a["tamano"], "sha256": a["sha256"], "notas": i["notas"] }));
        }
    }
    Ok(Json(Value::Object(o)))
}

static BAJANDO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// `GET /api/apps-android/{app}/apk`: el APK de la última versión (se baja una vez y se guarda, comprobado).
pub async fn apk(State(e): State<Estado>, h: HeaderMap, Path(app): Path<String>) -> R<Response> {
    dispositivo_o_usuario(&e, &h)?;
    let app = APPS.iter().find(|a| a.0 == app).map(|a| a.0).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa app no existe"))?;
    let i = leer_ultima().indice.unwrap_or(Value::Null);
    let a = &i[app];
    let (Some(archivo), Some(suma)) = (a["archivo"].as_str(), a["sha256"].as_str()) else {
        return Err(error(StatusCode::NOT_FOUND, "Aún no hay una versión publicada de esta app"));
    };
    let dir = e.0.config.datos.join("actualizaciones");
    let ruta = dir.join(format!("{app}-{suma}.apk"));
    if !ruta.is_file() {
        let _g = BAJANDO.lock().await;
        if !ruta.is_file() {
            let url = format!("{}/{archivo}", descargas());
            let (d2, r2, s2) = (dir.clone(), ruta.clone(), suma.to_string());
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                std::fs::create_dir_all(&d2).map_err(|e| e.to_string())?;
                let tmp = d2.join(".bajando.apk");
                bajar(&url, 300 << 20, Some(&tmp))?;
                let b = std::fs::read(&tmp).map_err(|e| e.to_string())?;
                if sha256(&b) != s2 {
                    let _ = std::fs::remove_file(&tmp);
                    return Err("El APK descargado no coincide con su suma: no se ofrece".into());
                }
                // Solo se guarda el de la última versión.
                if let Ok(l) = std::fs::read_dir(&d2) {
                    for x in l.flatten().filter(|x| x.file_name().to_string_lossy().starts_with(&format!("{}-", r2.file_name().unwrap_or_default().to_string_lossy().split('-').next().unwrap_or("")))) {
                        let _ = std::fs::remove_file(x.path());
                    }
                }
                std::fs::rename(&tmp, &r2).map_err(|e| e.to_string())
            })
            .await
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "La descarga se cortó"))?
            .map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
        }
    }
    let b = tokio::fs::read(&ruta).await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer el APK"))?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/vnd.android.package-archive".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{archivo}\"")),
            (header::HeaderName::from_static("x-sha256"), suma.to_string()),
        ],
        b,
    )
        .into_response())
}

// =====================================================================================================================
// Lado root (ayudante y trabajo)
// =====================================================================================================================

fn escribir_estado(v: &Value) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::create_dir_all(DIR_ROOT);
    let _ = std::fs::set_permissions(DIR_ROOT, std::fs::Permissions::from_mode(0o700));
    let tmp = format!("{DIR_ROOT}/estado.nuevo");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, format!("{DIR_ROOT}/estado.json"));
    }
}

fn leer_estado() -> Value {
    std::fs::read_to_string(format!("{DIR_ROOT}/estado.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
}

fn en_marcha() -> bool {
    std::process::Command::new("systemctl")
        .args(["show", "-p", "ActiveState", "--value", UNIDAD])
        .output()
        .is_ok_and(|o| ["active", "activating"].contains(&String::from_utf8_lossy(&o.stdout).trim()))
}

fn estado_root() -> Value {
    let v = leer_estado();
    if en_marcha() {
        return json!({ "fase": v["fase"].as_str().filter(|f| *f != "hecho" && *f != "error").unwrap_or("bajando"), "version": v["version"] });
    }
    match v["fase"].as_str() {
        Some("hecho") | Some("error") | Some("vuelta") => v,
        Some(_) => json!({ "fase": "error", "error": "La actualización se interrumpió. Vuelve a intentarlo.", "version": v["version"] }),
        None => json!({ "fase": "nada" }),
    }
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    match accion {
        "actualizar_estado" => Ok(estado_root()),
        "actualizar_lanzar" => {
            // Solo un número de versión: el trabajo baja todo él mismo de la dirección fija y lo comprueba.
            let v = a["version"].as_str().unwrap_or("");
            let (x, y, z) = numero(v).ok_or("Número de versión no válido")?;
            if en_marcha() {
                return Ok(estado_root());
            }
            let v = format!("{x}.{y}.{z}");
            let yo = std::env::current_exe().map_err(|e| e.to_string())?;
            escribir_estado(&json!({ "fase": "bajando", "version": v }));
            crate::guardia::registrar_unidad(UNIDAD);
            let mut args: Vec<String> = vec![format!("--unit={UNIDAD}"), "--collect".into(), "--quiet".into(), "--description=Crewdeck: actualizar".into(), "-p".into(), "RuntimeMaxSec=1800".into(), "-p".into(), "LimitCORE=0".into()];
            // La dirección de las descargas la cambia solo root (/etc/crewdeck/crewdeck.env, del ayudante).
            if let Ok(u) = std::env::var("CREWDECK_URL") {
                args.push(format!("--setenv=CREWDECK_URL={u}"));
            }
            args.extend([yo.to_string_lossy().to_string(), "actualizar-trabajo".into(), v]);
            let r: Vec<&str> = args.iter().map(String::as_str).collect();
            crate::ayudante::orden("systemd-run", &r, None).map_err(|m| {
                let _ = std::fs::remove_file(format!("{DIR_ROOT}/estado.json"));
                format!("No se pudo empezar la actualización: {m}")
            })?;
            Ok(json!({ "fase": "bajando", "version": a["version"] }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

fn objetivo() -> Result<&'static str, String> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("x86_64-unknown-linux-gnu"),
        "aarch64" => Ok("aarch64-unknown-linux-gnu"),
        a => Err(format!("Arquitectura sin binarios publicados: {a}")),
    }
}

fn puerto() -> u16 {
    std::fs::read_to_string("/etc/crewdeck/crewdeck.env")
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix("CREWDECK_PUERTO=").and_then(|p| p.trim_matches('"').parse().ok())))
        .unwrap_or(8080)
}

/// ¿Responde el panel con esta versión? (https con su certificado propio, o http).
fn responde_con(version: &str) -> bool {
    let p = puerto();
    for u in [format!("https://127.0.0.1:{p}/api/salud"), format!("http://127.0.0.1:{p}/api/salud")] {
        let o = std::process::Command::new("curl").args(["-fsk", "--max-time", "5", &u]).output();
        if let Ok(o) = o {
            if o.status.success() && serde_json::from_slice::<Value>(&o.stdout).is_ok_and(|v| v["version"] == version) {
                return true;
            }
        }
    }
    false
}

fn orden(prog: &str, args: &[&str]) -> Result<String, String> {
    crate::ayudante::orden(prog, args, None)
}

/// Las unidades que trae un binario, escritas si cambiaron. Devuelve las de antes (para volver atrás).
fn poner_unidades(bin: &str) -> Result<Vec<(String, Option<String>)>, String> {
    let mut antes = Vec::new();
    for u in ["crewdeck.service", "crewdeck-ayudante.service"] {
        let o = std::process::Command::new(bin).args(["unidad", u]).output().map_err(|e| e.to_string())?;
        let nueva = String::from_utf8_lossy(&o.stdout).to_string();
        if !o.status.success() || nueva.trim().is_empty() {
            return Err(format!("El binario nuevo no trae la unidad {u}"));
        }
        let ruta = format!("/etc/systemd/system/{u}");
        let vieja = std::fs::read_to_string(&ruta).ok();
        if vieja.as_deref() != Some(nueva.as_str()) {
            std::fs::write(&ruta, &nueva).map_err(|e| format!("{ruta}: {e}"))?;
            antes.push((ruta, vieja));
        }
    }
    Ok(antes)
}

fn hacer(version: &str) -> Result<(), String> {
    let paso = |f: &str| escribir_estado(&json!({ "fase": f, "version": version }));
    let obj = objetivo()?;
    let base = descargas();
    paso("bajando");
    let i = ultima_publicada()?;
    if i["version"].as_str() != Some(version) {
        return Err(format!("Mientras tanto se publicó otra versión ({}): vuelve a pulsar «Comprobar»", i["version"].as_str().unwrap_or("?")));
    }
    let suma = i["binarios"][obj].as_str().ok_or_else(|| format!("La versión {version} no trae binario para {obj}"))?;
    std::fs::create_dir_all(DIR_ROOT).map_err(|e| e.to_string())?;
    let nuevo = format!("{DIR_ROOT}/crewdeck-nuevo");
    let _ = std::fs::remove_file(&nuevo);
    bajar(&format!("{base}/crewdeck-{obj}"), 400 << 20, Some(std::path::Path::new(&nuevo)))?;
    paso("comprobando");
    let b = std::fs::read(&nuevo).map_err(|e| e.to_string())?;
    if sha256(&b) != suma {
        let _ = std::fs::remove_file(&nuevo);
        return Err("El binario descargado no coincide con su suma: no se instala".into());
    }
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&nuevo, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    let dice = orden(&nuevo, &["version"]).unwrap_or_default();
    if dice.trim() != format!("crewdeck {version}") {
        return Err(format!("El binario descargado no es la versión {version} ({})", dice.trim()));
    }
    paso("instalando");
    let anterior = format!("{BIN}.anterior");
    std::fs::copy(BIN, &anterior).map_err(|e| format!("No se pudo guardar la versión actual: {e}"))?;
    let tmp = format!("{BIN}.nuevo");
    std::fs::copy(&nuevo, &tmp).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, BIN).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&nuevo);
    let unidades = match poner_unidades(BIN) {
        Ok(u) => u,
        Err(m) => {
            let _ = std::fs::copy(&anterior, BIN);
            return Err(m);
        }
    };
    paso("reiniciando");
    let _ = orden("systemctl", &["daemon-reload"]);
    let _ = orden("systemctl", &["restart", "crewdeck-ayudante"]);
    let _ = orden("systemctl", &["restart", "crewdeck"]);
    for _ in 0..60 {
        std::thread::sleep(Duration::from_secs(3));
        if responde_con(version) {
            escribir_estado(&json!({ "fase": "hecho", "version": version }));
            return Ok(());
        }
    }
    // No arrancó: vuelta a la versión anterior (binario y unidades).
    let antes = String::from_utf8_lossy(&std::process::Command::new(&anterior).arg("version").output().map(|o| o.stdout).unwrap_or_default()).trim().to_string();
    let _ = std::fs::copy(&anterior, &tmp).and_then(|_| std::fs::rename(&tmp, BIN));
    for (ruta, vieja) in unidades {
        let _ = match vieja {
            Some(t) => std::fs::write(&ruta, t),
            None => std::fs::remove_file(&ruta),
        };
    }
    let _ = orden("systemctl", &["daemon-reload"]);
    let _ = orden("systemctl", &["restart", "crewdeck-ayudante"]);
    let _ = orden("systemctl", &["restart", "crewdeck"]);
    escribir_estado(&json!({ "fase": "vuelta", "version": version, "error": format!("La versión {version} no arrancó bien: se volvió a la anterior ({antes}). Revisa «sudo crewdeck diagnostico».") }));
    Err(format!("La versión {version} no arrancó: vuelta a la anterior"))
}

/// `crewdeck actualizar-trabajo <versión>`: lo lanza el ayudante con systemd-run (root, con red).
pub fn trabajo_main(resto: &[String]) {
    let Some((x, y, z)) = resto.first().and_then(|v| numero(v)) else {
        eprintln!("Uso: crewdeck actualizar-trabajo X.Y.Z");
        std::process::exit(2)
    };
    let v = format!("{x}.{y}.{z}");
    if let Err(m) = hacer(&v) {
        if leer_estado()["fase"] != "vuelta" {
            escribir_estado(&json!({ "fase": "error", "version": v, "error": m }));
        }
        eprintln!("{m}");
        std::process::exit(1)
    }
}

/// `crewdeck firmar-version <version.json> <clave secreta>` → `version.json.minisig` (al preparar una versión).
pub fn firmar_cli(resto: &[String]) -> Result<String, String> {
    let (Some(json), Some(clave)) = (resto.first(), resto.get(1)) else { return Err("Uso: crewdeck firmar-version <version.json> <clave secreta>".into()) };
    let s = crate::firma::Secreta::leer(&std::fs::read_to_string(clave).map_err(|e| format!("{clave}: {e}"))?)?;
    let datos = std::fs::read(json).map_err(|e| format!("{json}: {e}"))?;
    let v: Value = serde_json::from_slice(&datos).map_err(|_| "version.json no es JSON válido")?;
    let n = v["version"].as_str().filter(|x| numero(x).is_some()).ok_or("version.json sin número de versión")?;
    let firma = s.firmar(&datos, &format!("crewdeck-version {n}"));
    std::fs::write(format!("{json}.minisig"), firma).map_err(|e| e.to_string())?;
    Ok(format!("Firmado: {json}.minisig (clave {})", s.publica().id_texto()))
}

#[cfg(test)]
mod pruebas {
    /// Revisión externa, punto 10: el instalador comprueba la firma con la misma llave que el binario.
    #[test]
    fn el_instalador_lleva_la_llave_de_las_versiones() {
        let llave = include_str!("../../instalador/llave-actualizaciones.pub").lines().find(|l| !l.starts_with('#') && !l.starts_with("untrusted") && !l.trim().is_empty()).unwrap().trim();
        assert!(include_str!("../../instalador/instalar.sh").contains(&format!("LLAVE_PUBLICA={llave}")));
    }

    use super::*;

    #[test]
    fn numeros_de_version() {
        assert_eq!(numero("1.0.0"), Some((1, 0, 0)));
        assert_eq!(numero("v1.2.10"), Some((1, 2, 10)));
        assert!(numero("1.2.3.4").is_none() && numero("1.2").is_none() && numero("1.2.x").is_none() && numero("1.2.3; reboot").is_none());
        assert!(numero("1.10.0") > numero("1.9.9"));
    }

    #[test]
    fn el_ayudante_solo_acepta_un_numero() {
        for malo in ["", "latest", "1.0", "../1.0.0", "1.0.0 --help", "1.0.0\nx"] {
            assert!(atender_root("actualizar_lanzar", &json!({ "version": malo })).is_err(), "{malo}");
        }
        assert!(atender_root("actualizar_otra", &json!({})).is_err());
    }

    #[test]
    fn indice_y_firma() {
        let s = crate::firma::Secreta::de_semilla(*b"prueba02", [9u8; 32]);
        let datos = serde_json::to_vec(&json!({
            "version": "1.0.0",
            "binarios": { "x86_64-unknown-linux-gnu": "a".repeat(64) },
            "android": { "version": "1.0.0", "codigo": 10000, "archivo": "crewdeck-android.apk", "sha256": "b".repeat(64) },
        }))
        .unwrap();
        // Sin clave dentro del binario (la del repositorio está vacía): vale sin firma.
        if llave().is_none() {
            assert!(comprobar_indice(&datos, None).is_ok());
        }
        let f = s.firmar(&datos, "x");
        assert!(s.publica().verificar(&datos, &f).is_ok());
        assert!(comprobar_indice(br#"{"version":"uno"}"#, None).is_err());
        assert!(comprobar_indice(br#"{"version":"1.0.0","binarios":{"x":"zz"}}"#, None).is_err());
        assert!(comprobar_indice(br#"{"version":"1.0.0","android":{"codigo":1,"archivo":"../x.apk","sha256":"bbbb"}}"#, None).is_err());
        assert!(!archivo_valido("../crewdeck.apk") && !archivo_valido("x.sh") && archivo_valido("crewdeck-monitor-1.0.0.apk"));
    }
}
