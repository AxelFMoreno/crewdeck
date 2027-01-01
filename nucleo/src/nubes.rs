//! Encargo 53: nubes con rclone (PLAN-FASE7 §53; DISENO §5.29). Google Drive, OneDrive, Dropbox, S3 y WebDAV.
//!
//! - Las claves viven en **un solo** archivo de rclone, `<datos>/secretos/nubes/rclone.conf` (600, usuario crewdeck),
//!   una sección `[n<id>]` por nube. Nunca van en argumentos ni salen por la API, y ningún agente las ve.
//!   Lo que usa una nube como crewdeck (montaje, copias) usa ese archivo, así los tokens que rclone renueva se quedan ahí.
//! - Drive, OneDrive y Dropbox se conectan sin instalar nada en la computadora: `rclone authorize` espera en el
//!   servidor, el navegador termina en `http://127.0.0.1:53682/?state=…&code=…` (que no abre) y esa dirección se pega
//!   en Crewdeck, que se la entrega al rclone que espera.
//! - Montar lo hace el ayudante (root) con `systemd-run --uid crewdeck … rclone mount`: corre como crewdeck, solo
//!   crewdeck la ve, y el explorador la muestra como fuente `nube:<id>`.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::{Path as Ruta, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const TIPOS: [&str; 5] = ["drive", "onedrive", "dropbox", "s3", "webdav"];
const OAUTH: [&str; 3] = ["drive", "onedrive", "dropbox"];
/// Debajo de los discos de Crewdeck (el núcleo ya puede escribir ahí), en una carpeta oculta que no es un disco.
pub const BASE_NUBES: &str = "/mnt/crewdeck/.nubes";
const PUERTO_OAUTH: u16 = 53682;
pub const FALTA: &str = "Falta rclone en este servidor: instálalo con el botón «Instalar rclone» de la página Nubes";

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS nubes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            nombre TEXT NOT NULL UNIQUE,
            tipo TEXT NOT NULL,
            ajustes TEXT NOT NULL DEFAULT '{}',
            montar INTEGER NOT NULL DEFAULT 0,
            creada INTEGER NOT NULL,
            comprobada INTEGER,
            error TEXT,
            espacio TEXT
        );",
    )
}

// =====================================================================
// rclone y su archivo de claves
// =====================================================================

/// El programa: `CREWDECK_RCLONE` (pruebas) o `rclone` del PATH.
pub fn rclone() -> String {
    std::env::var("CREWDECK_RCLONE").ok().filter(|x| !x.is_empty()).unwrap_or_else(|| "rclone".into())
}

pub fn conf(datos: &Ruta) -> PathBuf {
    datos.join("secretos").join("nubes").join("rclone.conf")
}

static CONF: Mutex<()> = Mutex::new(());

fn valor_valido(v: &str) -> bool {
    v.len() <= 8192 && !v.chars().any(|c| c.is_control())
}

/// Lee las secciones del archivo: nombre → pares clave = valor (en orden).
fn leer_conf(texto: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut v: Vec<(String, Vec<(String, String)>)> = vec![];
    for l in texto.lines() {
        let l = l.trim_end();
        if let Some(n) = l.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
            v.push((n.to_string(), vec![]));
        } else if let (Some(s), Some((k, x))) = (v.last_mut(), l.split_once('=')) {
            if !k.trim().is_empty() && !k.trim_start().starts_with('#') && !k.trim_start().starts_with(';') {
                s.1.push((k.trim().to_string(), x.trim().to_string()));
            }
        }
    }
    v
}

fn escribir_conf(secs: &[(String, Vec<(String, String)>)]) -> String {
    let mut s = String::new();
    for (n, pares) in secs {
        s.push_str(&format!("[{n}]\n"));
        for (k, v) in pares {
            s.push_str(&format!("{k} = {v}\n"));
        }
        s.push('\n');
    }
    s
}

fn escribir_secreto(ruta: &Ruta, contenido: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let d = ruta.parent().ok_or("ruta")?;
    std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
    let tmp = ruta.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(contenido.as_bytes()).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, ruta).map_err(|e| e.to_string())
}

pub fn seccion(datos: &Ruta, id: i64) -> Option<Vec<(String, String)>> {
    let _g = CONF.lock().unwrap_or_else(|e| e.into_inner());
    let t = std::fs::read_to_string(conf(datos)).ok()?;
    leer_conf(&t).into_iter().find(|(n, _)| *n == format!("n{id}")).map(|x| x.1)
}

/// Pone (o quita, con `None`) la sección de una nube.
fn poner_seccion(datos: &Ruta, id: i64, pares: Option<&[(String, String)]>) -> Result<(), String> {
    if let Some(p) = pares {
        if p.iter().any(|(k, v)| !valor_valido(k) || !valor_valido(v) || k.contains('=') || k.starts_with('[')) {
            return Err("Hay caracteres que no valen en los datos de la nube".into());
        }
    }
    let _g = CONF.lock().unwrap_or_else(|e| e.into_inner());
    let ruta = conf(datos);
    let mut secs = leer_conf(&std::fs::read_to_string(&ruta).unwrap_or_default());
    let n = format!("n{id}");
    secs.retain(|(x, _)| *x != n);
    if let Some(p) = pares {
        secs.push((n, p.to_vec()));
    }
    escribir_secreto(&ruta, &escribir_conf(&secs))
}

/// Lo que puede llevar la sección de cada tipo. rclone admite claves que ejecutan órdenes o leen otros archivos
/// (`bearer_token_command`, `service_account_file`…): a root solo le llega lo de esta lista.
fn clave_permitida(tipo: &str, k: &str, v: &str) -> bool {
    match tipo {
        "s3" => match k {
            "env_auth" => v == "false",
            _ => ["provider", "access_key_id", "secret_access_key", "endpoint", "region"].contains(&k),
        },
        "webdav" => ["url", "vendor", "user", "pass"].contains(&k),
        "drive" => ["scope", "token", "client_id", "client_secret"].contains(&k),
        "onedrive" => ["token", "drive_id", "drive_type"].contains(&k),
        "dropbox" => k == "token",
        _ => false,
    }
}

fn filtrar(pares: Vec<(String, String)>) -> Option<Vec<(String, String)>> {
    let tipos: Vec<String> = pares.iter().filter(|x| x.0 == "type").map(|x| x.1.clone()).collect();
    let [tipo] = tipos.as_slice() else { return None };
    if !TIPOS.contains(&tipo.as_str()) {
        return None;
    }
    let mut v = vec![("type".to_string(), tipo.clone())];
    v.extend(pares.into_iter().filter(|(k, x)| valor_valido(x) && clave_permitida(tipo, k, x)));
    Some(v)
}

/// La sección como texto para los respaldos, que corren como root: solo tipos y claves conocidos.
pub fn seccion_texto(datos: &Ruta, id: i64) -> Option<String> {
    seccion(datos, id).and_then(filtrar).map(|p| escribir_conf(&[(format!("n{id}"), p)]))
}

