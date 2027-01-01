//! Tienda de apps (DISENO §5.18), primera parte: tiendas externas compatibles con CasaOS y ZimaOS.
//! Ninguna viene agregada. Una tienda es un repositorio git con `Apps/<App>/docker-compose.yml` (formato CasaOS:
//! datos extra en `x-casaos`). Se baja solo lo necesario (compose, iconos e índices), nunca las capturas.
//! Instalar = crear un proyecto compose de los de Docker (S2) ya adaptado: carpeta de datos, puertos, zona horaria.
//!
//! **Tiendas firmadas (auditoría 2026-12):** una tienda firmada trae `crewdeck-indice.json` (la huella sha256 de cada
//! archivo que usa Crewdeck), su firma `crewdeck-indice.json.minisig` (Ed25519, formato minisign, ver `firma.rs`) y su
//! clave pública `crewdeck-clave.pub`. La oficial se comprueba con la clave fijada en el binario; una externa, con la
//! que aceptó el administrador la primera vez (confianza al primer uso, con confirmación). Si la clave cambia o la firma
//! no cuadra, la tienda se queda en lo último bueno y bloqueada hasta que un administrador lo acepte. Solo se usa lo
//! que está en el índice firmado y con su huella. Las imágenes se instalan por digest (`imagen@sha256:…`), el de la
//! tienda si lo trae o el que se resuelve al instalar; el instalado se guarda y al actualizar se enseña el cambio.

use crate::api::{admin, error, Estado, R};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path as Ruta, PathBuf};
use std::time::Duration;
use yaml_rust2::{Yaml, YamlLoader};

pub(crate) const ARCHIVO_EXTRA: &str = "tienda.json";
const IDIOMAS: [&str; 6] = ["es_ES", "es_es", "es_MX", "en_US", "en_us", "en_GB"];
/// Carpetas del equipo que nunca se aceptan como carpeta de datos de las apps.
const PROHIBIDAS: [&str; 12] = ["/", "/etc", "/usr", "/bin", "/sbin", "/lib", "/boot", "/proc", "/sys", "/dev", "/root", "/var/lib/crewdeck"];

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS tiendas (
           id INTEGER PRIMARY KEY, nombre TEXT NOT NULL, url TEXT NOT NULL UNIQUE, rama TEXT,
           actualizada INTEGER, apps INTEGER NOT NULL DEFAULT 0, error TEXT, creada INTEGER NOT NULL);",
    )?;
    // Columna añadida después (la tienda oficial): en bases antiguas falla si ya existe, y no pasa nada.
    let _ = c.execute("ALTER TABLE tiendas ADD COLUMN oficial INTEGER NOT NULL DEFAULT 0", []);
    // Firma (auditoría 2026-12): clave aceptada, clave nueva pendiente de aceptar, estado y fecha del índice firmado.
    let _ = c.execute("ALTER TABLE tiendas ADD COLUMN clave TEXT", []);
    let _ = c.execute("ALTER TABLE tiendas ADD COLUMN clave_nueva TEXT", []);
    let _ = c.execute("ALTER TABLE tiendas ADD COLUMN firma TEXT", []);
    let _ = c.execute("ALTER TABLE tiendas ADD COLUMN firmada_en INTEGER", []);
    Ok(())
}

// ---------- Tienda oficial y puesta al día automática ----------

/// Repositorio de la tienda oficial (formato CasaOS). Vacío = sin tienda oficial. Se puede cambiar con
/// `CREWDECK_TIENDA_OFICIAL` en el entorno del servicio (por ejemplo, un Forgejo de la red de casa); `no` la desactiva.
const TIENDA_OFICIAL: &str = "https://github.com/AxelFMoreno/crewdeck-apps";
/// Clave pública (línea base64 del `.pub` de minisign) con la que se comprueba la tienda oficial. Vacía hasta que
/// el responsable genere la de verdad (DISENO §5.18: `crewdeck tienda clave`); se puede poner con `CREWDECK_TIENDA_OFICIAL_CLAVE`.
/// Sin clave, la tienda oficial no se usa: nunca se acepta sin firma.
const CLAVE_OFICIAL: &str = "RWTDCRNy/b+kyLv2XzsCFMJr9wpaFIO2EXofIaXqu+V1Nb1ZPi+mlc2d";

fn clave_oficial() -> Option<crate::firma::Publica> {
    let c = std::env::var("CREWDECK_TIENDA_OFICIAL_CLAVE").unwrap_or_else(|_| CLAVE_OFICIAL.to_string());
    crate::firma::Publica::leer(&c).ok()
}

/// Archivos de la firma, en la raíz del repositorio.
pub const INDICE_FIRMADO: &str = "crewdeck-indice.json";
pub const FIRMA: &str = "crewdeck-indice.json.minisig";
pub const CLAVE_PUB: &str = "crewdeck-clave.pub";
/// Cada cuánto se ponen al día solas todas las tiendas.
const CADA: Duration = Duration::from_secs(12 * 3600);
const QUITADA: &str = "tienda_oficial_quitada";

fn url_oficial() -> Option<String> {
    let u = std::env::var("CREWDECK_TIENDA_OFICIAL").unwrap_or_else(|_| TIENDA_OFICIAL.to_string());
    let u = u.trim().to_string();
    (!u.is_empty() && u != "no" && url_permitida(&u, true)).then_some(u)
}

/// Agrega la tienda oficial si falta (y el administrador no la quitó) o le cambia la dirección si cambió.
async fn asegurar_oficial(e: &Estado) -> Option<i64> {
    let url = url_oficial()?;
    let actual: Option<(i64, String)> = e.0.datos.c().query_row("SELECT id,url FROM tiendas WHERE oficial=1", [], |r| Ok((r.get(0)?, r.get(1)?))).ok();
    match actual {
        Some((id, u)) if u == url => Some(id),
        Some((id, _)) => {
            // Otra dirección = otro repositorio: fuera la copia y el índice viejos (si no, se verían sus apps).
            let _ = e.0.datos.c().execute("UPDATE tiendas SET url=?1, apps=0, actualizada=NULL, error=NULL WHERE id=?2", params![url, id]);
            let _ = std::fs::remove_dir_all(dir_tiendas(e).join(id.to_string()));
            Some(id)
        }
        None if e.0.datos.ajuste(QUITADA).is_some() => None,
        None => {
            let c = e.0.datos.c();
            // Si ya estaba agregada a mano como externa, pasa a ser la oficial.
            if c.execute("UPDATE tiendas SET oficial=1, nombre='Crewdeck' WHERE url=?1", [&url]).unwrap_or(0) == 0 {
                c.execute("INSERT INTO tiendas (nombre,url,creada,oficial) VALUES ('Crewdeck',?1,?2,1)", params![url, crate::datos::ahora()]).ok()?;
            }
            c.query_row("SELECT id FROM tiendas WHERE oficial=1", [], |r| r.get(0)).ok()
        }
    }
}

/// Tarea de fondo: al minuto de arrancar y luego cada 12 h, agrega la oficial si falta y pone al día todas las tiendas.
pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            asegurar_oficial(&e).await;
            for t in tiendas(&e) {
                let (Some(id), Some(url)) = (t["id"].as_i64(), t["url"].as_str()) else { continue };
                if let Err(x) = poner_al_dia(&e, id, url).await {
                    eprintln!("Tienda {}: {}", t["nombre"].as_str().unwrap_or("?"), x.1);
                }
            }
            let n = actualizaciones_pendientes(&e).len();
            if n > 0 {
                eprintln!("Tienda: {n} app(s) con versión nueva");
            }
            tokio::time::sleep(CADA).await;
        }
    });
}

// ---------- YAML → JSON ----------

fn yaml_a_json(y: &Yaml) -> Value {
    match y {
        Yaml::Real(s) => s.parse::<f64>().map(|f| json!(f)).unwrap_or(json!(s)),
        Yaml::Integer(i) => json!(i),
        Yaml::String(s) => json!(s),
        Yaml::Boolean(b) => json!(b),
        Yaml::Array(a) => Value::Array(a.iter().map(yaml_a_json).collect()),
        Yaml::Hash(h) => {
            let mut m = Map::new();
            for (k, v) in h {
                let clave = match k {
                    Yaml::String(s) => s.clone(),
                    Yaml::Integer(i) => i.to_string(),
                    Yaml::Real(s) => s.clone(),
                    Yaml::Boolean(b) => b.to_string(),
                    _ => continue,
                };
                m.insert(clave, yaml_a_json(v));
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

pub fn leer_compose(texto: &str) -> Result<Value, String> {
    let docs = YamlLoader::load_from_str(texto).map_err(|e| format!("YAML no válido: {e}"))?;
    let v = docs.first().map(yaml_a_json).unwrap_or(Value::Null);
    if !v["services"].is_object() {
        return Err("No es un archivo compose (falta services)".into());
    }
    Ok(v)
}

/// Texto en el idioma de la persona (español si hay; si no, inglés; si no, el primero).
pub(crate) fn texto(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Object(m) => IDIOMAS.iter().find_map(|i| m.get(*i).and_then(|x| x.as_str())).or_else(|| m.values().find_map(|x| x.as_str())).map(|s| s.trim().to_string()),
        _ => None,
    }
}

/// Huella del compose de la tienda: si cambia, hay una actualización.
pub(crate) fn huella(texto: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(texto.as_bytes()))[..16].to_string()
}

// ---------- Tiendas en disco ----------

fn dir_tiendas(e: &Estado) -> PathBuf {
    e.0.config.datos.join("tiendas")
}

fn dir_repo(e: &Estado, id: i64) -> PathBuf {
    dir_tiendas(e).join(id.to_string()).join("repo")
}

fn url_valida(u: &str) -> bool {
    url_permitida(u, false)
}

/// `https://` sin usuario; `http://` solo para la oficial puesta por quien instala (un Forgejo de casa, sin TLS).
fn url_permitida(u: &str, http: bool) -> bool {
    let resto = u.strip_prefix("https://").or_else(|| if http { u.strip_prefix("http://") } else { None });
    let Some(resto) = resto else { return false };
    u.len() <= 300 && !resto.contains('@') && !u.chars().any(|c| c.is_whitespace() || c.is_control()) && resto.split('/').next().is_some_and(|h| !h.is_empty())
}

fn nombre_de_url(u: &str) -> String {
    u.trim_end_matches('/').trim_end_matches(".git").rsplit('/').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/")
}

async fn git(dir: &Ruta, args: &[&str], segundos: u64) -> Result<String, String> {
    // core.symlinks=false: un enlace de la tienda queda como archivo de texto (no deja leer archivos del equipo).
    let mut todos = vec!["-c", "core.hooksPath=/dev/null", "-c", "core.symlinks=false", "-c", "protocol.allow=never", "-c", "protocol.https.allow=always", "-c", "credential.helper="];
    // http solo si es la oficial que configuró quien instaló el equipo.
    if url_oficial().is_some_and(|u| u.starts_with("http://")) {
        todos.extend_from_slice(&["-c", "protocol.http.allow=always"]);
    }
    todos.extend_from_slice(args);
    let o = tokio::time::timeout(
        Duration::from_secs(segundos),
        tokio::process::Command::new("git").args(&todos).current_dir(dir).env("GIT_TERMINAL_PROMPT", "0").env("GIT_ASKPASS", "/bin/false").stdin(std::process::Stdio::null()).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| "La descarga de la tienda tardó demasiado".to_string())?
    .map_err(|e| format!("No se pudo ejecutar git: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).to_string())
    } else {
        let m: String = String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("git falló").chars().take(300).collect();
        // Un repositorio que no existe (o privado) pide usuario: decirlo claro.
        Err(if m.contains("could not read Username") || m.contains("not found") || m.contains("Authentication failed") {
            "no se encontró el repositorio (¿la dirección es correcta y es público?)".into()
        } else {
            m
        })
    }
}

/// Baja (o pone al día) solo lo que hace falta: índices, compose e iconos.
async fn descargar(e: &Estado, id: i64, url: &str) -> Result<(), String> {
    let repo = dir_repo(e, id);
    let base = repo.parent().ok_or("ruta")?.to_path_buf();
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    const PATRONES: [&str; 10] = ["sparse-checkout", "set", "--no-cone", "/*.json", "/Apps/*/docker-compose.yml", "/Apps/*/icon.png", "/*/docker-compose.yml", "/*/icon.png", "/crewdeck-indice.json.minisig", "/crewdeck-clave.pub"];
    if repo.join(".git").is_dir() {
        git(&repo, &["fetch", "--depth", "1", "--filter=blob:none", "--no-recurse-submodules", "origin", "HEAD"], 300).await?;
        // Copias de antes de la firma: que también bajen la firma y la clave.
        git(&repo, &PATRONES, 60).await?;
        git(&repo, &["reset", "--hard", "--quiet", "FETCH_HEAD"], 120).await?;
    } else {
        let _ = std::fs::remove_dir_all(&repo);
        git(&base, &["clone", "--quiet", "--depth", "1", "--filter=blob:none", "--no-checkout", "--no-recurse-submodules", url, "repo"], 300).await?;
        git(&repo, &PATRONES, 60).await?;
        git(&repo, &["checkout", "--quiet"], 300).await?;
    }
    Ok(())
}

// ---------- Firma ----------

/// Archivos que usa Crewdeck de una tienda (los que tiene que cubrir la firma), relativos a la raíz del repositorio.
pub fn archivos_usados(repo: &Ruta) -> Vec<String> {
    let mut v = vec![];
    for x in std::fs::read_dir(repo).into_iter().flatten().flatten() {
        let n = x.file_name().to_string_lossy().to_string();
        if n.ends_with(".json") && n != INDICE_FIRMADO && x.path().is_file() {
            v.push(n);
        }
    }
    let apps = carpeta_apps(repo);
    let prefijo = if apps != repo { "Apps/" } else { "" };
    for x in std::fs::read_dir(&apps).into_iter().flatten().flatten() {
        let n = x.file_name().to_string_lossy().to_string();
        if !app_valida(&n) || !x.path().is_dir() {
            continue;
        }
        for f in ["docker-compose.yml", "icon.png"] {
            if x.path().join(f).is_file() {
                v.push(format!("{prefijo}{n}/{f}"));
            }
        }
    }
    v.sort();
    v
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(b))
}

/// El índice firmado de una tienda: huella de cada archivo usado.
pub fn hacer_indice(repo: &Ruta) -> Result<Value, String> {
    let mut m = Map::new();
    for r in archivos_usados(repo) {
        let b = leer_de_tienda(&repo.join(&r)).map_err(|e| format!("{r}: {e}"))?;
        m.insert(r, json!(sha256_hex(&b)));
    }
    Ok(json!({ "formato": 1, "fecha": crate::datos::ahora(), "archivos": m }))
}

/// Resultado de comprobar la copia bajada de una tienda.
#[derive(Debug, PartialEq)]
enum Firma {
    /// Firmada con la clave aceptada: huellas permitidas y fecha del índice.
    Buena(HashMap<String, String>, Option<i64>),
    /// Tienda externa sin firma (y nunca la tuvo): se usa con aviso.
    SinFirma,
    /// Primera vez que se ve firmada: su clave espera a que un administrador la acepte.
    PorConfirmar(String),
    /// La clave cambió (firma buena con otra clave): bloqueada hasta que se acepte.
    ClaveCambiada(String),
    /// Firma que no cuadra, archivos cambiados, índice más viejo o sin firma cuando la tenía.
    Mala(String),
}

/// Comprueba la copia de `repo` con la clave fijada (`fijada`: la del binario para la oficial, o la aceptada).
fn comprobar_firma(repo: &Ruta, fijada: Option<&crate::firma::Publica>, oficial: bool, fecha_antes: Option<i64>) -> Firma {
    let leer = |n: &str| leer_de_tienda(&repo.join(n)).ok();
    let (indice, firma) = (leer(INDICE_FIRMADO), leer(FIRMA).and_then(|b| String::from_utf8(b).ok()));
    let propia = leer(CLAVE_PUB).and_then(|b| String::from_utf8(b).ok()).and_then(|t| crate::firma::Publica::leer(&t).ok());
    let (Some(indice), Some(firma)) = (indice, firma) else {
        return match (oficial, fijada) {
            (true, _) => Firma::Mala("La tienda oficial no está firmada".into()),
            (false, Some(_)) => Firma::Mala("La tienda estaba firmada y ahora no trae firma".into()),
            (false, None) => Firma::SinFirma,
        };
    };
    let Some(clave) = fijada else {
        if oficial {
            return Firma::Mala("Este Crewdeck no tiene la clave de la tienda oficial".into());
        }
        return match propia {
            Some(p) if p.verificar(&indice, &firma).is_ok() => Firma::PorConfirmar(p.base64()),
            Some(_) => Firma::Mala("La firma de la tienda no cuadra con su propia clave".into()),
            None => Firma::Mala("La tienda trae firma pero no su clave pública (crewdeck-clave.pub)".into()),
        };
    };
    if let Err(m) = clave.verificar(&indice, &firma) {
        return match propia {
            Some(p) if !oficial && p != *clave && p.verificar(&indice, &firma).is_ok() => Firma::ClaveCambiada(p.base64()),
            _ => Firma::Mala(m),
        };
    }
    let Ok(v) = serde_json::from_slice::<Value>(&indice) else { return Firma::Mala("El índice firmado no se puede leer".into()) };
    if v["formato"] != 1 {
        return Firma::Mala("Formato de índice firmado desconocido".into());
    }
    // Sin fecha no se puede saber si es una copia vieja: no vale (segunda auditoría 2026-12).
    let Some(n) = v["fecha"].as_i64().filter(|n| *n > 0) else {
        return Firma::Mala("El índice firmado no trae su fecha (crewdeck tienda firmar la pone)".into());
    };
    let fecha = Some(n);
    if let Some(a) = fecha_antes {
        if n < a {
            return Firma::Mala("El índice firmado es más viejo que el que ya se tenía (¿alguien sirve una copia antigua?)".into());
        }
    }
    let m: HashMap<String, String> = v["archivos"].as_object().into_iter().flatten().filter_map(|(k, h)| Some((k.clone(), h.as_str()?.to_lowercase()))).collect();
    // Todo lo que se usa tiene que estar en el índice y con su huella (lo que sobra en el índice da igual).
    for r in archivos_usados(repo) {
        let Ok(b) = leer_de_tienda(&repo.join(&r)) else { continue };
        match m.get(&r) {
            Some(h) if *h == sha256_hex(&b) => {}
            Some(_) => return Firma::Mala(format!("{r} no coincide con el índice firmado")),
            // Un archivo que no está en el índice no se usa (no se indexa ni se instala).
            None => {}
        }
    }
    Firma::Buena(m, fecha)
}

fn archivo_firmas(e: &Estado, id: i64) -> PathBuf {
    dir_tiendas(e).join(id.to_string()).join("firmado.json")
}

/// Lo que se puede usar de una tienda: `Ok(None)` cualquier archivo (externa sin firma), `Ok(Some(huellas))` solo lo
/// firmado, `Err` nada (pendiente de aceptar su clave o sin comprobar).
fn permitidos(e: &Estado, tid: i64) -> Result<Option<HashMap<String, String>>, String> {
    let (oficial, clave, firma): (bool, Option<String>, Option<String>) = e
        .0
        .datos
        .c()
        .query_row("SELECT oficial,clave,firma FROM tiendas WHERE id=?1", [tid], |r| Ok((r.get::<_, i64>(0)? == 1, r.get(1)?, r.get(2)?)))
        .map_err(|_| "Esa tienda no existe".to_string())?;
    if oficial || clave.is_some() {
        let m: HashMap<String, String> = std::fs::read(archivo_firmas(e, tid)).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or("Esta tienda aún no tiene una copia firmada comprobada")?;
        return Ok(Some(m));
    }
    match firma.as_deref() {
        Some("sin_firma") => Ok(None),
        Some("por_confirmar") => Err("Esta tienda está firmada: acepta su clave antes de usarla".into()),
        _ => Err("Esta tienda aún no se ha comprobado".into()),
    }
}

/// ¿Se puede usar este archivo de la tienda? (ruta relativa a la raíz del repositorio)
fn archivo_firmado(permit: &Option<HashMap<String, String>>, rel: &str, b: &[u8]) -> bool {
    permit.as_ref().is_none_or(|m| m.get(rel).is_some_and(|h| *h == sha256_hex(b)))
}

fn rel_app(e: &Estado, tid: i64, app: &str, archivo: &str) -> String {
    if dir_repo(e, tid).join("Apps").is_dir() { format!("Apps/{app}/{archivo}") } else { format!("{app}/{archivo}") }
}

/// El compose de una app, solo si la firma lo cubre.
pub(crate) fn leer_compose_app(e: &Estado, tid: i64, app: &str) -> R<String> {
    let d = archivo_app(e, tid, app)?;
    let permit = permitidos(e, tid).map_err(|m| error(StatusCode::CONFLICT, &m))?;
    let b = leer_de_tienda(&d.join("docker-compose.yml")).map_err(|_| error(StatusCode::NOT_FOUND, "No se pudo leer la app"))?;
    if !archivo_firmado(&permit, &rel_app(e, tid, app, "docker-compose.yml"), &b) {
        return Err(error(StatusCode::CONFLICT, "Esta app no coincide con el índice firmado de la tienda"));
    }
    String::from_utf8(b).map_err(|_| error(StatusCode::NOT_FOUND, "No se pudo leer la app"))
}

/// Carpeta de apps de un repositorio: `Apps/` (CasaOS) o la raíz (tiendas propias sencillas).
fn carpeta_apps(repo: &Ruta) -> PathBuf {
    if repo.join("Apps").is_dir() { repo.join("Apps") } else { repo.to_path_buf() }
}

fn app_valida(n: &str) -> bool {
    !n.is_empty() && n.len() <= 80 && !n.starts_with('.') && n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

pub(crate) fn resumen_app(carpeta: &str, v: &Value, icono: bool) -> Value {
    let x = &v["x-casaos"];
    json!({
        "app": carpeta,
        "id": x["id"],
        "titulo": texto(&x["title"]).unwrap_or_else(|| carpeta.to_string()),
        "lema": texto(&x["tagline"]),
        "categoria": x["category"].as_str().unwrap_or("Otras"),
        "autor": x["developer"].as_str().or(x["author"].as_str()),
        "arquitecturas": x["architectures"],
        "icono": icono,
        "codigo": v["x-crewdeck"]["fuente"].is_object(),
    })
}

fn indexar(e: &Estado, id: i64) -> Result<Vec<Value>, String> {
    let dir = carpeta_apps(&dir_repo(e, id));
    let permit = permitidos(e, id)?;
    let mut v = vec![];
    for x in std::fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten() {
        let n = x.file_name().to_string_lossy().to_string();
        let f = x.path().join("docker-compose.yml");
        if !app_valida(&n) || !f.is_file() {
            continue;
        }
        // Solo lo que cubre la firma (en una tienda firmada).
        let Ok(b) = leer_de_tienda(&f) else { continue };
        if !archivo_firmado(&permit, &rel_app(e, id, &n, "docker-compose.yml"), &b) {
            continue;
        }
        let Ok(t) = String::from_utf8(b) else { continue };
        let Ok(c) = leer_compose(&t) else { continue };
        let icono = leer_de_tienda(&x.path().join("icon.png")).is_ok_and(|b| archivo_firmado(&permit, &rel_app(e, id, &n, "icon.png"), &b));
        v.push(resumen_app(&n, &c, icono));
    }
    v.sort_by_key(|a| a["titulo"].as_str().unwrap_or("").to_lowercase());
    let destacadas: Vec<Value> = ["featured-apps.json", "recommend-list.json"]
        .iter()
        .filter_map(|f| leer_de_tienda(&dir_repo(e, id).join(f)).ok().filter(|b| archivo_firmado(&permit, f, b)))
        .filter_map(|s| serde_json::from_slice::<Value>(&s).ok())
        .flat_map(|j| j.as_array().cloned().unwrap_or_default())
        .filter_map(|x| x.as_str().map(String::from).or_else(|| x["appid"].as_str().map(String::from)))
        .map(Value::from)
        .collect();
    let indice = json!({ "apps": v, "destacadas": destacadas });
    std::fs::write(dir_tiendas(e).join(id.to_string()).join("indice.json"), indice.to_string()).map_err(|e| e.to_string())?;
    Ok(v)
}

fn indice(e: &Estado, id: i64) -> Value {
    std::fs::read_to_string(dir_tiendas(e).join(id.to_string()).join("indice.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({ "apps": [], "destacadas": [] }))
}

pub(crate) async fn poner_al_dia(e: &Estado, id: i64, url: &str) -> R<usize> {
    let repo = dir_repo(e, id);
    // Lo último bueno, para volver a ello si la copia nueva no pasa la firma.
    let antes = if repo.join(".git").is_dir() { git(&repo, &["rev-parse", "HEAD"], 30).await.ok().map(|s| s.trim().to_string()) } else { None };
    let r = match descargar(e, id, url).await {
        Ok(()) => match comprobar_y_guardar(e, id).await {
            Ok(true) => {
                let e2 = e.clone();
                tokio::task::spawn_blocking(move || indexar(&e2, id)).await.unwrap_or_else(|_| Err("fallo al leer las apps".into()))
            }
            // Clave por confirmar: nada que usar todavía.
            Ok(false) => Ok(vec![]),
            Err(m) => {
                if let Some(a) = antes.filter(|a| a.len() == 40 && a.bytes().all(|b| b.is_ascii_hexdigit())) {
                    let _ = git(&repo, &["reset", "--hard", "--quiet", &a], 120).await;
                }
                let _ = e.0.datos.c().execute("UPDATE tiendas SET error=?1 WHERE id=?2", params![m, id]);
                return Err(error(StatusCode::CONFLICT, &format!("Tienda bloqueada: {m}")));
            }
        },
        Err(m) => Err(m),
    };
    let c = e.0.datos.c();
    match r {
        Ok(v) => {
            let _ = c.execute("UPDATE tiendas SET actualizada=?1, apps=?2, error=NULL WHERE id=?3", params![crate::datos::ahora(), v.len() as i64, id]);
            Ok(v.len())
        }
        Err(m) => {
            let _ = c.execute("UPDATE tiendas SET error=?1 WHERE id=?2", params![m, id]);
            Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo bajar la tienda: {m}")))
        }
    }
}

/// Comprueba la firma de la copia recién bajada y guarda el estado. `Ok(true)`: se puede indexar; `Ok(false)`: espera a
/// que se acepte su clave; `Err`: bloqueada (el que llama vuelve a lo último bueno).
async fn comprobar_y_guardar(e: &Estado, id: i64) -> Result<bool, String> {
    let (oficial, clave, antes): (bool, Option<String>, Option<i64>) = e
        .0
        .datos
        .c()
        .query_row("SELECT oficial,clave,firmada_en FROM tiendas WHERE id=?1", [id], |r| Ok((r.get::<_, i64>(0)? == 1, r.get(1)?, r.get(2)?)))
        .map_err(|_| "Esa tienda no existe".to_string())?;
    let fijada = if oficial { clave_oficial() } else { clave.as_deref().and_then(|c| crate::firma::Publica::leer(c).ok()) };
    let repo = dir_repo(e, id);
    let r = tokio::task::spawn_blocking(move || comprobar_firma(&repo, fijada.as_ref(), oficial, antes)).await.map_err(|_| "fallo al comprobar la firma".to_string())?;
    let c = e.0.datos.c();
    match r {
        Firma::Buena(m, fecha) => {
            std::fs::write(archivo_firmas(e, id), serde_json::to_vec(&m).unwrap_or_default()).map_err(|e| e.to_string())?;
            let _ = c.execute("UPDATE tiendas SET firma='firmada', clave_nueva=NULL, firmada_en=COALESCE(?1, firmada_en) WHERE id=?2", params![fecha, id]);
            Ok(true)
        }
        Firma::SinFirma => {
            let _ = std::fs::remove_file(archivo_firmas(e, id));
            let _ = c.execute("UPDATE tiendas SET firma='sin_firma', clave_nueva=NULL WHERE id=?1", [id]);
            Ok(true)
        }
        Firma::PorConfirmar(k) => {
            let _ = c.execute("UPDATE tiendas SET firma='por_confirmar', clave_nueva=?1, error=NULL WHERE id=?2", params![k, id]);
            Ok(false)
        }
        Firma::ClaveCambiada(k) => {
            let _ = c.execute("UPDATE tiendas SET firma='clave_cambiada', clave_nueva=?1 WHERE id=?2", params![k, id]);
            Err("la clave de la tienda cambió; un administrador tiene que aceptarla".into())
        }
        Firma::Mala(m) => {
            let _ = c.execute("UPDATE tiendas SET firma='firma_mala' WHERE id=?1", [id]);
            Err(m)
        }
    }
}

#[derive(Deserialize)]
pub struct AceptarClave {
    clave: String,
    #[serde(default, alias = "mi_contrasena")]
    contrasena: String,
}

/// `POST /api/tienda/tiendas/{id}/clave` (administrador, con su contraseña): acepta la clave nueva de una tienda
/// externa (la primera vez o tras un cambio). Tiene que ser exactamente la que se enseñó.
pub async fn aceptar_clave(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<AceptarClave>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.contrasena)?;
    let t = tienda(&e, id)?;
    if t["oficial"] == true {
        return Err(error(StatusCode::BAD_REQUEST, "La clave de la tienda oficial va fijada en Crewdeck: no se cambia desde aquí"));
    }
    let nueva = t["clave_nueva"].as_str().filter(|k| *k == p.clave.trim()).ok_or_else(|| error(StatusCode::CONFLICT, "Esa no es la clave pendiente de esta tienda"))?.to_string();
    let antes = t["clave"].as_str().map(String::from);
    // Clave distinta = otra firma: se empieza de cero la fecha del índice.
    e.0.datos.c().execute("UPDATE tiendas SET clave=?1, clave_nueva=NULL, firmada_en=NULL WHERE id=?2", params![nueva, id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    crate::bitacora::anotar(
        &e,
        "sistema",
        &format!("{} aceptó {} de la tienda «{}»", yo.usuario, if antes.is_some() { "la clave nueva" } else { "la clave" }, t["nombre"].as_str().unwrap_or("")),
        json!({ "ruta": "tienda" }),
    );
    let n = poner_al_dia(&e, id, t["url"].as_str().unwrap_or("")).await?;
    Ok(Json(json!({ "id": id, "apps": n })))
}

/// Un índice firmado de hace más de 90 días se marca como viejo.
const FIRMA_VIEJA_SEG: i64 = 90 * 24 * 3600;

fn tiendas(e: &Estado) -> Vec<Value> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT id,nombre,url,actualizada,apps,error,creada,oficial,clave,clave_nueva,firma,firmada_en FROM tiendas ORDER BY oficial DESC, id") else { return vec![] };
    let id_de = |k: &Option<String>| k.as_deref().and_then(|k| crate::firma::Publica::leer(k).ok()).map(|p| p.id_texto());
    let v = q
        .query_map([], |r| {
            let oficial = r.get::<_, i64>(7)? == 1;
            let clave: Option<String> = if oficial { clave_oficial().map(|p| p.base64()) } else { r.get(8)? };
            let nueva: Option<String> = r.get(9)?;
            Ok(json!({ "id": r.get::<_, i64>(0)?, "nombre": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?, "actualizada": r.get::<_, Option<i64>>(3)?,
                       "apps": r.get::<_, i64>(4)?, "error": r.get::<_, Option<String>>(5)?, "creada": r.get::<_, i64>(6)?, "oficial": oficial,
                       "firma": r.get::<_, Option<String>>(10)?, "clave_id": id_de(&clave), "clave": clave, "clave_nueva": nueva, "clave_nueva_id": id_de(&nueva),
                       // Firmada hace mucho: puede que alguien sirva una copia vieja congelada (la web avisa).
                       "firmada_en": r.get::<_, Option<i64>>(11)?, "firma_vieja": r.get::<_, Option<i64>>(11)?.is_some_and(|f| crate::datos::ahora() - f > FIRMA_VIEJA_SEG) }))
        })
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    v
}

pub(crate) fn tienda(e: &Estado, id: i64) -> R<Value> {
    tiendas(e).into_iter().find(|t| t["id"] == id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa tienda no existe"))
}

pub async fn lista_tiendas(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let quitada = url_oficial().is_some() && e.0.datos.ajuste(QUITADA).is_some();
    Ok(Json(json!({ "tiendas": tiendas(&e), "aviso": AVISO, "cada_horas": CADA.as_secs() / 3600, "oficial_quitada": quitada })))
}

/// Vuelve a agregar la tienda oficial (si el administrador la había quitado).
pub async fn poner_oficial(State(e): State<Estado>, h: HeaderMap) -> R<(StatusCode, Json<Value>)> {
    admin(&e, &h)?;
    if url_oficial().is_none() {
        return Err(error(StatusCode::NOT_FOUND, "Este equipo no tiene tienda oficial configurada"));
    }
    let _ = e.0.datos.c().execute("DELETE FROM ajustes WHERE clave=?1", [QUITADA]);
    let id = asegurar_oficial(&e).await.ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo agregar la tienda oficial"))?;
    let n = poner_al_dia(&e, id, &tienda(&e, id)?["url"].as_str().unwrap_or("").to_string()).await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "apps": n }))))
}

/// Apps instaladas desde una tienda que tienen versión nueva (para el aviso de Inicio).
fn actualizaciones_pendientes(e: &Estado) -> Vec<Value> {
    let nombres: HashMap<i64, String> = tiendas(e).iter().filter_map(|t| Some((t["id"].as_i64()?, t["nombre"].as_str()?.to_string()))).collect();
    let mut v: Vec<Value> = instaladas_con_datos(e)
        .into_iter()
        .filter(|((tid, app), (_, d))| hay_actualizacion(e, *tid, app, d) == Some(true))
        .map(|((tid, app), (proyecto, _))| {
            let titulo = indice(e, tid)["apps"].as_array().and_then(|a| a.iter().find(|x| x["app"] == app.as_str()).and_then(|x| x["titulo"].as_str().map(String::from))).unwrap_or_else(|| app.clone());
            json!({ "tienda": tid, "tienda_nombre": nombres.get(&tid), "app": app, "titulo": titulo, "proyecto": proyecto })
        })
        .collect();
    v.sort_by_key(|a| a["titulo"].as_str().unwrap_or("").to_lowercase());
    v
}

pub async fn actualizaciones(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let e2 = e.clone();
    let apps = tokio::task::spawn_blocking(move || actualizaciones_pendientes(&e2)).await.unwrap_or_default();
    Ok(Json(json!({ "apps": apps })))
}

const AVISO: &str = "Las apps de tiendas externas no las revisa Crewdeck. Antes de instalar, mira qué permisos pide cada una.";

#[derive(Deserialize)]
pub struct NuevaTienda {
    url: String,
    #[serde(default)]
    entiendo: bool,
}

pub async fn agregar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<NuevaTienda>) -> R<(StatusCode, Json<Value>)> {
    admin(&e, &h)?;
    let url = p.url.trim().to_string();
    if !url_valida(&url) {
        return Err(error(StatusCode::BAD_REQUEST, "La dirección debe empezar por https:// (sin usuario ni contraseña)"));
    }
    if !p.entiendo {
        return Err(error(StatusCode::PRECONDITION_REQUIRED, AVISO));
    }
    let id = {
        let c = e.0.datos.c();
        c.execute("INSERT INTO tiendas (nombre,url,creada) VALUES (?1,?2,?3)", params![nombre_de_url(&url), url, crate::datos::ahora()])
            .map_err(|_| error(StatusCode::CONFLICT, "Esa tienda ya está agregada"))?;
        c.last_insert_rowid()
    };
    match poner_al_dia(&e, id, &url).await {
        Ok(n) => {
            let t = tienda(&e, id)?;
            Ok((StatusCode::CREATED, Json(json!({ "id": id, "apps": n, "firma": t["firma"], "clave_nueva": t["clave_nueva"], "clave_nueva_id": t["clave_nueva_id"] }))))
        }
        Err(x) => {
            let _ = e.0.datos.c().execute("DELETE FROM tiendas WHERE id=?1", [id]);
            let _ = std::fs::remove_dir_all(dir_tiendas(&e).join(id.to_string()));
            Err(x)
        }
    }
}