/// Corre rclone con el archivo de claves (como el usuario de Crewdeck), con tiempo máximo.
async fn correr(datos: &Ruta, args: &[&str], entrada: Option<&str>, seg: u64) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    let mut c = tokio::process::Command::new(rclone());
    c.args(args).arg("--config").arg(conf(datos)).env("RCLONE_ASK_PASSWORD", "false");
    c.stdin(if entrada.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut h = c.spawn().map_err(|_| "Falta rclone en este servidor".to_string())?;
    if let (Some(x), Some(mut si)) = (entrada, h.stdin.take()) {
        let _ = si.write_all(x.as_bytes()).await;
        drop(si);
    }
    let o = tokio::time::timeout(Duration::from_secs(seg), h.wait_with_output()).await.map_err(|_| "La nube tardó demasiado en responder".to_string())?.map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(mensaje_error(&String::from_utf8_lossy(&o.stderr)))
    }
}

/// Lo útil de lo que dijo rclone al fallar (sin claves).
pub fn mensaje_error(err: &str) -> String {
    let l = err
        .lines()
        .rev()
        .find(|l| l.contains("ERROR") || l.contains("Failed") || l.contains("error") || l.contains("Error"))
        .or_else(|| err.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("rclone falló sin decir por qué");
    // «2026/12/21 10:00:00 ERROR : …» → «…»
    let l = l.split_once(" : ").map(|x| x.1).unwrap_or(l).trim();
    let l = l.strip_prefix("Failed to ").map(|x| format!("No se pudo {x}")).unwrap_or_else(|| l.to_string());
    crate::docker::tapar_claves(&l).chars().take(300).collect()
}

pub async fn version() -> Option<String> {
    let o = tokio::time::timeout(Duration::from_secs(10), tokio::process::Command::new(rclone()).arg("version").kill_on_drop(true).output()).await.ok()?.ok()?;
    let s = String::from_utf8_lossy(&o.stdout);
    let v = s.lines().next()?.strip_prefix("rclone ")?.trim().to_string();
    (o.status.success() && !v.is_empty()).then_some(v)
}

// =====================================================================
// Nubes
// =====================================================================

#[derive(Clone, Debug)]
pub struct Nube {
    pub id: i64,
    pub nombre: String,
    pub tipo: String,
    pub ajustes: Value,
    pub montar: bool,
    comprobada: Option<i64>,
    error: Option<String>,
    espacio: Option<Value>,
}

const COLS: &str = "id,nombre,tipo,ajustes,montar,comprobada,error,espacio";
fn de_fila(r: &rusqlite::Row) -> rusqlite::Result<Nube> {
    Ok(Nube {
        id: r.get(0)?,
        nombre: r.get(1)?,
        tipo: r.get(2)?,
        ajustes: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or(json!({})),
        montar: r.get::<_, i64>(4)? != 0,
        comprobada: r.get(5)?,
        error: r.get(6)?,
        espacio: r.get::<_, Option<String>>(7)?.and_then(|s| serde_json::from_str(&s).ok()),
    })
}

pub fn nube(e: &Estado, id: i64) -> Option<Nube> {
    e.0.datos.c().query_row(&format!("SELECT {COLS} FROM nubes WHERE id=?1"), [id], de_fila).optional().ok().flatten()
}

pub fn nubes(e: &Estado) -> Vec<Nube> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare(&format!("SELECT {COLS} FROM nubes ORDER BY nombre COLLATE NOCASE")) else { return vec![] };
    q.query_map([], de_fila).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
}

/// Ruta de rclone de la raíz de una nube: `n<id>:<bucket>/<prefijo>` en S3, `n<id>:<carpeta>` en las demás.
pub fn remoto(n: &Nube) -> String {
    let a = &n.ajustes;
    let base = if n.tipo == "s3" {
        let b = a["bucket"].as_str().unwrap_or("");
        match a["prefijo"].as_str().filter(|p| !p.is_empty()) {
            Some(p) => format!("{b}/{p}"),
            None => b.to_string(),
        }
    } else {
        a["carpeta"].as_str().unwrap_or("").to_string()
    };
    format!("n{}:{base}", n.id)
}

pub fn punto(id: i64) -> String {
    format!("{BASE_NUBES}/{id}")
}

pub fn montada(id: i64) -> bool {
    let p = punto(id);
    std::fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| l.split_whitespace().nth(1) == Some(p.as_str()))
}

/// Recetas de respaldo que guardan en esta nube.
fn usada_por(e: &Estado, id: i64) -> Vec<String> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT nombre FROM respaldos_recetas WHERE json_extract(destino,'$.tipo')='nube' AND json_extract(destino,'$.nube')=?1") else { return vec![] };
    q.query_map([id], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
}

fn ver(e: &Estado, n: &Nube) -> Value {
    // Drive con ID de cliente propio: se enseña el ID (no es secreto), nunca el secreto.
    let cliente = if n.tipo == "drive" { seccion(&e.0.config.datos, n.id).and_then(|p| p.into_iter().find(|x| x.0 == "client_id").map(|x| x.1)) } else { None };
    json!({
        "id": n.id, "nombre": n.nombre, "tipo": n.tipo, "ajustes": n.ajustes, "montar": n.montar, "montada": montada(n.id),
        "comprobada": n.comprobada, "error": n.error, "espacio": n.espacio, "usada_por": usada_por(e, n.id),
        "fuente": format!("nube:{}", n.id), "cliente_id": cliente,
    })
}

/// ID de cliente OAuth de Google Cloud (tipo «App de escritorio»): `<números>-<letras>.apps.googleusercontent.com`.
pub(crate) fn cliente_id_valido(c: &str) -> bool {
    c.len() <= 200
        && c.strip_suffix(".apps.googleusercontent.com").is_some_and(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
}

/// El secreto de ese cliente (hoy `GOCSPX-…`).
pub(crate) fn cliente_secreto_valido(c: &str) -> bool {
    (10..=100).contains(&c.len()) && c.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Un token con el cliente que lo emitió (None = el cliente compartido de rclone).
type Cliente = Option<(String, String)>;

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let v = version().await;
    let l: Vec<Value> = nubes(&e).iter().map(|n| ver(&e, n)).collect();
    Ok(Json(json!({
        "rclone": { "instalado": v.is_some(), "version": v },
        "nubes": l,
    })))
}

// ---------- Validación ----------

fn texto(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").trim().to_string()
}

fn nombre_valido(n: &str) -> bool {
    let l = n.chars().count();
    (1..=40).contains(&l) && !n.chars().any(|c| c.is_control())
}

fn carpeta_valida(c: &str) -> bool {
    c.len() <= 300 && !c.starts_with('/') && !c.split('/').any(|x| x == ".." || x == ".") && !c.chars().any(|x| x.is_control() || x == '\\' || x == ':')
}

fn endpoint_valido(ep: &str) -> bool {
    let h = ep.strip_prefix("https://").or_else(|| ep.strip_prefix("http://")).unwrap_or(ep);
    !h.is_empty() && h.len() <= 253 && h.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c))
}