pub async fn actualizar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let t = tienda(&e, id)?;
    let n = poner_al_dia(&e, id, t["url"].as_str().unwrap_or("")).await?;
    Ok(Json(json!({ "id": id, "apps": n })))
}

pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    if tienda(&e, id)?["oficial"] == true {
        // Que no vuelva sola en la siguiente puesta al día.
        let _ = e.0.datos.poner_ajuste(QUITADA, "1");
    }
    e.0.datos.c().execute("DELETE FROM tiendas WHERE id=?1", [id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo quitar"))?;
    let _ = std::fs::remove_dir_all(dir_tiendas(&e).join(id.to_string()));
    // Las apps ya instaladas siguen funcionando: son proyectos de Docker.
    Ok(Json(json!({ "id": id, "quitada": true })))
}

// ---------- Catálogo ----------

/// Apps instaladas desde la tienda: (tienda, app) → proyecto.
fn instaladas(e: &Estado) -> HashMap<(i64, String), String> {
    instaladas_con_datos(e).into_iter().map(|(k, (p, _))| (k, p)).collect()
}

/// Proyecto de Docker → ruta del icono de su app en la tienda (solo las instaladas desde una tienda que traen icono).
pub(crate) fn iconos_por_proyecto(e: &Estado) -> HashMap<String, String> {
    instaladas(e)
        .into_iter()
        .filter(|((t, a), _)| app_valida(a) && carpeta_apps(&dir_repo(e, *t)).join(a).join("icon.png").is_file())
        .map(|((t, a), p)| (p, format!("/api/tienda/apps/{t}/{a}/icono")))
        .collect()
}

/// Igual, con lo que se guardó al instalar (`tienda.json`).
fn instaladas_con_datos(e: &Estado) -> HashMap<(i64, String), (String, Value)> {
    let mut m = HashMap::new();
    for d in std::fs::read_dir(crate::docker::dir_proyectos(e)).into_iter().flatten().flatten() {
        let Some(x) = std::fs::read_to_string(d.path().join(ARCHIVO_EXTRA)).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { continue };
        if d.path().join("compose.yaml").is_file() && !d.path().join(crate::docker::SIN_ARRANCAR).exists() {
            if let (Some(t), Some(a)) = (x["tienda"].as_i64(), x["app"].as_str()) {
                m.insert((t, a.to_string()), (d.file_name().to_string_lossy().to_string(), x.clone()));
            }
        }
    }
    m
}

/// ¿Trae la tienda un compose distinto del que se instaló? (`None` si no se sabe: instalada antes de guardar la huella).
fn hay_actualizacion(e: &Estado, tid: i64, app: &str, datos: &Value) -> Option<bool> {
    let guardada = datos["huella"].as_str()?;
    let t = leer_compose_app(e, tid, app).ok()?;
    Some(huella(&t) != guardada)
}

fn arquitectura() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "arm" => "arm",
        x => x,
    }
}

pub(crate) fn compatible(a: &Value) -> bool {
    a["arquitecturas"].as_array().is_none_or(|l| l.is_empty() || l.iter().any(|x| x.as_str() == Some(arquitectura())))
}

#[derive(Deserialize)]
pub struct Filtro {
    tienda: Option<i64>,
    categoria: Option<String>,
    q: Option<String>,
}

pub async fn catalogo(State(e): State<Estado>, h: HeaderMap, Query(f): Query<Filtro>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let inst = instaladas_con_datos(&e);
    let q = f.q.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let (mut apps, mut categorias, mut destacadas) = (vec![], std::collections::BTreeMap::<String, usize>::new(), vec![]);
    for t in tiendas(&e) {
        let tid = t["id"].as_i64().unwrap_or(0);
        if f.tienda.is_some_and(|x| x != tid) {
            continue;
        }
        let ind = indice(&e, tid);
        let dest: HashSet<String> = ind["destacadas"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(|s| s.to_lowercase())).collect();
        for mut a in ind["apps"].as_array().cloned().unwrap_or_default() {
            let cat = a["categoria"].as_str().unwrap_or("Otras").to_string();
            *categorias.entry(cat.clone()).or_default() += 1;
            if f.categoria.as_ref().is_some_and(|c| *c != cat) {
                continue;
            }
            if let Some(q) = &q {
                let en = |k: &str| a[k].as_str().is_some_and(|s| s.to_lowercase().contains(q.as_str()));
                if !(en("titulo") || en("lema") || en("app") || en("categoria")) {
                    continue;
                }
            }
            let nombre = a["app"].as_str().unwrap_or("").to_string();
            a["tienda"] = json!(tid);
            a["compatible"] = json!(compatible(&a));
            let i = inst.get(&(tid, nombre.clone()));
            a["instalada"] = json!(i.map(|x| &x.0));
            a["actualizacion"] = json!(i.and_then(|x| hay_actualizacion(&e, tid, &nombre, &x.1)).unwrap_or(false));
            let es_destacada = dest.contains(&nombre.to_lowercase()) || a["id"].as_str().is_some_and(|i| dest.contains(&i.to_lowercase()));
            a["destacada"] = json!(es_destacada);
            if es_destacada {
                destacadas.push(a.clone());
            }
            apps.push(a);
        }
    }
    Ok(Json(json!({ "apps": apps, "categorias": categorias, "destacadas": destacadas, "arquitectura": arquitectura() })))
}

/// Lee un archivo de la tienda sin seguir enlaces simbólicos (solo archivos normales, hasta 4 MB).
fn leer_de_tienda(p: &Ruta) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().read(true).custom_flags(crate::dispositivos::O_NOFOLLOW).open(p)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut b = vec![];
    f.take(4 << 20).read_to_end(&mut b)?;
    Ok(b)
}

fn archivo_app(e: &Estado, tid: i64, app: &str) -> R<PathBuf> {
    if !app_valida(app) {
        return Err(error(StatusCode::BAD_REQUEST, "App no válida"));
    }
    tienda(e, tid)?;
    let d = carpeta_apps(&dir_repo(e, tid)).join(app);
    if !d.join("docker-compose.yml").is_file() {
        return Err(error(StatusCode::NOT_FOUND, "Esa app no está en la tienda"));
    }
    Ok(d)
}