fn bucket_valido(b: &str) -> bool {
    (3..=63).contains(&b.len()) && b.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
}

/// WebDAV: https, o http solo a la red de casa (dirección privada o `.local`).
fn url_webdav_valida(u: &str) -> Result<(), &'static str> {
    if u.len() > 500 || u.chars().any(|c| c.is_control() || c == ' ') {
        return Err("La dirección del WebDAV no es válida");
    }
    if let Some(r) = u.strip_prefix("https://") {
        return if r.is_empty() { Err("Falta la dirección del WebDAV") } else { Ok(()) };
    }
    let r = u.strip_prefix("http://").ok_or("La dirección del WebDAV empieza por https:// (o http:// en tu red)")?;
    let host = r.split(['/', '?']).next().unwrap_or("");
    let host = host.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map(|x| x.0).unwrap_or(host);
    let casa = host.ends_with(".local")
        || host == "localhost"
        || host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_private() || ip.is_loopback() || ip.is_link_local());
    if casa {
        Ok(())
    } else {
        Err("Por internet, el WebDAV va con https://")
    }
}

/// Ajustes sin secretos, validados y limpios.
fn validar_ajustes(tipo: &str, a: &Value) -> Result<Value, String> {
    let carpeta = texto(a, "carpeta").trim_matches('/').to_string();
    if !carpeta_valida(&carpeta) {
        return Err("La carpeta dentro de la nube no es válida".into());
    }
    Ok(match tipo {
        "s3" => {
            let ep = texto(a, "endpoint");
            let b = texto(a, "bucket");
            let pf = texto(a, "prefijo").trim_matches('/').to_string();
            let region = texto(a, "region");
            if !endpoint_valido(&ep) {
                return Err("Escribe el endpoint de tu S3 (por ejemplo s3.us-west-004.backblazeb2.com)".into());
            }
            if !bucket_valido(&b) {
                return Err("El bucket va en minúsculas, con números, guiones o puntos (de 3 a 63)".into());
            }
            if !carpeta_valida(&pf) || region.len() > 40 || !region.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return Err("El prefijo o la región no son válidos".into());
            }
            json!({ "endpoint": ep, "bucket": b, "prefijo": pf, "region": region })
        }
        "webdav" => {
            let url = texto(a, "url");
            url_webdav_valida(&url)?;
            let prov = texto(a, "proveedor");
            let prov = if prov.is_empty() { "other".to_string() } else { prov };
            if !["nextcloud", "owncloud", "sharepoint", "other"].contains(&prov.as_str()) {
                return Err("Proveedor de WebDAV no válido".into());
            }
            let usuario = texto(a, "usuario");
            if usuario.len() > 200 || usuario.chars().any(|c| c.is_control()) {
                return Err("El usuario no es válido".into());
            }
            json!({ "url": url, "proveedor": prov, "usuario": usuario, "carpeta": carpeta })
        }
        _ => json!({ "carpeta": carpeta }),
    })
}

/// Pares de la sección de rclone. `antes`: la sección vieja, para conservar los secretos que no se cambian.
async fn pares(datos: &Ruta, tipo: &str, a: &Value, claves: &Value, token: Option<&str>, cliente: &Cliente, antes: Option<&[(String, String)]>) -> Result<Vec<(String, String)>, String> {
    let viejo = |k: &str| antes.and_then(|p| p.iter().find(|x| x.0 == k).map(|x| x.1.clone()));
    let mut v: Vec<(String, String)> = vec![("type".into(), tipo.into())];
    match tipo {
        "s3" => {
            let ak = texto(claves, "access_key");
            let sk = texto(claves, "secret");
            let (ak, sk) = match (ak.is_empty(), sk.is_empty(), viejo("access_key_id"), viejo("secret_access_key")) {
                (false, false, _, _) => (ak, sk),
                (true, true, Some(a), Some(s)) => (a, s),
                _ => return Err("Faltan la clave de acceso y la secreta".into()),
            };
            if ak.len() > 200 || sk.len() > 200 {
                return Err("Las claves son demasiado largas".into());
            }
            let ep = texto(a, "endpoint");
            let prov = if ep.contains("amazonaws.com") { "AWS" } else { "Other" };
            v.extend([("provider".into(), prov.into()), ("env_auth".into(), "false".into()), ("access_key_id".into(), ak), ("secret_access_key".into(), sk)]);
            v.push(("endpoint".into(), ep));
            if !texto(a, "region").is_empty() {
                v.push(("region".into(), texto(a, "region")));
            }
        }
        "webdav" => {
            let c = claves["contrasena"].as_str().unwrap_or("");
            let pass = if !c.is_empty() {
                if c.len() > 500 {
                    return Err("La contraseña es demasiado larga".into());
                }
                // rclone guarda la contraseña «ofuscada»; se le pasa por la entrada, nunca en argumentos.
                correr(datos, &["obscure", "-"], Some(c), 15).await?.trim().to_string()
            } else {
                viejo("pass").unwrap_or_default()
            };
            v.extend([("url".into(), texto(a, "url")), ("vendor".into(), texto(a, "proveedor"))]);
            if !texto(a, "usuario").is_empty() {
                v.push(("user".into(), texto(a, "usuario")));
            }
            if !pass.is_empty() {
                v.push(("pass".into(), pass));
            }
        }
        _ => {
            let t = token.map(String::from).or_else(|| viejo("token")).ok_or("Falta conectar la cuenta")?;
            if tipo == "drive" {
                v.push(("scope".into(), "drive".into()));
                // El token solo se renueva con el cliente que lo emitió: con token nuevo, el cliente de esa conexión;
                // sin token nuevo, el que ya tenía.
                let c = match token {
                    Some(_) => cliente.clone(),
                    None => viejo("client_id").zip(viejo("client_secret")),
                };
                if let Some((i, s)) = c {
                    v.extend([("client_id".into(), i), ("client_secret".into(), s)]);
                }
            }
            v.push(("token".into(), t.clone()));
            if tipo == "onedrive" {
                match (viejo("drive_id"), viejo("drive_type"), token) {
                    (Some(i), Some(dt), None) => v.extend([("drive_id".into(), i), ("drive_type".into(), dt)]),
                    _ => {
                        let (i, dt) = unidad_onedrive(&t).await?;
                        v.extend([("drive_id".into(), i), ("drive_type".into(), dt)]);
                    }
                }
            }
        }
    }
    Ok(v)
}