pub async fn icono(State(e): State<Estado>, h: HeaderMap, Path((tid, app)): Path<(i64, String)>) -> R<Response> {
    crate::api::usuario_actual(&e, &h)?;
    let d = archivo_app(&e, tid, &app)?;
    let b = leer_de_tienda(&d.join("icon.png")).map_err(|_| error(StatusCode::NOT_FOUND, "Sin icono"))?;
    let permit = permitidos(&e, tid).map_err(|_| error(StatusCode::NOT_FOUND, "Sin icono"))?;
    if !b.starts_with(b"\x89PNG") || !archivo_firmado(&permit, &rel_app(&e, tid, &app, "icon.png"), &b) {
        return Err(error(StatusCode::NOT_FOUND, "Sin icono"));
    }
    Ok(([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "private, max-age=86400"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], Body::from(b)).into_response())
}

// ---------- Detalle: puertos, carpetas y permisos ----------

/// Puertos en uso en el equipo (cualquier dirección), para avisar antes de instalar.
pub(crate) async fn ocupados() -> HashSet<u16> {
    let mut s: HashSet<u16> = HashSet::new();
    if let Ok(Ok(o)) = tokio::time::timeout(Duration::from_secs(10), tokio::process::Command::new("ss").args(["-ltnuH"]).output()).await {
        for v in crate::red::analizar_ss(&String::from_utf8_lossy(&o.stdout)) {
            if let Some(p) = v["puerto"].as_u64() {
                s.insert(p as u16);
            }
        }
    }
    s.extend(crate::docker::puertos_publicados().await.into_keys());
    s
}

/// (publicado, interno, protocolo) de una entrada de `ports` (sintaxis corta o larga).
pub(crate) fn puerto(p: &Value) -> Option<(Option<String>, String, String)> {
    if let Some(o) = p.as_object() {
        let interno = o.get("target").map(|t| t.to_string().trim_matches('"').to_string())?;
        let publicado = o.get("published").map(|t| t.to_string().trim_matches('"').to_string()).filter(|s| !s.is_empty() && s != "null");
        return Some((publicado, interno, o.get("protocol").and_then(|x| x.as_str()).unwrap_or("tcp").to_string()));
    }
    let s = p.as_str().map(String::from).or_else(|| p.as_i64().map(|n| n.to_string()))?;
    let (s, proto) = s.split_once('/').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((s, "tcp".into()));
    let partes: Vec<&str> = s.split(':').collect();
    match partes.len() {
        1 => Some((None, partes[0].into(), proto)),
        2 => Some((Some(partes[0].into()), partes[1].into(), proto)),
        _ => Some((Some(partes[partes.len() - 2].into()), partes[partes.len() - 1].into(), proto)),
    }
}

/// (origen en el equipo o volumen, destino, es_carpeta_del_equipo) de una entrada de `volumes`.
pub(crate) fn volumen(v: &Value) -> Option<(String, String, bool)> {
    if let Some(o) = v.as_object() {
        let origen = o.get("source")?.as_str()?.to_string();
        let destino = o.get("target")?.as_str()?.to_string();
        return Some((origen.clone(), destino, o.get("type").and_then(|x| x.as_str()) == Some("bind") || origen.starts_with('/')));
    }
    let s = v.as_str()?;
    let partes: Vec<&str> = s.split(':').collect();
    if partes.len() < 2 {
        return None;
    }
    // `~/x` también es una carpeta del equipo (compose lo cambia por el HOME de quien lo lanza).
    Some((partes[0].into(), partes[1].into(), partes[0].starts_with('/') || partes[0].starts_with('.') || partes[0].starts_with('$') || partes[0].starts_with('~')))
}

fn es_de_datos(origen: &str) -> bool {
    origen == "/DATA" || origen.starts_with("/DATA/")
}

/// Dónde vive el proyecto (su carpeta en `<datos>/compose/<nombre>`) y la carpeta de datos de Crewdeck (secretos, base
/// de datos), para juzgar las rutas del compose: las relativas se resuelven contra la carpeta del proyecto.
pub(crate) struct Lugar {
    pub datos: PathBuf,
    pub proyecto: PathBuf,
    /// En otro equipo (§5.35): lo que ese equipo dijo de cada ruta. None = este servidor (se mira el disco).
    pub remoto: Option<Remoto>,
}

/// Otro equipo: su HOME y, por ruta pedida (limpia, sin `.` ni `..`), su ruta real allí (`readlink -m`) y si existe.
pub(crate) struct Remoto {
    pub home: PathBuf,
    pub rutas: HashMap<String, (PathBuf, bool)>,
}

impl Lugar {
    pub(crate) fn de(e: &Estado, nombre: &str) -> Self {
        Lugar { datos: e.0.config.datos.clone(), proyecto: crate::docker::dir_proyectos(e).join(nombre), remoto: None }
    }

    /// La ruta real (enlaces resueltos) en el equipo donde se instala.
    fn real(&self, p: &Ruta) -> PathBuf {
        match &self.remoto {
            None => ruta_real(p),
            Some(r) => {
                let l = limpia(p);
                r.rutas.get(&*l.to_string_lossy()).map(|x| x.0.clone()).unwrap_or(l)
            }
        }
    }

    /// Si la ruta existe en el equipo donde se instala.
    pub(crate) fn existe(&self, p: &str) -> bool {
        match &self.remoto {
            None => Ruta::new(p).exists(),
            Some(r) => r.rutas.get(&*limpia(Ruta::new(p)).to_string_lossy()).is_some_and(|x| x.1),
        }
    }

    /// El HOME de quien lanza compose: el usuario `crewdeck` (su HOME es la carpeta de datos) o el del otro equipo.
    fn home(&self) -> &Ruta {
        self.remoto.as_ref().map(|r| r.home.as_path()).unwrap_or(&self.datos)
    }
}

/// Quita `.` y `..` sin mirar el disco.
pub(crate) fn limpia(p: &Ruta) -> PathBuf {
    let mut l = PathBuf::from("/");
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                l.pop();
            }
            std::path::Component::Normal(x) => l.push(x),
            _ => {}
        }
    }
    l
}

/// Rutas del equipo que pide el compose (montajes, dispositivos, archivos), ya limpias: para preguntarle al otro equipo
/// cuáles existen y adónde llevan de verdad.
pub(crate) fn rutas_pedidas(c: &Value, l: &Lugar) -> Vec<String> {
    let mut v: Vec<String> = vec![l.proyecto.to_string_lossy().into(), l.datos.to_string_lossy().into()];
    let mut poner = |o: &str| {
        if let Some(p) = ruta_equipo(o, l) {
            v.push(p.to_string_lossy().into());
        }
    };
    for (_, s) in c["services"].as_object().into_iter().flatten() {
        for x in s["volumes"].as_array().into_iter().flatten() {
            if let Some((origen, _, true)) = volumen(x) {
                poner(&origen);
            }
        }
        for d in s["devices"].as_array().into_iter().flatten() {
            if let Some(o) = d.as_str().map(|s| s.split(':').next().unwrap_or(s).to_string()).or_else(|| d["source"].as_str().map(String::from)) {
                poner(&o);
            }
        }
    }
    for (_, _, f) in archivos_pedidos(c) {
        poner(&f);
    }
    for (_, d) in volumenes_de_equipo(c) {
        if let Some(d) = d {
            poner(&d);
        }
    }
    v.sort();
    v.dedup();
    v
}

/// Quita `.` y `..` sin tocar el disco y resuelve los enlaces de la parte que ya existe.
fn ruta_real(p: &Ruta) -> PathBuf {
    let limpia = limpia(p);
    // El tramo más largo que existe, con sus enlaces resueltos, y el resto tal cual.
    let mut base = limpia.clone();
    let mut resto = vec![];
    while !base.exists() {
        match (base.file_name().map(|x| x.to_os_string()), base.parent().map(PathBuf::from)) {
            (Some(n), Some(padre)) => {
                resto.push(n);
                base = padre;
            }
            _ => break,
        }
    }
    let mut r = std::fs::canonicalize(&base).unwrap_or(base);
    for n in resto.into_iter().rev() {
        r.push(n);
    }
    r
}

/// Ruta del equipo a la que apunta un origen del compose (`/x`, `./x`, `../x`, `~/x`). None si es un volumen con nombre.
/// `~` es el HOME de quien lanza compose (el usuario `crewdeck`, cuyo HOME es la carpeta de datos).
fn ruta_equipo(origen: &str, l: &Lugar) -> Option<PathBuf> {
    let o = origen.trim();
    let p = if o.starts_with('/') {
        PathBuf::from(o)
    } else if o == "." || o == ".." || o.starts_with("./") || o.starts_with("../") {
        l.proyecto.join(o)
    } else if o == "~" || o.starts_with("~/") {
        l.home().join(o.trim_start_matches('~').trim_start_matches('/'))
    } else {
        return None;
    };
    Some(l.real(&p))
}

/// Si la ruta (ya resuelta) deja ver la carpeta de datos de Crewdeck: es ella, está dentro o la contiene.
/// La carpeta del propio proyecto (dentro de la de datos) sí se puede usar.
fn alcanza_datos(p: &Ruta, l: &Lugar) -> bool {
    let datos = l.real(&l.datos);
    let proyecto = l.real(&l.proyecto);
    if p.starts_with(&proyecto) {
        return false;
    }
    p.starts_with(&datos) || datos.starts_with(p)
}

/// Archivos del equipo que pide un servicio o el compose: env_file, build y configs/secrets con `file:`.
fn archivos_pedidos(c: &Value) -> Vec<(String, &'static str, String)> {
    let mut v = vec![];
    let como_texto = |x: &Value| x.as_str().map(String::from).or_else(|| x["path"].as_str().map(String::from));
    for (n, s) in c["services"].as_object().into_iter().flatten() {
        match &s["env_file"] {
            Value::Array(a) => v.extend(a.iter().filter_map(como_texto).map(|f| (n.clone(), "env_file", f))),
            x => v.extend(como_texto(x).map(|f| (n.clone(), "env_file", f))),
        }
        match &s["build"] {
            Value::Null => {}
            Value::String(b) => v.push((n.clone(), "build", b.clone())),
            b => v.push((n.clone(), "build", b["context"].as_str().unwrap_or(".").to_string())),
        }
    }
    for clave in ["configs", "secrets"] {
        for (n, x) in c[clave].as_object().into_iter().flatten() {
            if let Some(f) = x["file"].as_str() {
                v.push((n.clone(), if clave == "configs" { "configs" } else { "secrets" }, f.to_string()));
            }
        }
    }
    v
}

/// Volúmenes con nombre que en realidad montan una carpeta del equipo (`driver_opts` con `device` u `o: bind`).
fn volumenes_de_equipo(c: &Value) -> Vec<(String, Option<String>)> {
    c["volumes"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(n, x)| {
            let o = x["driver_opts"].as_object()?;
            if o.is_empty() {
                return None;
            }
            Some((n.clone(), o.get("device").and_then(|d| d.as_str()).map(String::from)))
        })
        .collect()
}

/// Lo que impide instalar la app, sobre el compose ya adaptado (variables sustituidas): cualquier montaje o archivo que
/// alcance la carpeta de datos de Crewdeck (secretos) o que lleve variables que no se sabe adónde apuntan.
/// Claves de primer nivel que se admiten en un compose de la tienda. `include` (y `extends` en un servicio) traen
/// servicios de otros archivos, del equipo o de fuera (git, OCI), que no pasarían por la firma, los riesgos, los
/// bloqueos ni el digest (segunda auditoría 2026-12).
const CLAVES_COMPOSE: [&str; 7] = ["services", "volumes", "networks", "configs", "secrets", "name", "version"];

fn claves_no_admitidas(c: &Value) -> Vec<String> {
    let mut v: Vec<String> = c
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k)
        .filter(|k| !CLAVES_COMPOSE.contains(&k.as_str()) && !k.starts_with("x-"))
        .map(|k| format!("el compose usa «{k}», que Crewdeck no admite (trae configuración de otros archivos sin revisar)"))
        .collect();
    for (n, s) in c["services"].as_object().into_iter().flatten() {
        if !s["extends"].is_null() {
            v.push(format!("{n}: usa «extends», que Crewdeck no admite (trae configuración de otro archivo sin revisar)"));
        }
    }
    v
}

pub(crate) fn bloqueos(c: &Value, l: &Lugar) -> Vec<String> {
    let mut v = claves_no_admitidas(c);
    let mut mirar = |de: &str, origen: &str| {
        if origen.contains('$') {
            v.push(format!("{de}: la ruta {origen} lleva variables"));
        } else if let Some(p) = ruta_equipo(origen, l) {
            if alcanza_datos(&p, l) {
                v.push(format!("{de}: {origen} deja ver la carpeta de datos de Crewdeck"));
            }
        }
    };
    for (n, s) in c["services"].as_object().into_iter().flatten() {
        for x in s["volumes"].as_array().into_iter().flatten() {
            if let Some((origen, _, true)) = volumen(x) {
                mirar(n, &origen);
            }
        }
    }
    for (n, que, f) in archivos_pedidos(c) {
        mirar(&format!("{n} ({que})"), &f);
    }
    for (n, d) in volumenes_de_equipo(c) {
        if let Some(d) = d {
            mirar(&format!("volumen {n}"), &d);
        }
    }
    v
}