/// La unidad de OneDrive de la cuenta (Microsoft Graph `/me/drive`). El token va por la entrada de curl, no en argumentos.
async fn unidad_onedrive(token: &str) -> Result<(String, String), String> {
    use tokio::io::AsyncWriteExt;
    let t: Value = serde_json::from_str(token).map_err(|_| "El token no es válido".to_string())?;
    let acc = t["access_token"].as_str().ok_or("El token no es válido")?;
    let base = std::env::var("CREWDECK_GRAPH").ok().filter(|u| u.starts_with("http")).unwrap_or_else(|| "https://graph.microsoft.com".into());
    let mut c = tokio::process::Command::new("curl");
    c.args(["-sS", "--max-time", "20", "--proto", "=https,http", "-H", "@-", &format!("{base}/v1.0/me/drive?$select=id,driveType")])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut h = c.spawn().map_err(|e| e.to_string())?;
    if let Some(mut si) = h.stdin.take() {
        let _ = si.write_all(format!("Authorization: Bearer {acc}\n").as_bytes()).await;
    }
    let o = tokio::time::timeout(Duration::from_secs(25), h.wait_with_output()).await.map_err(|_| "Microsoft tardó demasiado".to_string())?.map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_slice(&o.stdout).map_err(|_| "No se pudo leer tu OneDrive".to_string())?;
    match (v["id"].as_str(), v["driveType"].as_str()) {
        (Some(i), Some(t)) if valor_valido(i) && ["personal", "business", "documentLibrary"].contains(&t) => Ok((i.into(), t.into())),
        _ => Err(format!("No se pudo leer tu OneDrive: {}", v["error"]["message"].as_str().unwrap_or("respuesta inesperada"))),
    }
}

/// Comprueba que se llega: lista la raíz y, si la nube lo dice, el espacio. Guarda el resultado.
async fn comprobar_y_guardar(e: &Estado, n: &Nube) -> Result<(), String> {
    let datos = e.0.config.datos.clone();
    let r = remoto(n);
    let res = correr(&datos, &["lsf", &r, "--max-depth", "1", "--dirs-only", "--low-level-retries", "1", "--retries", "1"], None, 45).await;
    let espacio = if res.is_ok() {
        let raiz = format!("n{}:", n.id);
        correr(&datos, &["about", &raiz, "--json"], None, 30).await.ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).map(|v| {
            json!({ "total": v["total"].as_u64(), "usado": v["used"].as_u64(), "libre": v["free"].as_u64() })
        })
    } else {
        None
    };
    let err = res.as_ref().err().cloned();
    let _ = e.0.datos.c().execute(
        "UPDATE nubes SET comprobada=?2, error=?3, espacio=COALESCE(?4, espacio) WHERE id=?1",
        params![n.id, crate::datos::ahora(), err, espacio.map(|x| x.to_string())],
    );
    res.map(|_| ())
}

// ---------- Conectar, cambiar y quitar ----------

#[derive(Deserialize)]
pub struct Pedido {
    #[serde(default)]
    nombre: String,
    #[serde(default)]
    tipo: String,
    #[serde(default)]
    ajustes: Value,
    #[serde(default)]
    claves: Value,
    #[serde(default)]
    mi_contrasena: String,
}

fn yo_con_contrasena(e: &Estado, h: &HeaderMap, ip: std::net::IpAddr, c: &str) -> R<crate::datos::Usuario> {
    let yo = admin(e, h)?;
    if c.is_empty() {
        return Err(error(StatusCode::PRECONDITION_REQUIRED, "Escribe tu contraseña para confirmar"));
    }
    crate::api::exigir_contrasena(e, ip, yo.id, c)?;
    Ok(yo)
}

pub async fn crear(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Pedido>) -> R<(StatusCode, Json<Value>)> {
    let yo = yo_con_contrasena(&e, &h, dir.ip(), &p.mi_contrasena)?;
    let nombre = p.nombre.trim().to_string();
    if !nombre_valido(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Ponle un nombre (hasta 40 caracteres)"));
    }
    if !TIPOS.contains(&p.tipo.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "Tipo de nube no válido"));
    }
    if version().await.is_none() {
        return Err(error(StatusCode::CONFLICT, FALTA));
    }
    let ajustes = validar_ajustes(&p.tipo, &p.ajustes).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    // El token: el del último «Conectar».
    let (token, cliente) = if OAUTH.contains(&p.tipo.as_str()) {
        let (t, c) = tomar_token(&p.tipo).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Primero conecta tu cuenta"))?;
        (Some(t), c)
    } else {
        (None, None)
    };
    let datos = e.0.config.datos.clone();
    let pa = pares(&datos, &p.tipo, &ajustes, &p.claves, token.as_deref(), &cliente, None).await.map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    let id = {
        let c = e.0.datos.c();
        c.execute(
            "INSERT INTO nubes (nombre,tipo,ajustes,creada) VALUES (?1,?2,?3,?4)",
            params![nombre, p.tipo, ajustes.to_string(), crate::datos::ahora()],
        )
        .map_err(|_| error(StatusCode::CONFLICT, "Ya hay una nube con ese nombre"))?;
        c.last_insert_rowid()
    };
    let quitar = |e: &Estado| {
        let _ = poner_seccion(&e.0.config.datos, id, None);
        let _ = e.0.datos.c().execute("DELETE FROM nubes WHERE id=?1", [id]);
    };
    if let Err(m) = poner_seccion(&datos, id, Some(&pa)) {
        quitar(&e);
        return Err(error(StatusCode::INTERNAL_SERVER_ERROR, &m));
    }
    let n = nube(&e, id).ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "No se guardó"))?;
    if let Err(m) = comprobar_y_guardar(&e, &n).await {
        quitar(&e);
        return Err(error(StatusCode::BAD_REQUEST, &format!("No se pudo conectar: {m}")));
    }
    crate::bitacora::anotar(&e, "sistema", &format!("{} conectó la nube «{nombre}» ({})", yo.usuario, nombre_tipo(&p.tipo)), json!({ "ruta": "archivos" }));
    let n = nube(&e, id).ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "No se guardó"))?;
    Ok((StatusCode::CREATED, Json(ver(&e, &n))))
}

pub fn nombre_tipo(t: &str) -> &'static str {
    match t {
        "drive" => "Google Drive",
        "onedrive" => "OneDrive",
        "dropbox" => "Dropbox",
        "s3" => "S3",
        "webdav" => "WebDAV",
        _ => "nube",
    }
}