/// Lo que la app pide y conviene mirar antes de instalarla.
pub(crate) fn riesgos(c: &Value, l: &Lugar) -> Vec<Value> {
    let mut v = vec![];
    for (n, que, f) in archivos_pedidos(c) {
        let fuera = ruta_equipo(&f, l).is_none_or(|p| !p.starts_with(l.real(&l.proyecto)));
        let texto = match que {
            "build" => format!("Construye su imagen desde código ({f}), en vez de bajarla hecha"),
            _ if fuera => format!("Lee un archivo del equipo fuera de su carpeta ({que}: {f})"),
            _ => continue,
        };
        v.push(json!({ "servicio": n, "tipo": if que == "build" { "build" } else { "archivo" }, "texto": texto }));
    }
    for (n, d) in volumenes_de_equipo(c) {
        v.push(json!({ "servicio": n, "tipo": "carpeta", "texto": format!("Un volumen monta una carpeta o disco del equipo{}", d.map(|d| format!(": {d}")).unwrap_or_default()) }));
    }
    for (n, s) in c["services"].as_object().into_iter().flatten() {
        let mut r = |clave: &str, texto: String| v.push(json!({ "servicio": n, "tipo": clave, "texto": texto }));
        if let Some(o) = s["security_opt"].as_array().filter(|a| !a.is_empty()) {
            let l: Vec<&str> = o.iter().filter_map(|x| x.as_str()).collect();
            r("seguridad", format!("Quita protecciones del sistema: {}", l.join(", ")));
        }
        for (clave, texto) in [("ipc", "Comparte la memoria entre procesos del equipo"), ("userns_mode", "Usa los usuarios del equipo sin aislar"), ("uts", "Usa el nombre del equipo"), ("cgroup", "Ve los grupos de control del equipo")] {
            if s[clave].as_str() == Some("host") {
                r("equipo", texto.into());
            }
        }
        if s["volumes_from"].as_array().is_some_and(|a| !a.is_empty()) {
            r("carpeta", "Usa las carpetas de otros contenedores".into());
        }
        // Revisión externa (baja): compose también acepta «privileged: "true"» (texto).
        if s["privileged"].as_bool() == Some(true) || s["privileged"].as_str().is_some_and(|x| matches!(x.trim().to_ascii_lowercase().as_str(), "true" | "yes" | "on" | "1")) {
            r("privileged", "Acceso total al equipo (modo privilegiado)".into());
        }
        if s["network_mode"].as_str() == Some("host") {
            r("red_equipo", "Usa la red del equipo directamente (todos sus puertos)".into());
        }
        if s["pid"].as_str() == Some("host") {
            r("procesos", "Ve todos los procesos del equipo".into());
        }
        if let Some(caps) = s["cap_add"].as_array().filter(|a| !a.is_empty()) {
            let l: Vec<&str> = caps.iter().filter_map(|x| x.as_str()).collect();
            r("permisos", format!("Permisos extra del sistema: {}", l.join(", ")));
        }
        if let Some(d) = s["devices"].as_array().filter(|a| !a.is_empty()) {
            // Solo los que hay en este equipo: los demás se omiten al instalar.
            let l: Vec<String> = d.iter().filter_map(|x| x.as_str().map(|s| s.split(':').next().unwrap_or(s).to_string()).or_else(|| x["source"].as_str().map(String::from))).filter(|o| l.existe(o)).collect();
            if !l.is_empty() {
                r("dispositivos", format!("Accede a dispositivos: {}", l.join(", ")));
            }
        }
        for x in s["volumes"].as_array().into_iter().flatten() {
            let Some((origen, _, carpeta)) = volumen(x) else { continue };
            let ruta = if carpeta && !es_de_datos(&origen) { ruta_equipo(&origen, l) } else { None };
            if origen.contains("docker.sock") {
                r("docker", "Pide el socket de Docker: solo funciona con el «Docker vigilado» del proyecto activado, y entonces maneja únicamente sus propios contenedores".into());
            } else if ruta.as_deref().is_some_and(|p| alcanza_datos(p, l)) {
                r("bloqueado", format!("Pide la carpeta de datos de Crewdeck ({origen}): no se puede instalar"));
            } else if carpeta && !es_de_datos(&origen) && origen.starts_with('/') && l.existe(&origen) {
                r("carpeta", format!("Ve una carpeta del equipo: {origen}"));
            } else if let Some(p) = ruta.filter(|p| !origen.starts_with('/') && !p.starts_with(l.real(&l.proyecto))) {
                r("carpeta", format!("Ve una carpeta fuera de su proyecto: {}", p.display()));
            }
        }
    }
    v
}

fn descripciones(s: &Value, clave: &str) -> HashMap<String, String> {
    s["x-casaos"][clave].as_array().into_iter().flatten().filter_map(|x| Some((x["container"].as_str().map(String::from).or_else(|| x["container"].as_i64().map(|n| n.to_string()))?, texto(&x["description"])?))).collect()
}

pub(crate) fn base_sugerida() -> Vec<Value> {
    let mut v: Vec<Value> = std::fs::read_to_string("/proc/mounts")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split_whitespace().collect();
            let p = c.get(1)?;
            let n = p.strip_prefix(&format!("{}/", crate::ayudante::BASE_MONTAJES))?;
            (!n.contains('/') && c.get(3).is_some_and(|o| o.split(',').any(|x| x == "rw"))).then(|| json!({ "ruta": p, "nombre": format!("Disco «{n}»") }))
        })
        .collect();
    v.push(json!({ "ruta": "/srv/crewdeck", "nombre": "Disco del sistema (/srv/crewdeck)" }));
    v
}

pub async fn detalle(State(e): State<Estado>, h: HeaderMap, Path((tid, app)): Path<(i64, String)>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let d = archivo_app(&e, tid, &app)?;
    let t = leer_compose_app(&e, tid, &app)?;
    let c = leer_compose(&t).map_err(|m| error(StatusCode::UNPROCESSABLE_ENTITY, &m))?;
    let x = &c["x-casaos"];
    let ocup = ocupados().await;
    let (mut puertos, mut carpetas, mut variables, mut imagenes) = (vec![], vec![], vec![], vec![]);
    for (n, s) in c["services"].as_object().into_iter().flatten() {
        let dp = descripciones(s, "ports");
        let dv = descripciones(s, "volumes");
        let de = descripciones(s, "envs");
        if let Some(i) = s["image"].as_str() {
            imagenes.push(json!(i));
        }
        for p in s["ports"].as_array().into_iter().flatten() {
            let Some((publicado, interno, proto)) = puerto(p) else { continue };
            let libre = publicado.as_ref().and_then(|x| x.parse::<u16>().ok()).is_none_or(|n| !ocup.contains(&n));
            puertos.push(json!({ "servicio": n, "interno": interno, "publicado": publicado, "proto": proto, "descripcion": dp.get(&interno), "ocupado": !libre }));
        }
        for v in s["volumes"].as_array().into_iter().flatten() {
            let Some((origen, destino, carpeta)) = volumen(v) else { continue };
            carpetas.push(json!({ "servicio": n, "origen": origen, "destino": destino, "de_datos": es_de_datos(&origen), "del_equipo": carpeta, "descripcion": dv.get(&destino) }));
        }
        if let Some(env) = s["environment"].as_object() {
            for (k, val) in env {
                variables.push(json!({ "servicio": n, "nombre": k, "valor": val, "descripcion": de.get(k) }));
            }
        }
    }
    let nombre = nombre_proyecto(&c, &app);
    let mut r = resumen_app(&app, &c, d.join("icon.png").is_file());
    let t_info = tienda(&e, tid)?;
    let extra = json!({
        "tienda": tid,
        "firma": t_info["firma"],
        "fuente": crate::tienda_codigo::resumen(&c),
        "imagenes_instaladas": instaladas_con_datos(&e).get(&(tid, app.clone())).map(|x| x.1["imagenes"].clone()),
        "descripcion": texto(&x["description"]),
        "consejos": texto(&x["tips"]["before_install"]),
        "proyecto": nombre,
        "instalada": instaladas(&e).get(&(tid, app.clone())),
        "actualizacion": instaladas_con_datos(&e).get(&(tid, app.clone())).and_then(|x| hay_actualizacion(&e, tid, &app, &x.1)).unwrap_or(false),
        "compatible": compatible(&r),
        "imagenes": imagenes,
        "puertos": puertos,
        "carpetas": carpetas,
        "variables": variables,
        "riesgos": riesgos(&c, &Lugar::de(&e, &nombre)),
        "bases_sugeridas": base_sugerida(),
        "web": { "puerto": x["port_map"], "ruta": x["index"], "esquema": x["scheme"] },
    });
    for (k, v) in extra.as_object().into_iter().flatten() {
        r[k] = v.clone();
    }
    Ok(Json(r))
}

pub(crate) fn nombre_proyecto(c: &Value, app: &str) -> String {
    let n = c["name"].as_str().map(String::from).unwrap_or_else(|| app.to_lowercase());
    let n: String = n.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let n = n.trim_start_matches(|c: char| !c.is_ascii_alphanumeric()).to_string();
    if n.starts_with("crewdeck") { format!("app-{n}") } else { n }
}

// ---------- Instalar ----------

#[derive(Deserialize)]
pub struct Instalar {
    /// Donde van los datos (lo que en CasaOS es /DATA).
    pub(crate) base_datos: String,
    /// Puerto interno → puerto del equipo (los que no estén, se quedan como vienen).
    #[serde(default)]
    pub(crate) puertos: HashMap<String, u16>,
    /// Necesario si la app pide permisos delicados (`riesgos`).
    #[serde(default)]
    pub(crate) acepto_riesgos: bool,
    /// Si la app pide algo que el portero de Docker solo deja con autorización (GPU, red del equipo, privilegios…).
    #[serde(default)]
    pub(crate) mi_contrasena: String,
    #[serde(default)]
    pub(crate) codigo: String,
    /// El código del portero (TOTP propio del ayudante): ver `portero::conceder`.
    #[serde(default)]
    pub(crate) codigo_portero: String,
    /// Otro equipo vinculado (§5.35); 0 o sin poner = este servidor.
    #[serde(default)]
    pub(crate) equipo: i64,
}

/// Riesgos que el portero de Docker solo deja pasar con la autorización del administrador.
const RIESGOS_PORTERO: [&str; 7] = ["privileged", "red_equipo", "procesos", "permisos", "dispositivos", "seguridad", "equipo"];

/// Los textos de los riesgos que dan root en la práctica (los del portero y Docker): piden la contraseña otra vez.
pub(crate) fn delicados(r: &[Value]) -> Vec<String> {
    r.iter().filter(|x| RIESGOS_PORTERO.contains(&x["tipo"].as_str().unwrap_or("")) || x["tipo"] == "docker").filter_map(|x| x["texto"].as_str().map(String::from)).collect()
}

/// Contraseña (y código) otra vez si hay algo delicado o si ya se mandó (el portero la pidió con un 403 `pide`), y,
/// con el ayudante y el código del portero, el portero aprueba lo que acaba de rechazar de ese proyecto. Se comprueba
/// una sola vez: el código del segundo factor no vale dos veces.
pub(crate) async fn reautenticar(e: &Estado, ip: std::net::IpAddr, yo: &crate::datos::Usuario, proyecto: &str, especiales: &[String], contrasena: &str, codigo: &str, codigo_portero: &str, motivo: &str) -> R<()> {
    if especiales.is_empty() && contrasena.is_empty() {
        return Ok(());
    }
    crate::api::exigir_reautenticacion(e, ip, yo, contrasena, codigo).map_err(|mut x| {
        if let Some(v) = x.2.as_mut() {
            v["delicado"] = json!(especiales);
        }
        x
    })?;
    // Segunda auditoría: el portero aprueba solo lo que acaba de rechazar, con su propio código. Sin código pero con
    // algo delicado y la contraseña ya comprobada, se le pregunta igual: si el código del portero aún no está dado de
    // alta devuelve el QR (si no, el 403 pide el código); antes la web pedía un código que nadie tenía.
    if crate::ayudante::disponible() && (!codigo_portero.trim().is_empty() || (!especiales.is_empty() && !contrasena.is_empty())) {
        let v = crate::portero::conceder(e, &yo.usuario, contrasena, codigo_portero, &format!("compose:{proyecto}"), motivo).await.map_err(|m| error(StatusCode::FORBIDDEN, &m))?;
        if let Some(x) = crate::portero::falta_codigo(&v, if yo.totp_activo { "contrasena_y_codigo" } else { "contrasena" }, Some(&json!(especiales))) {
            return Err(x);
        }
    }
    Ok(())
}

pub(crate) fn base_valida(b: &str) -> bool {
    let p = Ruta::new(b);
    let limpia = if b.trim_end_matches('/').is_empty() { "/" } else { b.trim_end_matches('/') };
    p.is_absolute()
        && b.len() <= 200
        && !p.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir))
        && !b.chars().any(|c| c.is_control() || c == '$' || c == ':' || c == '"')
        && !PROHIBIDAS.iter().any(|x| limpia == *x || (*x != "/" && b.starts_with(&format!("{x}/"))))
}

fn zona_horaria() -> String {
    std::fs::read_to_string("/etc/timezone")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::fs::read_link("/etc/localtime").ok().and_then(|p| p.to_string_lossy().split("zoneinfo/").nth(1).map(String::from)))
        .unwrap_or_else(|| "UTC".into())
}

/// Sustituye las variables de CasaOS y la carpeta /DATA en todos los textos.
fn sustituir(v: &mut Value, vars: &[(&str, String)], base: &str) {
    match v {
        Value::String(s) => {
            let mut t = s.clone();
            for (k, val) in vars {
                t = t.replace(&format!("${{{k}}}"), val).replace(&format!("${k}"), val);
            }
            if es_de_datos(&t) {
                t = format!("{}{}", base.trim_end_matches('/'), &t[5..]);
            }
            *s = t;
        }
        Value::Array(a) => a.iter_mut().for_each(|x| sustituir(x, vars, base)),
        Value::Object(m) => m.values_mut().for_each(|x| sustituir(x, vars, base)),
        _ => {}
    }
}

/// Adapta el compose de la tienda a este equipo. Devuelve el compose y avisos de lo que se cambió.
fn adaptar(c: &Value, nombre: &str, tid: i64, app: &str, p: &Instalar, ids: (u32, u32)) -> (Value, Vec<String>) {
    adaptar_en(c, nombre, tid, app, p, ids, &zona_horaria(), &|o: &str| Ruta::new(o).exists())
}