pub async fn cambiar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Pedido>) -> R<Json<Value>> {
    let yo = yo_con_contrasena(&e, &h, dir.ip(), &p.mi_contrasena)?;
    let n = nube(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa nube no existe"))?;
    let nombre = if p.nombre.trim().is_empty() { n.nombre.clone() } else { p.nombre.trim().to_string() };
    if !nombre_valido(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Ponle un nombre (hasta 40 caracteres)"));
    }
    let ajustes = if p.ajustes.is_object() { validar_ajustes(&n.tipo, &p.ajustes).map_err(|m| error(StatusCode::BAD_REQUEST, &m))? } else { n.ajustes.clone() };
    if ajustes != n.ajustes && !usada_por(&e, id).is_empty() {
        return Err(error(StatusCode::CONFLICT, "Una receta de respaldo guarda en esta nube: no se puede cambiar a dónde apunta"));
    }
    let (token, cliente) = if OAUTH.contains(&n.tipo.as_str()) && p.claves["reconectar"].as_bool() == Some(true) {
        let (t, c) = tomar_token(&n.tipo).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Primero conecta tu cuenta otra vez"))?;
        (Some(t), c)
    } else {
        (None, None)
    };
    let datos = e.0.config.datos.clone();
    let antes = seccion(&datos, id);
    let pa = pares(&datos, &n.tipo, &ajustes, &p.claves, token.as_deref(), &cliente, antes.as_deref()).await.map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    poner_seccion(&datos, id, Some(&pa)).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    let r = e.0.datos.c().execute("UPDATE nubes SET nombre=?2, ajustes=?3 WHERE id=?1", params![id, nombre, ajustes.to_string()]);
    if r.is_err() {
        if let Some(a) = antes {
            let _ = poner_seccion(&datos, id, Some(&a));
        }
        return Err(error(StatusCode::CONFLICT, "Ya hay una nube con ese nombre"));
    }
    let n2 = nube(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa nube no existe"))?;
    let _ = comprobar_y_guardar(&e, &n2).await;
    // Si estaba montada, se vuelve a montar con lo nuevo.
    if montada(id) {
        let _ = desmontar(id).await;
        let _ = montar(&n2).await;
    }
    crate::bitacora::anotar(&e, "sistema", &format!("{} cambió la nube «{nombre}»", yo.usuario), json!({ "ruta": "archivos" }));
    Ok(Json(ver(&e, &nube(&e, id).unwrap_or(n2))))
}

#[derive(Deserialize)]
pub struct ConContrasena {
    #[serde(default)]
    mi_contrasena: String,
}

pub async fn quitar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<ConContrasena>) -> R<Json<Value>> {
    let yo = yo_con_contrasena(&e, &h, dir.ip(), &p.mi_contrasena)?;
    let n = nube(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa nube no existe"))?;
    let u = usada_por(&e, id);
    if !u.is_empty() {
        return Err(error(StatusCode::CONFLICT, &format!("La usa la receta de respaldo «{}»: quítala o cámbiala primero", u.join("», «"))));
    }
    if crate::copias::en_uso(&e, id) {
        return Err(error(StatusCode::CONFLICT, "Hay una copia en marcha con esta nube: espera a que termine o cancélala"));
    }
    if montada(id) {
        desmontar(id).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    }
    poner_seccion(&e.0.config.datos, id, None).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    let _ = e.0.datos.c().execute("DELETE FROM nubes WHERE id=?1", [id]);
    crate::bitacora::anotar(&e, "sistema", &format!("{} quitó la nube «{}» (sus archivos siguen en la nube)", yo.usuario, n.nombre), json!({ "ruta": "archivos" }));
    Ok(Json(json!({ "ok": true })))
}

pub async fn comprobar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let n = nube(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa nube no existe"))?;
    let _ = comprobar_y_guardar(&e, &n).await;
    Ok(Json(ver(&e, &nube(&e, id).unwrap_or(n))))
}

// ---------- Montar ----------

#[derive(Deserialize)]
pub struct Montaje {
    montar: bool,
}

async fn montar(n: &Nube) -> Result<(), String> {
    let base = remoto(n);
    let base = base.split_once(':').map(|x| x.1).unwrap_or("").to_string();
    crate::ayudante::pedir("nube_montar", json!({ "id": n.id, "base": base }), Duration::from_secs(30)).await.map(|_| ())
}

async fn desmontar(id: i64) -> Result<(), String> {
    crate::ayudante::pedir("nube_desmontar", json!({ "id": id }), Duration::from_secs(30)).await.map(|_| ())
}

pub async fn poner_montaje(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Montaje>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let n = nube(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa nube no existe"))?;
    let r = if p.montar { montar(&n).await } else { desmontar(id).await };
    r.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    let _ = e.0.datos.c().execute("UPDATE nubes SET montar=?2 WHERE id=?1", params![id, p.montar as i64]);
    crate::bitacora::anotar(&e, "sistema", &format!("{} {} la nube «{}» en el explorador", yo.usuario, if p.montar { "montó" } else { "desmontó" }, n.nombre), json!({ "ruta": "archivos" }));
    Ok(Json(ver(&e, &nube(&e, id).unwrap_or(n))))
}

/// Al arrancar: vuelve a montar las que estaban montadas.
pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        for n in nubes(&e).into_iter().filter(|n| n.montar && !montada(n.id)) {
            if let Err(m) = montar(&n).await {
                let _ = e.0.datos.c().execute("UPDATE nubes SET error=?2 WHERE id=?1", params![n.id, format!("No se pudo montar: {m}")]);
            }
        }
    });
}

// ---------- OAuth: Drive, OneDrive y Dropbox ----------

struct EsperaOauth {
    tipo: String,
    cliente: Cliente,
    hijo: tokio::process::Child,
    salida: Arc<Mutex<String>>,
    empezo: Instant,
}
struct TokenListo {
    tipo: String,
    token: String,
    cliente: Cliente,
    cuando: Instant,
}
static ESPERA: tokio::sync::Mutex<Option<EsperaOauth>> = tokio::sync::Mutex::const_new(None);
static LISTO: Mutex<Option<TokenListo>> = Mutex::new(None);

fn tomar_token(tipo: &str) -> Option<(String, Cliente)> {
    let mut l = LISTO.lock().unwrap_or_else(|e| e.into_inner());
    match l.take() {
        Some(t) if t.tipo == tipo && t.cuando.elapsed() < Duration::from_secs(1800) => Some((t.token, t.cliente)),
        otro => {
            *l = otro;
            None
        }
    }
}

/// Un token de rclone: un objeto JSON en una línea con `access_token`.
fn token_valido(t: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(t.trim()).map_err(|_| "rclone devolvió un token que no se entiende".to_string())?;
    if !v["access_token"].is_string() || v.to_string().len() > 8000 {
        return Err("rclone devolvió un token que no se entiende".into());
    }
    Ok(v.to_string())
}

/// Lo que rclone dejó entre «--->» y «<---End paste».
fn extraer_token(s: &str) -> Option<String> {
    let a = s.find("--->")? + 4;
    let b = s[a..].find("<---End paste")? + a;
    token_valido(s[a..b].trim()).ok()
}

/// GET a la espera de rclone en este servidor (sin seguir redirecciones). Devuelve (código, Location, cuerpo).
async fn pedir_local(ruta: &str) -> Result<(u16, Option<String>, String), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let f = async {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", PUERTO_OAUTH)).await.map_err(|_| "rclone ya no está esperando: vuelve a empezar".to_string())?;
        s.write_all(format!("GET {ruta} HTTP/1.0\r\nHost: 127.0.0.1:{PUERTO_OAUTH}\r\nConnection: close\r\n\r\n").as_bytes()).await.map_err(|e| e.to_string())?;
        let mut b = vec![];
        s.read_to_end(&mut b).await.map_err(|e| e.to_string())?;
        Ok::<_, String>(String::from_utf8_lossy(&b).into_owned())
    };
    let r = tokio::time::timeout(Duration::from_secs(20), f).await.map_err(|_| "rclone tardó demasiado en responder".to_string())??;
    let (cab, cuerpo) = r.split_once("\r\n\r\n").unwrap_or((&r, ""));
    let codigo = cab.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let loc = cab.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("location")).map(|x| x.1.trim().to_string()));
    Ok((codigo, loc, cuerpo.to_string()))
}

/// La dirección que el navegador no pudo abrir: `http://127.0.0.1:53682/?state=…&code=…` (o `localhost`).
/// Devuelve la ruta con la consulta para pedírsela a rclone aquí.
pub fn direccion_valida(d: &str) -> Option<String> {
    let d = d.trim();
    let resto = ["http://127.0.0.1:53682", "http://localhost:53682"].iter().find_map(|p| d.strip_prefix(p))?;
    let resto = if resto.starts_with('?') { format!("/{resto}") } else { resto.to_string() };
    let (ruta, consulta) = resto.split_once('?')?;
    if ruta != "/" || consulta.len() > 4000 || !consulta.chars().all(|c| c.is_ascii_alphanumeric() || "-._~%&=+/*!$',;:@".contains(c)) {
        return None;
    }
    let claves: Vec<&str> = consulta.split('&').filter_map(|p| p.split_once('=').map(|x| x.0)).collect();
    (claves.contains(&"state") && (claves.contains(&"code") || claves.contains(&"error"))).then(|| format!("/?{consulta}"))
}

#[derive(Deserialize)]
pub struct PedidoOauth {
    #[serde(default)]
    tipo: String,
    #[serde(default)]
    direccion: String,
    /// Solo Drive: ID y secreto de un cliente OAuth propio de Google Cloud (el compartido de rclone da 403 rate_limit_exceeded).
    #[serde(default)]
    cliente_id: String,
    #[serde(default)]
    cliente_secreto: String,
}

pub async fn oauth_empezar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<PedidoOauth>) -> R<Json<Value>> {
    admin(&e, &h)?;
    if !OAUTH.contains(&p.tipo.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "Esa nube no se conecta así"));
    }
    if version().await.is_none() {
        return Err(error(StatusCode::CONFLICT, FALTA));
    }
    let (ci, cs) = (p.cliente_id.trim().to_string(), p.cliente_secreto.trim().to_string());
    let cliente: Cliente = if ci.is_empty() && cs.is_empty() {
        None
    } else if p.tipo != "drive" {
        return Err(error(StatusCode::BAD_REQUEST, "El ID de cliente propio solo se usa con Google Drive"));
    } else if !cliente_id_valido(&ci) {
        return Err(error(StatusCode::BAD_REQUEST, "El ID de cliente termina en .apps.googleusercontent.com (cópialo de Google Cloud → Credenciales)"));
    } else if !cliente_secreto_valido(&cs) {
        return Err(error(StatusCode::BAD_REQUEST, "Falta el secreto del cliente (empieza por GOCSPX-, en la misma ficha de Google Cloud)"));
    } else {
        Some((ci, cs))
    };
    let mut g = ESPERA.lock().await;
    if let Some(mut x) = g.take() {
        let _ = x.hijo.kill().await;
    }
    let mut c = tokio::process::Command::new(rclone());
    // El cliente propio va por el entorno (rclone lo lee igual que de la configuración): no sale en la lista de procesos.
    if let Some((i, s)) = &cliente {
        c.env("RCLONE_DRIVE_CLIENT_ID", i).env("RCLONE_DRIVE_CLIENT_SECRET", s);
    }
    c.args(["authorize", &p.tipo, "--auth-no-open-browser"])
        .arg("--config")
        .arg(e.0.config.datos.join("secretos").join("nubes").join("authorize.conf"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut hijo = c.spawn().map_err(|_| error(StatusCode::CONFLICT, "Falta rclone en este servidor"))?;
    let salida = Arc::new(Mutex::new(String::new()));
    for flujo in [hijo.stdout.take().map(|x| Box::new(x) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), hijo.stderr.take().map(|x| Box::new(x) as Box<dyn tokio::io::AsyncRead + Unpin + Send>)].into_iter().flatten() {
        let s = salida.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncBufReadExt;
            let mut l = tokio::io::BufReader::new(flujo).lines();
            while let Ok(Some(x)) = l.next_line().await {
                let mut t = s.lock().unwrap_or_else(|e| e.into_inner());
                if t.len() < 64 * 1024 {
                    t.push_str(&x);
                    t.push('\n');
                }
            }
        });
    }
    // rclone dice «go to the following link: http://127.0.0.1:53682/auth?state=…»; esa página redirige a la de la cuenta.
    let fin = Instant::now() + Duration::from_secs(15);
    let auth = loop {
        let t = salida.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(i) = t.find(&format!("http://127.0.0.1:{PUERTO_OAUTH}/auth?")) {
            let u: String = t[i..].chars().take_while(|c| !c.is_whitespace()).collect();
            break u;
        }
        if Instant::now() > fin || hijo.try_wait().ok().flatten().is_some() {
            let _ = hijo.kill().await;
            return Err(error(StatusCode::BAD_GATEWAY, &format!("rclone no empezó la conexión: {}", mensaje_error(&t))));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let ruta = auth.trim_start_matches(&format!("http://127.0.0.1:{PUERTO_OAUTH}")).to_string();
    let enlace = match pedir_local(&ruta).await {
        Ok((c, Some(l), _)) if (300..400).contains(&c) && l.starts_with("https://") => l,
        _ => {
            let _ = hijo.kill().await;
            return Err(error(StatusCode::BAD_GATEWAY, "rclone no dio el enlace para entrar"));
        }
    };
    *g = Some(EsperaOauth { tipo: p.tipo.clone(), cliente, hijo, salida, empezo: Instant::now() });
    drop(g);
    // A los 10 minutos se deja de esperar.
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(600)).await;
        let mut g = ESPERA.lock().await;
        if g.as_ref().is_some_and(|x| x.empezo.elapsed() >= Duration::from_secs(600)) {
            if let Some(mut x) = g.take() {
                let _ = x.hijo.kill().await;
            }
        }
    });
    Ok(Json(json!({ "enlace": enlace, "tipo": p.tipo, "espera_seg": 600 })))
}