/// `adaptar` para un equipo concreto: sus ids, su zona horaria y qué rutas existen allí.
#[allow(clippy::too_many_arguments)]
pub(crate) fn adaptar_en(c: &Value, nombre: &str, tid: i64, app: &str, p: &Instalar, ids: (u32, u32), zona: &str, existe: &dyn Fn(&str) -> bool) -> (Value, Vec<String>) {
    let mut c = c.clone();
    let mut avisos = vec![];
    let x = c["x-casaos"].clone();
    if let Some(m) = c.as_object_mut() {
        m.remove("x-casaos");
        m.insert("name".into(), json!(nombre));
    }
    let vars = [("AppID", nombre.to_string()), ("PUID", ids.0.to_string()), ("PGID", ids.1.to_string()), ("TZ", zona.to_string())];
    let base = p.base_datos.trim_end_matches('/').to_string();
    for (_, s) in c["services"].as_object_mut().into_iter().flatten() {
        if let Some(m) = s.as_object_mut() {
            m.remove("x-casaos");
        }
        sustituir(s, &vars, &base);
        // Puertos elegidos por la persona.
        if let Some(l) = s.get_mut("ports").and_then(|v| v.as_array_mut()) {
            for e in l.iter_mut() {
                let Some((_, interno, proto)) = puerto(e) else { continue };
                let Some(nuevo) = p.puertos.get(&interno) else { continue };
                if let Some(o) = e.as_object_mut() {
                    o.insert("published".into(), json!(nuevo.to_string()));
                } else {
                    *e = json!(format!("{nuevo}:{interno}/{proto}"));
                }
            }
        }
        // Dispositivos que no hay en este equipo (p. ej. los de Raspberry Pi): fuera, o no arrancaría.
        if let Some(l) = s.get_mut("devices").and_then(|v| v.as_array_mut()) {
            l.retain(|d| {
                let origen = d.as_str().map(|s| s.split(':').next().unwrap_or(s).to_string()).or_else(|| d["source"].as_str().map(String::from)).unwrap_or_default();
                let hay = existe(&origen);
                if !hay {
                    avisos.push(format!("Se omitió el dispositivo {origen} (no existe en este equipo)"));
                }
                hay
            });
        }
        // Carpetas: las de datos se crean solas; las del equipo que no existan se omiten.
        if let Some(l) = s.get_mut("volumes").and_then(|v| v.as_array_mut()) {
            l.retain_mut(|v| {
                let Some((origen, _, carpeta)) = volumen(v) else { return true };
                if !carpeta || !origen.starts_with('/') {
                    return true;
                }
                if origen.starts_with(&format!("{base}/")) || origen == base {
                    if let Some(o) = v.as_object_mut() {
                        o.insert("bind".into(), json!({ "create_host_path": true }));
                    }
                    return true;
                }
                let hay = existe(&origen);
                if !hay {
                    avisos.push(format!("Se omitió la carpeta {origen} (no existe en este equipo)"));
                }
                hay
            });
        }
    }
    if let Some(m) = c.as_object_mut() {
        m.insert(
            "x-crewdeck".into(),
            json!({ "titulo": texto(&x["title"]).unwrap_or_else(|| app.to_string()), "tienda": tid, "app": app, "principal": x["main"], "web": { "puerto": x["port_map"], "ruta": x["index"], "esquema": x["scheme"] } }),
        );
    }
    (c, avisos)
}

/// Para «Docker → proyectos» (compose escrito a mano por un administrador): lo que da root en la práctica y por eso
/// vuelve a pedir la contraseña y el segundo factor, como la terminal. Vacío si el texto no es un compose.
pub(crate) fn delicado_para_admin(texto: &str, l: &Lugar) -> Vec<String> {
    let Ok(c) = leer_compose(texto) else { return vec![] };
    let mut v: Vec<String> = riesgos(&c, l)
        .into_iter()
        .filter(|r| ["privileged", "red_equipo", "procesos", "permisos", "docker", "seguridad", "equipo", "bloqueado", "dispositivos"].contains(&r["tipo"].as_str().unwrap_or("")))
        .filter_map(|r| r["texto"].as_str().map(String::from))
        .collect();
    v.extend(bloqueos(&c, l).into_iter().filter(|b| !b.contains("lleva variables")));
    for (_, s) in c["services"].as_object().into_iter().flatten() {
        for x in s["volumes"].as_array().into_iter().flatten() {
            let Some((origen, _, true)) = volumen(x) else { continue };
            let Some(p) = ruta_equipo(&origen, l) else { continue };
            // Lo de dentro del propio proyecto (`./html`, `./config`) no es del sistema aunque viva en la carpeta de datos.
            if p.starts_with(l.real(&l.proyecto)) {
                continue;
            }
            let p = p.to_string_lossy().to_string();
            if PROHIBIDAS.iter().any(|x| p == *x || (*x != "/" && p.starts_with(&format!("{x}/")))) {
                v.push(format!("Monta una carpeta del sistema: {origen}"));
            }
        }
    }
    v
}

pub(crate) fn rechazar_bloqueos(compose: &Value, l: &Lugar) -> R<()> {
    let b = bloqueos(compose, l);
    if b.is_empty() {
        return Ok(());
    }
    Err(crate::api::Error(StatusCode::FORBIDDEN, format!("Esta app no se puede instalar: {}", b.join("; ")), Some(json!({ "bloqueos": b }))))
}

/// Para las apps desde su código (§5.34): lo mismo que una app de la tienda (variables, /DATA, puertos, carpetas).
pub(crate) fn adaptar_codigo(c: &Value, nombre: &str, app: &str, base_datos: &str) -> (Value, Vec<String>) {
    let p = Instalar { base_datos: base_datos.into(), puertos: HashMap::new(), acepto_riesgos: true, mi_contrasena: String::new(), codigo: String::new(), codigo_portero: String::new(), equipo: 0 };
    adaptar(c, nombre, 0, app, &p, ids_crewdeck())
}

/// `adaptar_codigo` para otro equipo: sus ids, su zona horaria y qué rutas existen allí.
#[allow(clippy::too_many_arguments)]
pub(crate) fn adaptar_codigo_en(c: &Value, nombre: &str, app: &str, base_datos: &str, ids: (u32, u32), zona: &str, existe: &dyn Fn(&str) -> bool) -> (Value, Vec<String>) {
    let p = Instalar { base_datos: base_datos.into(), puertos: HashMap::new(), acepto_riesgos: true, mi_contrasena: String::new(), codigo: String::new(), codigo_portero: String::new(), equipo: 0 };
    adaptar_en(c, nombre, 0, app, &p, ids, zona, existe)
}

fn ids_crewdeck() -> (u32, u32) {
    let buscar = |archivo: &str| std::fs::read_to_string(archivo).ok().and_then(|s| s.lines().find(|l| l.starts_with("crewdeck:")).and_then(|l| l.split(':').nth(2)?.parse().ok()));
    (buscar("/etc/passwd").unwrap_or(1000), buscar("/etc/group").unwrap_or(1000))
}

pub async fn instalar(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path((tid, app)): Path<(i64, String)>, Json(p): Json<Instalar>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    if !base_valida(&p.base_datos) {
        return Err(error(StatusCode::BAD_REQUEST, "Carpeta de datos no válida (ruta completa, fuera de las carpetas del sistema)"));
    }
    if p.equipo != 0 {
        return crate::tienda_equipos::instalar(&e, dir.ip(), &yo, tid, &app, &p).await;
    }
    let t = leer_compose_app(&e, tid, &app)?;
    let c = leer_compose(&t).map_err(|m| error(StatusCode::UNPROCESSABLE_ENTITY, &m))?;
    if !c["x-crewdeck"]["fuente"].is_null() {
        return Err(crate::api::Error(StatusCode::CONFLICT, "Esta app se construye desde su código: analízala primero («Construir desde el código»)".into(), Some(json!({ "codigo": true }))));
    }
    if !compatible(&resumen_app(&app, &c, false)) {
        return Err(error(StatusCode::CONFLICT, &format!("Esta app no funciona en este equipo ({})", arquitectura())));
    }
    let nombre = nombre_proyecto(&c, &app);
    if !crate::docker::proyecto_valido(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, &format!("La app tiene un nombre que Crewdeck no admite: {nombre}")));
    }
    let lugar = Lugar::de(&e, &nombre);
    let r = riesgos(&c, &lugar);
    if !r.is_empty() && !p.acepto_riesgos {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "Esta app pide permisos delicados: revísalos y acéptalos para instalarla".into(), Some(json!({ "riesgos": r }))));
    }
    let ocup = ocupados().await;
    if let Some((i, n)) = p.puertos.iter().find(|(_, n)| ocup.contains(n) || **n == 0) {
        return Err(error(StatusCode::CONFLICT, &format!("El puerto {n} (para el {i} de la app) ya está en uso o no es válido")));
    }
    let (mut compose, avisos) = adaptar(&c, &nombre, tid, &app, &p, ids_crewdeck());
    rechazar_bloqueos(&compose, &lugar)?;
    // Lo que da root (lo que el portero solo deja con autorización, o Docker): contraseña (y código) otra vez, haya
    // ayudante o no (con una cookie robada no basta), y el portero abre la ventana del proyecto.
    reautenticar(&e, dir.ip(), &yo, &nombre, &delicados(&riesgos(&compose, &lugar)), &p.mi_contrasena, &p.codigo, &p.codigo_portero, "app de la tienda").await?;
    // Cada imagen por su digest: el que trae la tienda o el que se resuelve ahora (y se queda fijo).
    let imagenes = fijar_imagenes(&mut compose).await?;
    let texto_compose = serde_json::to_string_pretty(&compose).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo preparar la app"))?;
    let extra = json!({ "tienda": tid, "app": app, "url_tienda": tienda(&e, tid)?["url"], "base_datos": p.base_datos, "instalada": crate::datos::ahora(), "huella": huella(&t), "imagenes": imagenes }).to_string();
    let salida = crate::docker::instalar_proyecto(&e, &nombre, &texto_compose, (ARCHIVO_EXTRA, &extra)).await?;
    Ok((StatusCode::CREATED, Json(json!({ "proyecto": nombre, "avisos": avisos, "salida": salida, "imagenes": imagenes }))))
}

// ---------- Para los agentes (`crewdeck-docker plantillas|crear`, 2026-12-24) ----------

/// Las apps del catálogo que funcionan en este equipo, filtradas por texto (vacío = todas).
pub(crate) fn apps_para_agente(e: &Estado, q: &str) -> Vec<Value> {
    let inst = instaladas_con_datos(e);
    let q = q.trim().to_lowercase();
    let mut v = vec![];
    for t in tiendas(e) {
        let tid = t["id"].as_i64().unwrap_or(0);
        for a in indice(e, tid)["apps"].as_array().cloned().unwrap_or_default() {
            if !compatible(&a) {
                continue;
            }
            let nombre = a["app"].as_str().unwrap_or("").to_string();
            if !q.is_empty() && !["titulo", "lema", "app", "categoria"].iter().any(|k| a[*k].as_str().is_some_and(|s| s.to_lowercase().contains(&q))) {
                continue;
            }
            v.push(json!({ "tienda": tid, "tienda_nombre": t["nombre"], "app": nombre, "titulo": a["titulo"], "lema": a["lema"], "categoria": a["categoria"], "instalada": inst.get(&(tid, nombre.clone())).map(|x| x.0.clone()) }));
        }
    }
    v
}

/// Una app instalable por un agente: sin permisos delicados ni bloqueos, con sus puertos libres. Devuelve el compose
/// ya adaptado (carpeta de datos por defecto, puertos como vienen) y el nombre del proyecto. Lo que no pasa, lo dice
/// para que se lo pida al usuario.
pub(crate) async fn preparar_para_agente(e: &Estado, tid: i64, app: &str) -> Result<(String, Value, String), String> {
    let t = leer_compose_app(e, tid, app).map_err(|x| x.1)?;
    let c = leer_compose(&t)?;
    if !c["x-crewdeck"]["fuente"].is_null() {
        return Err("Esta app se construye desde su código: que la instale el usuario desde la tienda (Construir desde el código)".into());
    }
    if !compatible(&resumen_app(app, &c, false)) {
        return Err(format!("Esta app no funciona en este equipo ({})", arquitectura()));
    }
    let nombre = nombre_proyecto(&c, app);
    if !crate::docker::proyecto_valido(&nombre) {
        return Err(format!("La app tiene un nombre que Crewdeck no admite: {nombre}"));
    }
    if instaladas_con_datos(e).contains_key(&(tid, app.to_string())) || crate::docker::dir_proyectos(e).join(&nombre).join("compose.yaml").exists() {
        return Err(format!("Ya está instalada (proyecto «{nombre}»)"));
    }
    let lugar = Lugar::de(e, &nombre);
    let r = riesgos(&c, &lugar);
    if !r.is_empty() {
        let que: Vec<String> = r.iter().filter_map(|x| x["texto"].as_str().map(String::from)).collect();
        return Err(format!("Esta app pide permisos delicados ({}): que la instale el usuario desde la tienda", que.join("; ")));
    }
    let base = base_sugerida().first().and_then(|b| b["ruta"].as_str().map(String::from)).unwrap_or_else(|| "/srv/crewdeck".into());
    let p = Instalar { base_datos: base.clone(), puertos: HashMap::new(), acepto_riesgos: false, mi_contrasena: String::new(), codigo: String::new(), codigo_portero: String::new(), equipo: 0 };
    let (compose, _) = adaptar(&c, &nombre, tid, app, &p, ids_crewdeck());
    rechazar_bloqueos(&compose, &lugar).map_err(|x| x.1)?;
    if !riesgos(&compose, &lugar).is_empty() {
        return Err("Esta app pide permisos delicados: que la instale el usuario desde la tienda".into());
    }
    let ocup = ocupados().await;
    for (_, s) in compose["services"].as_object().into_iter().flatten() {
        for x in s["ports"].as_array().into_iter().flatten() {
            if let Some((Some(pub_), interno, _)) = puerto(x) {
                if pub_.parse::<u16>().is_ok_and(|n| ocup.contains(&n)) {
                    return Err(format!("El puerto {pub_} (para el {interno} de la app) ya está en uso: que la instale el usuario eligiendo otro"));
                }
            }
        }
    }
    Ok((nombre, compose, base))
}