pub async fn oauth_terminar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<PedidoOauth>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let ruta = direccion_valida(&p.direccion).ok_or_else(|| {
        error(StatusCode::BAD_REQUEST, "Pega la dirección completa de la página que no abrió: empieza por http://127.0.0.1:53682/ y lleva «code=»")
    })?;
    // Una sola oportunidad: con lo que sea que pase, esta espera termina aquí.
    let mut x = ESPERA.lock().await.take().ok_or_else(|| error(StatusCode::CONFLICT, "No hay ninguna conexión esperando: vuelve a empezar"))?;
    let (codigo, _, cuerpo) = match pedir_local(&ruta).await {
        Ok(r) => r,
        Err(m) => {
            let _ = x.hijo.kill().await;
            return Err(error(StatusCode::CONFLICT, &m));
        }
    };
    // rclone escribe el token y termina.
    let empezo = Instant::now();
    let token = loop {
        let t = x.salida.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(tk) = extraer_token(&t) {
            break tk;
        }
        let termino = x.hijo.try_wait().ok().flatten().is_some();
        if empezo.elapsed() > Duration::from_secs(30) || (termino && empezo.elapsed() > Duration::from_secs(2)) {
            let _ = x.hijo.kill().await;
            let msj = if codigo >= 400 || cuerpo.to_lowercase().contains("error") { "La cuenta no dio permiso (o el enlace ya se usó): vuelve a empezar" } else { "rclone no devolvió el token: vuelve a empezar" };
            return Err(error(StatusCode::BAD_GATEWAY, msj));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    };
    let tipo = x.tipo.clone();
    let _ = x.hijo.kill().await;
    *LISTO.lock().unwrap_or_else(|e| e.into_inner()) = Some(TokenListo { tipo: tipo.clone(), token, cliente: x.cliente.take(), cuando: Instant::now() });
    Ok(Json(json!({ "listo": true, "tipo": tipo })))
}

pub async fn oauth_cancelar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    if let Some(mut x) = ESPERA.lock().await.take() {
        let _ = x.hijo.kill().await;
    }
    Ok(Json(json!({ "ok": true })))
}

// =====================================================================
// Ayudante (root): montar y desmontar
// =====================================================================

pub fn base_valida(b: &str) -> bool {
    b.len() <= 400 && !b.split('/').any(|x| x == "..") && !b.chars().any(|c| c.is_control() || c == '\\') && !b.starts_with('-')
}

pub fn atender_root(accion: &str, a: &Value, uid: u32, gid: u32) -> Result<Value, String> {
    use std::process::Command;
    let id = a["id"].as_i64().filter(|x| *x > 0 && *x < 1_000_000).ok_or("Nube no válida")?;
    let unidad = format!("crewdeck-nube-{id}");
    let p = punto(id);
    let esta = || std::fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| l.split_whitespace().nth(1) == Some(p.as_str()));
    match accion {
        "nube_montar" => {
            if esta() {
                return Ok(json!({ "punto": p }));
            }
            let base = a["base"].as_str().unwrap_or("");
            if !base_valida(base) {
                return Err("Carpeta de la nube no válida".into());
            }
            let rc = ["/usr/bin/rclone", "/usr/local/bin/rclone"].into_iter().find(|x| Ruta::new(x).exists()).ok_or_else(|| FALTA.to_string())?;
            if !Ruta::new("/dev/fuse").exists() {
                return Err("Este servidor no tiene FUSE (falta /dev/fuse)".into());
            }
            let datos = PathBuf::from(std::env::var("CREWDECK_DATOS").unwrap_or_else(|_| "/var/lib/crewdeck".into()));
            let c = conf(&datos);
            let m = std::fs::symlink_metadata(&c).map_err(|_| "Falta el archivo de las nubes".to_string())?;
            if !m.is_file() || m.len() > 1024 * 1024 || !std::fs::read_to_string(&c).unwrap_or_default().lines().any(|l| l.trim() == format!("[n{id}]")) {
                return Err("Esa nube no está conectada".into());
            }
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::create_dir_all(&p).map_err(|e| e.to_string())?;
                let _ = std::fs::set_permissions(BASE_NUBES, std::fs::Permissions::from_mode(0o755));
                let _ = std::os::unix::fs::chown(&p, Some(uid), Some(gid));
                let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700));
            }
            let cache = datos.join("cache").join("rclone").join(id.to_string());
            let _ = Command::new("systemctl").args(["reset-failed", &unidad]).output();
            crate::guardia::registrar_unidad(&unidad);
            let o = Command::new("systemd-run")
                .args([&format!("--unit={unidad}"), "--collect", "--quiet", "--description=Crewdeck: nube montada", "-p", "LimitCORE=0", &format!("--uid={uid}"), &format!("--gid={gid}")])
                .args(["-p", "Restart=on-failure", "-p", "RestartSec=15", "-p", "Nice=5"])
                .arg(rc)
                .args(["mount", &format!("n{id}:{base}"), &p, "--config"])
                .arg(&c)
                .args(["--vfs-cache-mode", "writes", "--cache-dir"])
                .arg(&cache)
                .args(["--dir-cache-time", "1m", "--umask", "077", "--log-level", "NOTICE"])
                .output()
                .map_err(|e| e.to_string())?;
            if !o.status.success() {
                return Err(format!("No se pudo montar: {}", String::from_utf8_lossy(&o.stderr).trim()));
            }
            for _ in 0..40 {
                if esta() {
                    return Ok(json!({ "punto": p }));
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            let log = Command::new("journalctl").args(["-u", &unidad, "-n", "5", "--no-pager", "-o", "cat"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
            let _ = Command::new("systemctl").args(["stop", &unidad]).output();
            Err(format!("No se montó: {}", mensaje_error(&log)))
        }
        "nube_desmontar" => {
            let _ = Command::new("systemctl").args(["stop", &unidad]).output();
            if esta() {
                let _ = Command::new("umount").args(["-l", &p]).output();
            }
            if esta() {
                return Err("No se pudo desmontar: está en uso".into());
            }
            let _ = std::fs::remove_dir(&p);
            Ok(json!({ "ok": true }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn cliente_propio_de_drive() {
        assert!(cliente_id_valido("123456789012-abcdEFG_hij-89.apps.googleusercontent.com"));
        for malo in ["", "x.apps.googleusercontent.com.evil", ".apps.googleusercontent.com", "12 34.apps.googleusercontent.com", "123-abc.apps.google.com"] {
            assert!(!cliente_id_valido(malo), "{malo}");
        }
        assert!(cliente_secreto_valido("GOCSPX-abcDEF123_-xyz"));
        assert!(!cliente_secreto_valido("corto") && !cliente_secreto_valido("GOCSPX-con espacio") && !cliente_secreto_valido("GOCSPX\nx=y"));
        // Los respaldos (root) reciben el cliente de Drive, pero nunca claves que ejecutan cosas.
        let p = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let f = filtrar(p(&[("type", "drive"), ("client_id", "1-a.apps.googleusercontent.com"), ("client_secret", "GOCSPX-xxxxxxxx"), ("token", "{}"), ("service_account_file", "/etc/shadow")])).unwrap();
        assert!(f.iter().any(|x| x.0 == "client_id") && f.iter().any(|x| x.0 == "client_secret") && !f.iter().any(|x| x.0 == "service_account_file"));
    }

    #[tokio::test]
    async fn el_cliente_va_con_su_token() {
        let d = Ruta::new("/tmp");
        let c: Cliente = Some(("1-a.apps.googleusercontent.com".into(), "GOCSPX-xxxxxxxx".into()));
        let tk = r#"{"access_token":"a"}"#;
        // Token nuevo con cliente propio: se guarda el cliente.
        let v = pares(d, "drive", &json!({}), &json!({}), Some(tk), &c, None).await.unwrap();
        assert!(v.iter().any(|x| x.0 == "client_id" && x.1 == "1-a.apps.googleusercontent.com"));
        // Cambiar otra cosa sin reconectar: conserva el cliente que tenía.
        let v2 = pares(d, "drive", &json!({}), &json!({}), None, &None, Some(&v)).await.unwrap();
        assert!(v2.iter().any(|x| x.0 == "client_secret"));
        // Reconectar con el cliente compartido: el cliente viejo no sirve para ese token, se quita.
        let v3 = pares(d, "drive", &json!({}), &json!({}), Some(tk), &None, Some(&v)).await.unwrap();
        assert!(!v3.iter().any(|x| x.0 == "client_id"));
    }

    #[test]
    fn archivo_de_claves() {
        let t = "[n1]\ntype = s3\naccess_key_id = AK\n\n[otra]\ntype = drive\ntoken = {\"a\":\"b=c\"}\n";
        let s = leer_conf(t);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].1[1], ("token".to_string(), "{\"a\":\"b=c\"}".to_string()));
        assert_eq!(leer_conf(&escribir_conf(&s)), s);
        assert!(!valor_valido("a\nb") && !valor_valido("a\rb") && valor_valido("{\"x\": 1}"));
    }

    #[test]
    fn a_root_solo_lo_conocido() {
        let p = |v: &[(&str, &str)]| v.iter().map(|x| (x.0.to_string(), x.1.to_string())).collect::<Vec<_>>();
        let r = filtrar(p(&[("type", "webdav"), ("url", "https://x"), ("bearer_token_command", "sh -c id"), ("pass", "o")])).expect("webdav");
        assert_eq!(r, p(&[("type", "webdav"), ("url", "https://x"), ("pass", "o")]));
        let r = filtrar(p(&[("type", "s3"), ("env_auth", "true"), ("shared_credentials_file", "/root/x"), ("region", "eu")])).expect("s3");
        assert_eq!(r, p(&[("type", "s3"), ("region", "eu")]));
        assert_eq!(filtrar(p(&[("type", "drive"), ("service_account_file", "/etc/shadow")])), Some(p(&[("type", "drive")])));
        for malo in [&[("type", "sftp"), ("ssh", "sh -c id")][..], &[("type", "webdav"), ("type", "sftp")][..], &[("url", "x")][..]] {
            assert!(filtrar(p(malo)).is_none());
        }
    }

    #[test]
    fn direccion_pegada() {
        assert_eq!(direccion_valida("http://127.0.0.1:53682/?state=abc&code=4/0AX-y_z"), Some("/?state=abc&code=4/0AX-y_z".into()));
        assert_eq!(direccion_valida(" http://localhost:53682/?code=x&state=y "), Some("/?code=x&state=y".into()));
        assert_eq!(direccion_valida("http://127.0.0.1:53682?state=a&error=access_denied"), Some("/?state=a&error=access_denied".into()));
        for mala in ["http://127.0.0.1:53682/?state=a", "http://127.0.0.1:53682/auth?state=a&code=b", "http://evil.com:53682/?state=a&code=b", "https://127.0.0.1:53682/?state=a&code=b",
            "http://127.0.0.1:53682/?state=a&code=b c", "http://127.0.0.1:53682/?state=a&code=b\r\nX: y", "http://127.0.0.1:53683/?state=a&code=b"] {
            assert_eq!(direccion_valida(mala), None, "{mala}");
        }
    }

    #[test]
    fn token_de_la_salida() {
        let s = "Paste the following into your remote machine --->\n{\"access_token\":\"ya29\",\"token_type\":\"Bearer\",\"expiry\":\"2026-12-21T10:00:00Z\"}\n<---End paste\n";
        assert_eq!(extraer_token(s).as_deref(), Some("{\"access_token\":\"ya29\",\"expiry\":\"2026-12-21T10:00:00Z\",\"token_type\":\"Bearer\"}"));
        assert!(extraer_token("---> {\"x\":1} <---End paste").is_none());
        assert!(token_valido("hola").is_err());
    }

    #[test]
    fn validaciones() {
        assert!(url_webdav_valida("https://nube.ejemplo.com/remote.php/dav/files/ana").is_ok());
        assert!(url_webdav_valida("http://192.168.0.20:8080/dav").is_ok() && url_webdav_valida("http://nas.local/dav").is_ok());
        assert!(url_webdav_valida("http://nube.ejemplo.com/dav").is_err() && url_webdav_valida("ftp://x").is_err());
        assert!(bucket_valido("mis-respaldos.2026") && !bucket_valido("Mayus") && !bucket_valido("ab"));
        assert!(carpeta_valida("") && carpeta_valida("Fotos/2026") && !carpeta_valida("../x") && !carpeta_valida("/abs") && !carpeta_valida("a:b"));
        assert!(base_valida("bucket/pre") && !base_valida("../etc") && !base_valida("-o") && !base_valida("a\nb"));
        let n = Nube { id: 3, nombre: "x".into(), tipo: "s3".into(), ajustes: json!({"bucket":"b","prefijo":"p/q"}), montar: false, comprobada: None, error: None, espacio: None };
        assert_eq!(remoto(&n), "n3:b/p/q");
        let n = Nube { tipo: "drive".into(), ajustes: json!({"carpeta":""}), ..n };
        assert_eq!(remoto(&n), "n3:");
    }

    #[test]
    fn errores_de_rclone() {
        assert_eq!(mensaje_error("2026/12/21 10:00:00 NOTICE : algo\n2026/12/21 10:00:00 ERROR : Fotos: error listing: Forbidden\n"), "Fotos: error listing: Forbidden");
        assert!(!mensaje_error("ERROR : token=abc123secreto").contains("abc123secreto"));
        assert!(mensaje_error("Failed to create file system: bad token").starts_with("No se pudo create file system"));
    }
}