/// Instala lo que dejó listo `preparar_para_agente` (después de la aprobación). Devuelve la salida de compose.
pub(crate) async fn instalar_de_agente(e: &Estado, tid: i64, app: &str, nombre: &str, mut compose: Value, base: &str) -> Result<String, String> {
    let t = leer_compose_app(e, tid, app).map_err(|x| x.1)?;
    let imagenes = fijar_imagenes(&mut compose).await.map_err(|x| x.1)?;
    let texto_compose = serde_json::to_string_pretty(&compose).map_err(|_| "No se pudo preparar la app".to_string())?;
    let extra = json!({ "tienda": tid, "app": app, "url_tienda": tienda(e, tid).map_err(|x| x.1)?["url"], "base_datos": base, "instalada": crate::datos::ahora(), "huella": huella(&t), "imagenes": imagenes }).to_string();
    crate::docker::instalar_proyecto(e, nombre, &texto_compose, (ARCHIVO_EXTRA, &extra)).await.map_err(|x| x.1)
}

#[derive(Deserialize)]
pub struct Actualizar {
    #[serde(default)]
    acepto_riesgos: bool,
    /// Lo mismo que al instalar: si la versión nueva pide algo delicado que no pedía, o si el portero lo pide.
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
    #[serde(default)]
    codigo_portero: String,
    /// Servicio → imagen (con digest) que la persona vio y aceptó en el diálogo (428 `imagenes_nuevas`).
    #[serde(default)]
    imagenes: Option<HashMap<String, String>>,
}

/// Puertos publicados ahora mismo en el compose instalado: interno → del equipo (para conservarlos al actualizar).
pub(crate) fn puertos_instalados(compose: &Value) -> HashMap<String, u16> {
    let mut m = HashMap::new();
    for (_, s) in compose["services"].as_object().into_iter().flatten() {
        for p in s["ports"].as_array().into_iter().flatten() {
            if let Some((Some(publicado), interno, _)) = puerto(p) {
                if let Ok(n) = publicado.parse::<u16>() {
                    m.insert(interno, n);
                }
            }
        }
    }
    m
}

/// Actualiza una app instalada con el compose que trae ahora la tienda. Conserva carpeta de datos y puertos.
/// Se puede deshacer con «volver» del proyecto en Docker (compose e imágenes).
pub async fn actualizar_app(State(e): State<Estado>, axum::extract::ConnectInfo(ip): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path((tid, app)): Path<(i64, String)>, Json(p): Json<Actualizar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let (proyecto, datos) = instaladas_con_datos(&e).remove(&(tid, app.clone())).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa app no está instalada desde esta tienda"))?;
    let t = leer_compose_app(&e, tid, &app)?;
    let c = leer_compose(&t).map_err(|m| error(StatusCode::UNPROCESSABLE_ENTITY, &m))?;
    if !c["x-crewdeck"]["fuente"].is_null() {
        return Err(error(StatusCode::CONFLICT, "La versión nueva de la tienda se construye desde su código: instálala de nuevo con «Construir desde el código»"));
    }
    // Mismo compose: ya está al día. Las imágenes van fijadas por digest, así que solo cambian cuando cambia la tienda.
    if datos["huella"].as_str() == Some(huella(&t).as_str()) {
        return Err(error(StatusCode::CONFLICT, "Ya está al día con la tienda"));
    }
    let lugar = Lugar::de(&e, &proyecto);
    let r = riesgos(&c, &lugar);
    if !r.is_empty() && !p.acepto_riesgos {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "La versión nueva pide permisos delicados: revísalos y acéptalos para actualizar".into(), Some(json!({ "riesgos": r }))));
    }
    let dir = crate::docker::dir_proyectos(&e).join(&proyecto);
    let actual_txt = std::fs::read_to_string(dir.join("compose.yaml")).unwrap_or_default();
    let actual: Value = serde_json::from_str(&actual_txt).or_else(|_| leer_compose(&actual_txt)).unwrap_or(Value::Null);
    let base = datos["base_datos"].as_str().unwrap_or("/srv/crewdeck").to_string();
    let inst = Instalar { base_datos: base, puertos: puertos_instalados(&actual), acepto_riesgos: true, mi_contrasena: String::new(), codigo: String::new(), codigo_portero: String::new(), equipo: 0 };
    let (mut compose, avisos) = adaptar(&c, &proyecto, tid, &app, &inst, ids_crewdeck());
    rechazar_bloqueos(&compose, &lugar)?;
    // Imágenes: la misma referencia que ya había conserva su digest; las que cambian se resuelven y se enseñan antes.
    conservar_digests(&mut compose, &datos["imagenes"]);
    let imagenes = fijar_imagenes(&mut compose).await?;
    let cambios = imagenes_que_cambian(&datos["imagenes"], &imagenes);
    let vistas: Option<HashMap<String, String>> = p.imagenes.clone();
    let confirmadas = vistas.is_some_and(|v| cambios.iter().all(|x| x["ahora"].as_str().is_some_and(|a| v.get(x["servicio"].as_str().unwrap_or("")).map(String::as_str) == Some(a))));
    if !cambios.is_empty() && !confirmadas {
        return Err(crate::api::Error(
            StatusCode::PRECONDITION_REQUIRED,
            "Mira las imágenes que van a cambiar y confirma para actualizar".into(),
            Some(json!({ "imagenes_nuevas": cambios, "imagenes": imagenes })),
        ));
    }
    // Lo delicado que no pedía la versión instalada: la contraseña otra vez (y el portero abre su ventana). También si
    // la web la manda porque el portero la pidió con un 403 (antes se ignoraba y la ventana quedaba en bucle).
    let antes = delicados(&riesgos(&actual, &lugar));
    let nuevos: Vec<String> = delicados(&riesgos(&compose, &lugar)).into_iter().filter(|x| !antes.contains(x)).collect();
    reautenticar(&e, ip.ip(), &yo, &proyecto, &nuevos, &p.mi_contrasena, &p.codigo, &p.codigo_portero, "actualizar app de la tienda").await?;
    let texto_compose = serde_json::to_string_pretty(&compose).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo preparar la app"))?;
    let r = crate::docker::actualizar_interno(&e, &proyecto, Some(&texto_compose)).await?;
    let mut nuevos = datos.clone();
    nuevos["huella"] = json!(huella(&t));
    nuevos["actualizada"] = json!(crate::datos::ahora());
    nuevos["imagenes"] = imagenes;
    let _ = std::fs::write(dir.join(ARCHIVO_EXTRA), nuevos.to_string());
    Ok(Json(json!({ "proyecto": proyecto, "avisos": avisos, "actualizados": r["actualizados"], "salida": r["salida"], "imagenes_cambiadas": cambios })))
}

/// `repo:etiqueta@sha256:…` → `repo:etiqueta`.
fn sin_digest(img: &str) -> &str {
    if digest_de(img).is_some() { img.rsplit_once('@').map(|x| x.0).unwrap_or(img) } else { img }
}

/// Cada servicio cuya imagen (sin digest) es la misma que la instalada se queda con el digest instalado: mover la
/// etiqueta en el registro no cambia nada si la tienda no cambió esa imagen.
pub(crate) fn conservar_digests(compose: &mut Value, instaladas: &Value) {
    for (n, s) in compose["services"].as_object_mut().into_iter().flatten() {
        let (Some(img), Some(antes)) = (s["image"].as_str().map(String::from), instaladas[n.as_str()].as_str()) else { continue };
        if digest_de(&img).is_none() && digest_de(antes).is_some() && sin_digest(antes) == img {
            s["image"] = json!(antes);
        }
    }
}

/// Servicio → (antes, ahora) de las imágenes que cambian.
pub(crate) fn imagenes_que_cambian(antes: &Value, ahora: &Value) -> Vec<Value> {
    ahora.as_object().into_iter().flatten().filter(|(s, v)| antes[s.as_str()] != **v).map(|(s, v)| json!({ "servicio": s, "antes": antes[s.as_str()], "ahora": v })).collect()
}

/// Pone cada imagen del compose por su digest: si la tienda ya lo trae (`imagen@sha256:…`) se deja; si no, se baja y
/// se fija el que tiene ahora. Devuelve servicio → referencia fijada.
pub(crate) async fn fijar_imagenes(compose: &mut Value) -> R<Value> {
    let mut m = Map::new();
    let Some(servicios) = compose["services"].as_object_mut() else { return Ok(Value::Object(m)) };
    for (n, s) in servicios.iter_mut() {
        // Las que se construyen aquí (`build:`) no están en ningún registro: se quedan con su nombre local.
        if !s["build"].is_null() {
            continue;
        }
        let Some(img) = s["image"].as_str().map(String::from) else { continue };
        let fija = if digest_de(&img).is_some() { img } else { crate::docker::fijar_digest(&img).await.map_err(|x| error(StatusCode::BAD_GATEWAY, &format!("No se pudo bajar la imagen {img}: {x}")))? };
        s["image"] = json!(fija);
        m.insert(n.clone(), json!(fija));
    }
    Ok(Value::Object(m))
}

/// `repo[:etiqueta]@sha256:<64 hex>` → el digest.
pub(crate) fn digest_de(img: &str) -> Option<&str> {
    let (_, d) = img.rsplit_once('@')?;
    let h = d.strip_prefix("sha256:")?;
    (h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())).then_some(d)
}

/// `crewdeck tienda clave <carpeta>` y `crewdeck tienda firmar <repositorio> <clave secreta>`: para quien mantiene
/// una tienda (DISENO §5.18). Nunca se guarda una clave en el repositorio de la tienda: solo la pública.
pub fn cli(resto: &[String]) -> Result<String, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    match resto.first().map(String::as_str) {
        Some("clave") => {
            let dir = PathBuf::from(resto.get(1).ok_or("Uso: crewdeck tienda clave <carpeta fuera del repositorio>")?);
            {
                use std::os::unix::fs::DirBuilderExt;
                std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            let (sec, publ) = (dir.join("crewdeck-tienda.clave"), dir.join(CLAVE_PUB));
            if sec.exists() || publ.exists() {
                return Err(format!("Ya hay una clave en {}: no se sobrescribe", dir.display()));
            }
            let s = crate::firma::Secreta::nueva();
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&sec).map_err(|e| e.to_string())?;
            f.write_all(s.texto().as_bytes()).map_err(|e| e.to_string())?;
            std::fs::write(&publ, s.publica_texto()).map_err(|e| e.to_string())?;
            Ok(format!(
                "Clave secreta: {} (600; guárdala fuera del repositorio y con copia).\nClave pública: {} (va en la raíz de la tienda).\nPara la tienda oficial, la línea que va en CLAVE_OFICIAL (nucleo/src/tienda.rs):\n{}",
                sec.display(),
                publ.display(),
                s.publica().base64()
            ))
        }
        Some("firmar") => {
            let (Some(repo), Some(clave)) = (resto.get(1), resto.get(2)) else { return Err("Uso: crewdeck tienda firmar <repositorio> <clave secreta>".into()) };
            let repo = PathBuf::from(repo);
            let s = crate::firma::Secreta::leer(&std::fs::read_to_string(clave).map_err(|e| format!("{clave}: {e}"))?)?;
            if repo.join(CLAVE_PUB).is_file() {
                let p = crate::firma::Publica::leer(&std::fs::read_to_string(repo.join(CLAVE_PUB)).map_err(|e| e.to_string())?)?;
                if p != s.publica() {
                    return Err(format!("{CLAVE_PUB} del repositorio es de otra clave: cámbiala a propósito (las tiendas que la aceptaron quedarán bloqueadas hasta aceptar la nueva)"));
                }
            } else {
                std::fs::write(repo.join(CLAVE_PUB), s.publica_texto()).map_err(|e| e.to_string())?;
            }
            let ind = hacer_indice(&repo)?;
            let texto = serde_json::to_vec_pretty(&ind).map_err(|e| e.to_string())?;
            std::fs::write(repo.join(INDICE_FIRMADO), &texto).map_err(|e| e.to_string())?;
            std::fs::write(repo.join(FIRMA), s.firmar(&texto, &format!("crewdeck-indice fecha:{}", ind["fecha"]))).map_err(|e| e.to_string())?;
            Ok(format!("Firmados {} archivos: {INDICE_FIRMADO}, {FIRMA} y {CLAVE_PUB}. Súbelos con el resto (git add, commit y push).", ind["archivos"].as_object().map_or(0, |m| m.len())))
        }
        _ => Err("Uso: crewdeck tienda clave <carpeta> | crewdeck tienda firmar <repositorio> <clave secreta>".into()),
    }
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn direcciones_de_tiendas() {
        assert!(super::url_permitida("https://github.com/casa/crewdeck-apps", false));
        assert!(!super::url_permitida("https://github.com/AxelFMoreno/crewdeck-apps", false));
        assert!(super::url_permitida("https://github.com/AxelFMoreno/crewdeck-apps", true));
        assert!(!super::url_permitida("https://yo:clave@github.com/x/y", true));
        assert!(!super::url_permitida("ssh://github.com/x/y", true));
        assert!(!super::url_permitida("https://", true));
    }

    use super::*;

    const JELLY: &str = "name: jellyfin\nservices:\n  jellyfin:\n    image: linuxserver/jellyfin:1\n    devices:\n      - /dev/no-existe-crewdeck:/dev/x\n    environment:\n      PUID: $PUID\n      TZ: $TZ\n    ports:\n      - target: 8096\n        published: \"8097\"\n        protocol: tcp\n      - \"7359:7359/udp\"\n    volumes:\n      - type: bind\n        source: /DATA/AppData/$AppID/config\n        target: /config\n      - type: bind\n        source: /opt/no-existe-crewdeck\n        target: /x\n      - /var/run/docker.sock:/var/run/docker.sock\n    x-casaos:\n      ports:\n        - container: \"8096\"\n          description:\n            en_US: WebUI\nx-casaos:\n  title:\n    en_US: Jellyfin\n  category: Media\n  architectures: [amd64, arm64]\n  port_map: \"8097\"\n";

    #[test]
    fn lee_y_resume() {
        let c = leer_compose(JELLY).unwrap();
        let r = resumen_app("Jellyfin", &c, false);
        assert_eq!(r["titulo"], "Jellyfin");
        assert_eq!(r["categoria"], "Media");
        assert!(leer_compose("hola: [").is_err());
        assert!(leer_compose("a: 1").is_err());
    }

    #[test]
    fn puertos_y_riesgos() {
        assert_eq!(puerto(&json!("8080:80")), Some((Some("8080".into()), "80".into(), "tcp".into())));
        assert_eq!(puerto(&json!("127.0.0.1:53:53/udp")), Some((Some("53".into()), "53".into(), "udp".into())));
        let c = leer_compose(JELLY).unwrap();
        let r = riesgos(&c, &lugar());
        // docker.sock se marca aunque no exista: pedirlo ya es delicado.
        assert!(r.iter().any(|x| x["tipo"] == "docker"));
        // Lo que no existe en este equipo no cuenta como riesgo (se omite al instalar).
        assert!(!r.iter().any(|x| x["tipo"] == "dispositivos"));
        assert!(!r.iter().any(|x| x["texto"].as_str().unwrap().contains("/opt/no-existe-crewdeck")));
        let priv_ = leer_compose("services:\n  a:\n    image: x\n    privileged: true\n    network_mode: host\n    volumes:\n      - /etc:/etc-host\n").unwrap();
        let r = riesgos(&priv_, &lugar());
        assert_eq!(r.len(), 3);
    }

    fn lugar() -> Lugar {
        Lugar { datos: "/var/lib/crewdeck-prueba".into(), proyecto: "/var/lib/crewdeck-prueba/compose/app".into(), remoto: None }
    }

    #[test]
    fn carpeta_del_propio_proyecto_no_es_delicada() {
        let l = Lugar { datos: "/var/lib/crewdeck".into(), proyecto: "/var/lib/crewdeck/compose/app".into(), remoto: None };
        assert!(delicado_para_admin("services:\n  a:\n    image: x\n    volumes: [\"./html:/www:ro\"]\n", &l).is_empty());
        assert!(!delicado_para_admin("services:\n  a:\n    image: x\n    volumes: [\"../../secretos:/s\"]\n", &l).is_empty());
    }

    #[test]
    fn montajes_de_los_secretos() {
        let l = lugar();
        let c = leer_compose(
            "services:\n  a:\n    image: x\n    security_opt: [\"seccomp:unconfined\"]\n    ipc: host\n    env_file: /etc/x.env\n    build: /srv/otra\n    volumes:\n      - ../../secretos:/s\n      - ./config:/config\n      - type: bind\n        source: ../..\n        target: /x\n      - v:/host\nvolumes:\n  v:\n    driver_opts:\n      type: none\n      o: bind\n      device: /\nsecrets:\n  s:\n    file: ~/secretos/forgejo\n",
        )
        .unwrap();
        let r = riesgos(&c, &l);
        let tipos: Vec<&str> = r.iter().filter_map(|x| x["tipo"].as_str()).collect();
        for t in ["seguridad", "equipo", "archivo", "build", "bloqueado", "carpeta"] {
            assert!(tipos.contains(&t), "{t}: {tipos:?}");
        }
        assert_eq!(r.iter().filter(|x| x["tipo"] == "bloqueado").count(), 2);
        let b = bloqueos(&c, &l);
        // ../../secretos, ../.., el volumen con device / y el secreto en ~ (la carpeta propia ./config no).
        assert_eq!(b.len(), 4, "{b:?}");
        assert!(!b.iter().any(|x| x.contains("./config")));
        assert!(bloqueos(&leer_compose("services:\n  a:\n    image: x\n    volumes:\n      - ${HOME}/x:/x\n").unwrap(), &l).len() == 1);
        assert!(bloqueos(&leer_compose("services:\n  a:\n    image: x\n    volumes:\n      - /srv/fotos:/fotos\n      - ./datos:/datos\n").unwrap(), &l).is_empty());
        assert_eq!(ruta_real(Ruta::new("/no-existe-crewdeck/a/../b/./c")), PathBuf::from("/no-existe-crewdeck/b/c"));
    }

    #[test]
    fn adapta() {
        let c = leer_compose(JELLY).unwrap();
        let p = Instalar { base_datos: "/mnt/crewdeck/datos".into(), puertos: HashMap::from([("8096".into(), 18096)]), acepto_riesgos: true, mi_contrasena: String::new(), codigo: String::new(), codigo_portero: String::new(), equipo: 0 };
        let (a, avisos) = adaptar(&c, "jellyfin", 1, "Jellyfin", &p, (999, 998));
        let s = &a["services"]["jellyfin"];
        assert_eq!(s["volumes"][0]["source"], "/mnt/crewdeck/datos/AppData/jellyfin/config");
        assert_eq!(s["volumes"][0]["bind"]["create_host_path"], true);
        // La carpeta que no existe se omite; docker.sock se queda solo si hay Docker en el equipo de pruebas.
        let hay_docker = Ruta::new("/var/run/docker.sock").exists();
        assert_eq!(s["volumes"].as_array().unwrap().len(), if hay_docker { 2 } else { 1 });
        assert_eq!(s["ports"][0]["published"], "18096");
        assert_eq!(s["environment"]["PUID"], "999");
        assert!(s["devices"].as_array().unwrap().is_empty());
        assert!(s.get("x-casaos").is_none() && a.get("x-casaos").is_none());
        // Un servicio sin carpetas ni dispositivos no debe ganar claves vacías (compose las rechaza).
        let simple = leer_compose("services:\n  a:\n    image: x\n").unwrap();
        let (b, _) = adaptar(&simple, "a", 1, "A", &p, (1, 1));
        assert_eq!(b["services"]["a"].as_object().unwrap().len(), 1);
        assert_eq!(a["x-crewdeck"]["titulo"], "Jellyfin");
        assert_eq!(avisos.len(), if hay_docker { 2 } else { 3 });
    }

    #[test]
    fn conserva_puertos() {
        let c = json!({ "services": { "a": { "ports": [ { "target": 80, "published": "18080" }, "2222:22/tcp", "9000" ] } } });
        let m = puertos_instalados(&c);
        assert_eq!(m.get("80"), Some(&18080));
        assert_eq!(m.get("22"), Some(&2222));
        assert_eq!(m.len(), 2);
        assert_ne!(huella("a"), huella("b"));
    }

    #[test]
    fn validaciones() {
        assert!(url_valida("https://github.com/IceWhaleTech/CasaOS-AppStore"));
        assert!(!url_valida("http://x.com/a") && !url_valida("https://u:p@x.com/a") && !url_valida("file:///etc") && !url_valida("https:// x"));
        assert!(base_valida("/mnt/crewdeck/datos") && base_valida("/srv/crewdeck") && base_valida("/DATA"));
        assert!(!base_valida("/") && !base_valida("/etc") && !base_valida("/etc/x") && !base_valida("relativa") && !base_valida("/a/../etc") && !base_valida("/var/lib/crewdeck/x"));
        assert!(app_valida("Jellyfin") && !app_valida("../x") && !app_valida(".git"));
        assert_eq!(nombre_de_url("https://github.com/IceWhaleTech/CasaOS-AppStore.git"), "IceWhaleTech/CasaOS-AppStore");
    }

    /// Tienda firmada con un par de PRUEBA (semilla fija; nunca una clave real).
    #[test]
    fn tiendas_firmadas() {
        use crate::firma::Secreta;
        let dir = std::env::temp_dir().join(format!("crewdeck-tienda-firma-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Apps/Eco")).unwrap();
        std::fs::write(dir.join("Apps/Eco/docker-compose.yml"), "services:\n  a:\n    image: x\n").unwrap();
        std::fs::write(dir.join("featured-apps.json"), "[\"Eco\"]").unwrap();
        let clave = Secreta::de_semilla(*b"tiendaA1", [3u8; 32]);
        let firmar = |k: &Secreta, fecha: i64| {
            let mut ind = hacer_indice(&dir).unwrap();
            ind["fecha"] = json!(fecha);
            let t = serde_json::to_vec(&ind).unwrap();
            std::fs::write(dir.join(INDICE_FIRMADO), &t).unwrap();
            std::fs::write(dir.join(FIRMA), k.firmar(&t, "prueba")).unwrap();
            std::fs::write(dir.join(CLAVE_PUB), k.publica_texto()).unwrap();
        };
        // Sin firma: externa vale con aviso; la oficial nunca.
        assert_eq!(comprobar_firma(&dir, None, false, None), Firma::SinFirma);
        assert!(matches!(comprobar_firma(&dir, None, true, None), Firma::Mala(_)));
        firmar(&clave, 100);
        assert_eq!(archivos_usados(&dir), vec!["Apps/Eco/docker-compose.yml".to_string(), "featured-apps.json".to_string()]);
        // Primera vez: la clave espera confirmación. Con la clave aceptada: buena.
        let p = clave.publica();
        assert_eq!(comprobar_firma(&dir, None, false, None), Firma::PorConfirmar(p.base64()));
        let Firma::Buena(m, Some(100)) = comprobar_firma(&dir, Some(&p), false, None) else { panic!() };
        assert!(archivo_firmado(&Some(m.clone()), "Apps/Eco/docker-compose.yml", b"services:\n  a:\n    image: x\n"));
        assert!(!archivo_firmado(&Some(m), "Apps/Eco/docker-compose.yml", b"services:\n  a:\n    image: malo\n"));
        // Un compose cambiado tras firmar: bloqueada.
        std::fs::write(dir.join("Apps/Eco/docker-compose.yml"), "services:\n  a:\n    image: malo\n").unwrap();
        assert!(matches!(comprobar_firma(&dir, Some(&p), false, None), Firma::Mala(m) if m.contains("no coincide")));
        // Índice alterado (sin volver a firmar): la firma no cuadra.
        std::fs::write(dir.join(INDICE_FIRMADO), b"{\"formato\":1,\"archivos\":{}}").unwrap();
        assert!(matches!(comprobar_firma(&dir, Some(&p), false, None), Firma::Mala(_)));
        // Firmada con otra clave (y su .pub): clave cambiada, bloqueada hasta aceptarla. En la oficial, mala.
        let otra = Secreta::de_semilla(*b"tiendaB2", [4u8; 32]);
        firmar(&otra, 200);
        assert_eq!(comprobar_firma(&dir, Some(&p), false, None), Firma::ClaveCambiada(otra.publica().base64()));
        assert!(matches!(comprobar_firma(&dir, Some(&p), true, None), Firma::Mala(_)));
        // Una copia más vieja que la ya vista: no.
        assert!(matches!(comprobar_firma(&dir, Some(&otra.publica()), false, Some(300)), Firma::Mala(m) if m.contains("más viejo")));
        // Un índice firmado sin fecha (hecho a mano): no vale, o se podría volver a servir cuando fuera viejo.
        {
            let mut ind = hacer_indice(&dir).unwrap();
            ind.as_object_mut().unwrap().remove("fecha");
            let t = serde_json::to_vec(&ind).unwrap();
            std::fs::write(dir.join(INDICE_FIRMADO), &t).unwrap();
            std::fs::write(dir.join(FIRMA), otra.firmar(&t, "prueba")).unwrap();
            assert!(matches!(comprobar_firma(&dir, Some(&otra.publica()), false, None), Firma::Mala(m) if m.contains("fecha")));
        }
        // Quitar la firma cuando ya la tenía: no.
        std::fs::remove_file(dir.join(FIRMA)).unwrap();
        assert!(matches!(comprobar_firma(&dir, Some(&otra.publica()), false, None), Firma::Mala(_)));
        assert_eq!(digest_de("nginx:1@sha256:".to_string().as_str()), None);
        let d = format!("nginx:1@sha256:{}", "a".repeat(64));
        assert!(digest_de(&d).is_some() && digest_de("nginx:1").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn include_y_extends_no_se_admiten() {
        let l = Lugar { datos: PathBuf::from("/var/lib/crewdeck"), proyecto: PathBuf::from("/var/lib/crewdeck/compose/eco"), remoto: None };
        let c = leer_compose("include:\n  - oci://registro/malo:latest\nservices:\n  a:\n    image: x\n").unwrap();
        assert!(bloqueos(&c, &l).iter().any(|b| b.contains("include")), "{:?}", bloqueos(&c, &l));
        assert!(rechazar_bloqueos(&c, &l).is_err());
        let c = leer_compose("services:\n  a:\n    extends:\n      file: /etc/otro.yml\n      service: b\n").unwrap();
        assert!(bloqueos(&c, &l).iter().any(|b| b.contains("extends")));
        // A mano (Docker → proyectos): pide la contraseña otra vez.
        assert!(!delicado_para_admin("include:\n  - ../otro/compose.yaml\nservices:\n  a:\n    image: x\n", &l).is_empty());
        // Lo normal sigue valiendo.
        let c = leer_compose("version: '3'\nname: eco\nx-casaos: {}\nservices:\n  a:\n    image: x\nnetworks: {}\nvolumes: {}\n").unwrap();
        assert!(bloqueos(&c, &l).is_empty(), "{:?}", bloqueos(&c, &l));
    }

    #[test]
    fn digests_conservados_al_actualizar() {
        let d1 = format!("nginx:1.27@sha256:{}", "a".repeat(64));
        let d2 = format!("redis:7@sha256:{}", "b".repeat(64));
        let instaladas = json!({ "web": d1, "cache": d2 });
        let mut c = json!({ "services": { "web": { "image": "nginx:1.27" }, "cache": { "image": "redis:8" }, "nuevo": { "image": "eco:1" } } });
        conservar_digests(&mut c, &instaladas);
        // Misma referencia: el digest instalado (aunque alguien moviera la etiqueta). Otra: se resolverá y enseñará.
        assert_eq!(c["services"]["web"]["image"], json!(d1));
        assert_eq!(c["services"]["cache"]["image"], json!("redis:8"));
        assert_eq!(c["services"]["nuevo"]["image"], json!("eco:1"));
        let ahora = json!({ "web": d1, "cache": "redis:8@sha256:cc", "nuevo": "eco:1@sha256:dd" });
        let v = imagenes_que_cambian(&instaladas, &ahora);
        assert_eq!(v.len(), 2);
        assert!(v.iter().any(|x| x["servicio"] == "cache" && x["antes"] == json!(d2)));
        assert!(v.iter().any(|x| x["servicio"] == "nuevo" && x["antes"].is_null()));
    }
}
