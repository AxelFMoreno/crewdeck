//! Fase 5, X2: respaldos con recetas (DISENO §5.7). Qué (carpetas, discos, volúmenes de Docker, datos de Crewdeck),
//! a dónde (un disco de este servidor, otro equipo por SFTP o una nube compatible con S3) y cada cuánto, con restic:
//! cifrado, sin duplicados y con retención. Historial, prueba de restauración periódica y restaurar a una carpeta nueva.
//!
//! Reparto de confianza:
//! - El núcleo (sin privilegios) guarda las recetas y escribe un pedido en `<datos>/respaldos-trabajo/<id>/pedido.json`.
//! - El ayudante (root) lee ese pedido, lo **valida por su cuenta** (orígenes y destinos permitidos, nada del sistema),
//!   escribe el trabajo validado en `/var/lib/crewdeck-respaldos/<id>/trabajo.json` (root, 600) y lo lanza con
//!   `systemd-run` como unidad aparte (`crewdeck-respaldo-<id>`): así no bloquea al ayudante durante horas.
//! - El trabajo (`crewdeck respaldo-trabajo <id>`, root) corre restic y deja `estado.json` y `copias.json` (root:crewdeck, 640).
//! La clave del repositorio y las credenciales de la nube viven en `<datos>/secretos/respaldos/` (600) y nunca van en argumentos.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::{Path as Ruta, PathBuf};
use std::time::Duration;

/// Carpeta de los trabajos (la escribe solo root).
pub const DIR_ROOT: &str = "/var/lib/crewdeck-respaldos";
const CACHE: &str = "/var/cache/crewdeck-restic";
/// Además de lo que no es del sistema (la misma lista que las carpetas de Crewdeck), se permiten los volúmenes de Docker.
const VOLUMENES: &str = "/var/lib/docker/volumes/";
const MAX_ORIGENES: usize = 20;
const CADAS: [i64; 5] = [1, 6, 12, 24, 168];

// =====================================================================
// Núcleo
// =====================================================================

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    // Versión de prueba sin AUTOINCREMENT (los ids se reutilizaban): se rehace conservando las filas.
    let vieja: Option<String> = c.query_row("SELECT sql FROM sqlite_master WHERE type='table' AND name='respaldos_recetas'", [], |r| r.get(0)).optional()?;
    if vieja.is_some_and(|x| !x.contains("AUTOINCREMENT")) {
        c.execute_batch("ALTER TABLE respaldos_recetas RENAME TO respaldos_recetas_vieja;")?;
    }
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS respaldos_recetas (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            nombre TEXT NOT NULL UNIQUE,
            origenes TEXT NOT NULL,
            destino TEXT NOT NULL,
            cada_horas INTEGER NOT NULL DEFAULT 24,
            hora INTEGER NOT NULL DEFAULT 3,
            retencion TEXT NOT NULL,
            prueba_dias INTEGER NOT NULL DEFAULT 30,
            activa INTEGER NOT NULL DEFAULT 1,
            creada INTEGER NOT NULL,
            ultimo_intento INTEGER,
            ultimo_ok INTEGER,
            ultima_prueba INTEGER,
            registrado TEXT NOT NULL DEFAULT ''
         );
         CREATE TABLE IF NOT EXISTS respaldos_historial (
            id INTEGER PRIMARY KEY,
            receta INTEGER NOT NULL,
            receta_nombre TEXT NOT NULL,
            accion TEXT NOT NULL,
            empezo INTEGER NOT NULL,
            termino INTEGER,
            ok INTEGER NOT NULL DEFAULT 0,
            error TEXT,
            resumen TEXT,
            por TEXT NOT NULL
         );",
    )?;
    let hay_vieja: bool = c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='respaldos_recetas_vieja'", [], |r| r.get::<_, i64>(0)).map(|n| n > 0)?;
    if hay_vieja {
        c.execute_batch(&format!("INSERT INTO respaldos_recetas ({COLS}) SELECT {COLS} FROM respaldos_recetas_vieja; DROP TABLE respaldos_recetas_vieja;"))?;
    }
    // Etiqueta de restic propia de cada receta (única entre Crewdeck: el id local se repite en otro servidor que use el
    // mismo destino, y el olvido podaría sus copias). Las recetas de antes conservan la suya para no perder sus copias.
    let tiene: bool = c.query_row("SELECT COUNT(*) FROM pragma_table_info('respaldos_recetas') WHERE name='etiqueta'", [], |r| r.get::<_, i64>(0)).map(|n| n > 0)?;
    if !tiene {
        c.execute_batch("ALTER TABLE respaldos_recetas ADD COLUMN etiqueta TEXT;")?;
    }
    c.execute_batch("UPDATE respaldos_recetas SET etiqueta = 'crewdeck-receta-' || id WHERE etiqueta IS NULL OR etiqueta = '';")?;
    Ok(())
}

fn etiqueta_nueva() -> String {
    format!("crewdeck-{}", crate::datos::codigo_aleatorio(12).to_ascii_lowercase())
}

/// Etiqueta de restic válida («crewdeck-» y letras, números o guiones); si no, la de antes (por id).
fn etiqueta_valida(p: &Value, id: i64) -> String {
    p["etiqueta"]
        .as_str()
        .filter(|s| s.len() <= 48 && s.strip_prefix("crewdeck-").is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')))
        .map(String::from)
        .unwrap_or_else(|| format!("crewdeck-receta-{id}"))
}

fn dir_trabajo(e: &Estado, id: i64) -> PathBuf {
    e.0.config.datos.join("respaldos-trabajo").join(id.to_string())
}
fn dir_secretos(datos: &Ruta) -> PathBuf {
    datos.join("secretos").join("respaldos")
}
fn archivo_clave(datos: &Ruta, id: i64) -> PathBuf {
    dir_secretos(datos).join(format!("{id}.clave"))
}
fn archivo_nube(datos: &Ruta, id: i64) -> PathBuf {
    dir_secretos(datos).join(format!("{id}.s3"))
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
    std::fs::rename(&tmp, ruta).map_err(|e| e.to_string())
}

#[derive(Deserialize, Clone)]
pub struct Pedido {
    nombre: String,
    /// [{tipo: "carpeta"|"disco"|"volumen"|"crewdeck", valor}] (valor: id de carpeta, nombre del disco o del volumen).
    origenes: Vec<Value>,
    /// {tipo: "disco", ruta} | {tipo: "equipo", equipo, ruta} | {tipo: "s3", endpoint, bucket, prefijo}
    destino: Value,
    #[serde(default = "por_defecto_cada")]
    cada_horas: i64,
    #[serde(default = "por_defecto_hora")]
    hora: i64,
    #[serde(default)]
    retencion: Option<Value>,
    #[serde(default = "por_defecto_prueba")]
    prueba_dias: i64,
    #[serde(default = "si")]
    activa: bool,
    /// Solo al crear: la clave de un respaldo que ya existe (para conectarse a él desde un Crewdeck nuevo).
    #[serde(default)]
    clave: Option<String>,
    /// Credenciales de la nube {access_key, secret}. Al cambiar, si no viene, se conserva la guardada.
    #[serde(default)]
    s3: Option<Value>,
}
fn por_defecto_cada() -> i64 {
    24
}
fn por_defecto_hora() -> i64 {
    3
}
fn por_defecto_prueba() -> i64 {
    30
}
fn si() -> bool {
    true
}

fn nombre_volumen_valido(n: &str) -> bool {
    !n.is_empty() && n.len() <= 128 && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && n.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}
fn ruta_remota_valida(r: &str) -> bool {
    r.starts_with('/') && r.len() <= 300 && !r.split('/').any(|x| x == "..") && r.chars().all(|c| c.is_ascii_alphanumeric() || "/_.-".contains(c))
}
fn bucket_valido(b: &str) -> bool {
    (3..=63).contains(&b.len()) && b.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-".contains(c)) && !b.starts_with(['.', '-'])
}
fn endpoint_valido(u: &str) -> bool {
    let Some(resto) = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://")) else { return false };
    let resto = resto.trim_end_matches('/');
    !resto.is_empty() && resto.len() <= 200 && resto.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c))
}
fn prefijo_valido(p: &str) -> bool {
    p.is_empty() || (p.len() <= 200 && !p.split('/').any(|x| x == ".." || x.is_empty()) && p.chars().all(|c| c.is_ascii_alphanumeric() || "/_.-".contains(c)))
}

/// Comprueba una receta (lo que se puede comprobar sin root) y la deja normalizada.
fn validar(e: &Estado, p: &Pedido) -> Result<(String, Vec<Value>, Value, Value), String> {
    let nombre = p.nombre.split_whitespace().collect::<Vec<_>>().join(" ");
    if nombre.is_empty() || nombre.chars().count() > 60 {
        return Err("El nombre va de 1 a 60 caracteres".into());
    }
    if p.origenes.is_empty() || p.origenes.len() > MAX_ORIGENES {
        return Err(format!("Elige de 1 a {MAX_ORIGENES} cosas que respaldar"));
    }
    let mut origenes = vec![];
    for o in &p.origenes {
        let tipo = o["tipo"].as_str().unwrap_or("");
        let v = match tipo {
            "carpeta" => {
                let id = o["valor"].as_i64().or_else(|| o["valor"].as_str().and_then(|x| x.parse().ok())).ok_or("Carpeta no válida")?;
                let existe: bool = e.0.datos.c().query_row("SELECT COUNT(*) FROM carpetas WHERE id=?1", [id], |r| r.get::<_, i64>(0)).map(|n| n > 0).unwrap_or(false);
                if !existe {
                    return Err("Esa carpeta ya no existe".into());
                }
                json!({ "tipo": "carpeta", "valor": id })
            }
            "disco" => {
                let n = o["valor"].as_str().unwrap_or("");
                if n.is_empty() || n.contains('/') || n.starts_with('.') {
                    return Err("Disco no válido".into());
                }
                json!({ "tipo": "disco", "valor": n })
            }
            "volumen" => {
                let n = o["valor"].as_str().unwrap_or("");
                if !nombre_volumen_valido(n) {
                    return Err("Volumen de Docker no válido".into());
                }
                json!({ "tipo": "volumen", "valor": n })
            }
            "crewdeck" => json!({ "tipo": "crewdeck" }),
            // El Forgejo de Crewdeck (repositorios, base de datos y ajustes): vive dentro de los datos de Crewdeck y
            // «Datos de Crewdeck» no lo lleva.
            "forgejo" => {
                if !e.0.config.datos.join("forgejo").is_dir() {
                    return Err("Forgejo no está instalado en este Crewdeck".into());
                }
                json!({ "tipo": "forgejo" })
            }
            _ => return Err("Tipo de origen desconocido (carpeta, disco, volumen, crewdeck o forgejo)".into()),
        };
        if !origenes.contains(&v) {
            origenes.push(v);
        }
    }
    let d = &p.destino;
    let destino = match d["tipo"].as_str().unwrap_or("") {
        "disco" => {
            let r = d["ruta"].as_str().unwrap_or("").trim_end_matches('/');
            if !ruta_remota_valida(r) || r.matches('/').count() < 2 {
                return Err("El destino va como /ruta/carpeta en un disco de este servidor, fuera de las carpetas del sistema (solo letras, números, / _ . -)".into());
            }
            if crate::api::RUTAS_PROHIBIDAS.iter().any(|x| Ruta::new(r).starts_with(x) || Ruta::new(x).starts_with(r)) {
                return Err("Ese destino es una carpeta del sistema: elige un disco o una carpeta de datos".into());
            }
            json!({ "tipo": "disco", "ruta": r })
        }
        "equipo" => {
            let id = d["equipo"].as_i64().ok_or("Elige el equipo")?;
            let r = d["ruta"].as_str().unwrap_or("").trim_end_matches('/');
            if !ruta_remota_valida(r) || r == "/" {
                return Err("La carpeta del otro equipo va como /ruta/absoluta (solo letras, números, / _ . -)".into());
            }
            let (via, local): (String, bool) = e
                .0
                .datos
                .c()
                .query_row("SELECT COALESCE(via,'ssh'),local FROM equipos WHERE id=?1", [id], |x| Ok((x.get(0)?, x.get::<_, i64>(1)? != 0)))
                .map_err(|_| "Ese equipo no existe".to_string())?;
            if via == "agente" {
                return Err("Ese equipo usa el agente de equipo: para respaldar en él hace falta vincularlo por SSH".into());
            }
            if local {
                return Err("Ese equipo es este mismo servidor: usa «un disco de este servidor»".into());
            }
            json!({ "tipo": "equipo", "equipo": id, "ruta": r })
        }
        "s3" => {
            let ep = d["endpoint"].as_str().unwrap_or("").trim_end_matches('/');
            let b = d["bucket"].as_str().unwrap_or("");
            let pf = d["prefijo"].as_str().unwrap_or("").trim_matches('/');
            if !endpoint_valido(ep) {
                return Err("La dirección de la nube va como https://servidor (sin rutas)".into());
            }
            if !bucket_valido(b) {
                return Err("El nombre del bucket: 3 a 63 minúsculas, números, punto o guion".into());
            }
            if !prefijo_valido(pf) {
                return Err("La carpeta dentro del bucket no es válida".into());
            }
            json!({ "tipo": "s3", "endpoint": ep, "bucket": b, "prefijo": pf })
        }
        // Una nube conectada (encargo 53): restic por rclone.
        "nube" => {
            let id = d["nube"].as_i64().unwrap_or(0);
            let n = crate::nubes::nube(e, id).ok_or("Esa nube no existe")?;
            let r = d["ruta"].as_str().unwrap_or("").trim().trim_matches('/');
            if r.is_empty() || !prefijo_valido(r) {
                return Err("La carpeta dentro de la nube no es válida".into());
            }
            let base = crate::nubes::remoto(&n).split_once(':').map(|x| x.1.to_string()).unwrap_or_default();
            json!({ "tipo": "nube", "nube": id, "base": base, "ruta": r })
        }
        _ => return Err("Elige a dónde va el respaldo (disco, equipo, s3 o una nube)".into()),
    };
    if !CADAS.contains(&p.cada_horas) {
        return Err("Cada cuánto: 1, 6, 12, 24 o 168 horas".into());
    }
    if !(0..=23).contains(&p.hora) {
        return Err("La hora va de 0 a 23".into());
    }
    if !(0..=365).contains(&p.prueba_dias) {
        return Err("La prueba de restauración: cada 0 (nunca) a 365 días".into());
    }
    let r = p.retencion.clone().unwrap_or(json!({}));
    let num = |k: &str, def: i64| -> Result<i64, String> {
        let n = r[k].as_i64().unwrap_or(def);
        if (0..=1000).contains(&n) {
            Ok(n)
        } else {
            Err("La retención va de 0 a 1000".into())
        }
    };
    let retencion = json!({ "diarios": num("diarios", 7)?, "semanales": num("semanales", 4)?, "mensuales": num("mensuales", 12)? });
    Ok((nombre, origenes, destino, retencion))
}

fn guardar_nube(datos: &Ruta, id: i64, s3: &Value) -> Result<(), String> {
    let a = s3["access_key"].as_str().unwrap_or("").trim();
    let s = s3["secret"].as_str().unwrap_or("").trim();
    if a.is_empty() || s.is_empty() || a.len() > 200 || s.len() > 200 || a.chars().chain(s.chars()).any(|c| c.is_control()) {
        return Err("Faltan las credenciales de la nube (clave de acceso y secreta)".into());
    }
    escribir_secreto(&archivo_nube(datos, id), &json!({ "access_key": a, "secret": s }).to_string())
}

#[derive(Clone)]
struct Receta {
    id: i64,
    nombre: String,
    origenes: Vec<Value>,
    destino: Value,
    cada_horas: i64,
    hora: i64,
    retencion: Value,
    prueba_dias: i64,
    activa: bool,
    creada: i64,
    ultimo_intento: Option<i64>,
    ultimo_ok: Option<i64>,
    ultima_prueba: Option<i64>,
    registrado: String,
}

const COLS: &str = "id,nombre,origenes,destino,cada_horas,hora,retencion,prueba_dias,activa,creada,ultimo_intento,ultimo_ok,ultima_prueba,registrado";

fn fila(r: &rusqlite::Row) -> rusqlite::Result<Receta> {
    let j = |i: usize| -> rusqlite::Result<Value> { Ok(serde_json::from_str(&r.get::<_, String>(i)?).unwrap_or(Value::Null)) };
    Ok(Receta {
        id: r.get(0)?,
        nombre: r.get(1)?,
        origenes: j(2)?.as_array().cloned().unwrap_or_default(),
        destino: j(3)?,
        cada_horas: r.get(4)?,
        hora: r.get(5)?,
        retencion: j(6)?,
        prueba_dias: r.get(7)?,
        activa: r.get(8)?,
        creada: r.get(9)?,
        ultimo_intento: r.get(10)?,
        ultimo_ok: r.get(11)?,
        ultima_prueba: r.get(12)?,
        registrado: r.get(13)?,
    })
}

fn recetas(e: &Estado) -> Vec<Receta> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare(&format!("SELECT {COLS} FROM respaldos_recetas ORDER BY nombre")) else { return vec![] };
    q.query_map([], fila).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
}
fn receta(e: &Estado, id: i64) -> Option<Receta> {
    e.0.datos.c().query_row(&format!("SELECT {COLS} FROM respaldos_recetas WHERE id=?1"), [id], fila).optional().ok().flatten()
}

/// Lo que dejó el último trabajo (`estado.json`), si se puede leer.
fn estado_trabajo(id: i64) -> Option<Value> {
    std::fs::read_to_string(format!("{DIR_ROOT}/{id}/estado.json")).ok().and_then(|x| serde_json::from_str(&x).ok())
}
fn copias(id: i64) -> Vec<Value> {
    std::fs::read_to_string(format!("{DIR_ROOT}/{id}/copias.json")).ok().and_then(|x| serde_json::from_str::<Value>(&x).ok()).and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

fn describir_origen(e: &Estado, o: &Value) -> String {
    match o["tipo"].as_str().unwrap_or("") {
        "carpeta" => e.0.datos.c().query_row("SELECT nombre FROM carpetas WHERE id=?1", [o["valor"].as_i64().unwrap_or(0)], |r| r.get::<_, String>(0)).map(|n| format!("Carpeta {n}")).unwrap_or_else(|_| "Carpeta que ya no existe".into()),
        "disco" => format!("Disco {}", o["valor"].as_str().unwrap_or("?")),
        "volumen" => format!("Volumen {}", o["valor"].as_str().unwrap_or("?")),
        "forgejo" => "Forgejo de Crewdeck".into(),
        _ => "Datos de Crewdeck".into(),
    }
}
fn describir_destino(e: &Estado, d: &Value) -> String {
    match d["tipo"].as_str().unwrap_or("") {
        "disco" => d["ruta"].as_str().unwrap_or("?").to_string(),
        "equipo" => {
            let n: String = e.0.datos.c().query_row("SELECT nombre FROM equipos WHERE id=?1", [d["equipo"].as_i64().unwrap_or(0)], |r| r.get(0)).unwrap_or_else(|_| "equipo que ya no existe".into());
            format!("{n}:{}", d["ruta"].as_str().unwrap_or("?"))
        }
        "nube" => {
            let n = crate::nubes::nube(e, d["nube"].as_i64().unwrap_or(0)).map(|n| n.nombre).unwrap_or_else(|| "nube quitada".into());
            format!("{n}:/{}", d["ruta"].as_str().unwrap_or("?"))
        }
        _ => format!("{}/{}{}", d["endpoint"].as_str().unwrap_or("?"), d["bucket"].as_str().unwrap_or("?"), d["prefijo"].as_str().filter(|x| !x.is_empty()).map(|x| format!("/{x}")).unwrap_or_default()),
    }
}

fn vista(e: &Estado, r: &Receta) -> Value {
    let mut est = estado_trabajo(r.id).unwrap_or(Value::Null);
    let corriendo = est["termino"].is_null() && !est.is_null() && unidad_activa(r.id);
    if let Some(o) = est.as_object_mut() {
        o.remove("trabajo");
        o.insert("corriendo".into(), json!(corriendo));
    }
    let cs = copias(r.id);
    json!({
        "id": r.id, "nombre": r.nombre, "origenes": r.origenes, "destino": r.destino,
        "origenes_texto": r.origenes.iter().map(|o| describir_origen(e, o)).collect::<Vec<_>>(),
        "destino_texto": describir_destino(e, &r.destino),
        "cada_horas": r.cada_horas, "hora": r.hora, "retencion": r.retencion, "prueba_dias": r.prueba_dias, "activa": r.activa,
        "creada": r.creada, "ultimo_intento": r.ultimo_intento, "ultimo_ok": r.ultimo_ok, "ultima_prueba": r.ultima_prueba,
        "nube_configurada": r.destino["tipo"] == "s3" && archivo_nube(&e.0.config.datos, r.id).exists(),
        "trabajo": est,
        "copias": cs.len(),
        "ultima_copia": cs.last().cloned(),
    })
}

fn unidad_activa(id: i64) -> bool {
    std::process::Command::new("systemctl").args(["is-active", "--quiet", &format!("crewdeck-respaldo-{id}")]).status().is_ok_and(|s| s.success())
}

/// Registra ya los trabajos que terminaron (sin esperar al bucle del minuto).
fn al_dia(e: &Estado) {
    for r in recetas(e) {
        if let Some(est) = estado_trabajo(r.id) {
            registrar_fin(e, &r, &est);
        }
    }
}

/// GET /api/respaldos
pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    al_dia(&e);
    let rs: Vec<Value> = recetas(&e).iter().map(|r| vista(&e, r)).collect();
    let carpetas: Vec<Value> = {
        let c = e.0.datos.c();
        c.prepare("SELECT id,nombre,ruta FROM carpetas ORDER BY nombre")
            .and_then(|mut q| q.query_map([], |r| Ok(json!({ "id": r.get::<_, i64>(0)?, "nombre": r.get::<_, String>(1)?, "ruta": r.get::<_, String>(2)? }))).map(|f| f.filter_map(Result::ok).collect()))
            .unwrap_or_default()
    };
    let base = format!("{}/", crate::ayudante::BASE_MONTAJES);
    let mut discos: Vec<String> = std::fs::read_to_string("/proc/mounts")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1).map(|x| x.replace("\\040", " ")))
        .filter(|x| x.starts_with(&base) && !x[base.len()..].contains('/'))
        .map(|x| x[base.len()..].to_string())
        .collect();
    discos.sort();
    discos.dedup();
    let volumenes: Vec<String> = match tokio::process::Command::new("docker").args(["volume", "ls", "--format", "{{.Name}}"]).output().await {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).lines().map(String::from).filter(|n| nombre_volumen_valido(n)).collect(),
        _ => vec![],
    };
    let equipos: Vec<Value> = crate::equipos::todos(&e).into_iter().filter(|x| !x.2).map(|x| json!({ "id": x.0, "nombre": x.1 })).collect();
    Ok(Json(json!({
        "recetas": rs,
        "posibles": { "carpetas": carpetas, "discos": discos, "volumenes": volumenes, "equipos": equipos, "forgejo": e.0.config.datos.join("forgejo").is_dir(),
            "nubes": crate::nubes::nubes(&e).iter().map(|n| json!({ "id": n.id, "nombre": n.nombre, "tipo": crate::nubes::nombre_tipo(&n.tipo) })).collect::<Vec<_>>() },
        "restic": std::path::Path::new("/usr/bin/restic").exists(),
    })))
}

/// POST /api/respaldos
pub async fn crear(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Pedido>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let (nombre, origenes, destino, retencion) = validar(&e, &p).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    if destino["tipo"] == "s3" && p.s3.is_none() {
        return Err(error(StatusCode::BAD_REQUEST, "Faltan las credenciales de la nube (clave de acceso y secreta)"));
    }
    let clave = match p.clave.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
        Some(c) if c.len() < 8 || c.len() > 200 || c.chars().any(char::is_control) => return Err(error(StatusCode::BAD_REQUEST, "Esa clave no es válida")),
        Some(c) => c.to_string(),
        None => {
            use rand::RngCore;
            let mut b = [0u8; 24];
            rand::thread_rng().fill_bytes(&mut b);
            hex::encode(b)
        }
    };
    let id = {
        let c = e.0.datos.c();
        c.execute(
            "INSERT INTO respaldos_recetas (nombre,origenes,destino,cada_horas,hora,retencion,prueba_dias,activa,creada,etiqueta) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![nombre, json!(origenes).to_string(), destino.to_string(), p.cada_horas, p.hora, retencion.to_string(), p.prueba_dias, p.activa, crate::datos::ahora(), etiqueta_nueva()],
        )
        .map_err(|_| error(StatusCode::CONFLICT, &format!("Ya hay una receta llamada «{nombre}»")))?;
        c.last_insert_rowid()
    };
    let datos = e.0.config.datos.clone();
    let guardado = escribir_secreto(&archivo_clave(&datos, id), &clave).and_then(|_| match &p.s3 {
        Some(s) if destino["tipo"] == "s3" => guardar_nube(&datos, id, s),
        _ => Ok(()),
    });
    if let Err(m) = guardado {
        let _ = e.0.datos.c().execute("DELETE FROM respaldos_recetas WHERE id=?1", [id]);
        let _ = std::fs::remove_file(archivo_clave(&datos, id));
        return Err(error(StatusCode::BAD_REQUEST, &m));
    }
    crate::bitacora::anotar(&e, "respaldo", &format!("{} creó la receta de respaldo «{nombre}»", yo.usuario), json!({ "respaldo": id }));
    let r = receta(&e, id).ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer la receta"))?;
    Ok((StatusCode::CREATED, Json(vista(&e, &r))))
}

/// PUT /api/respaldos/{id} (la clave no se cambia: es la del repositorio).
pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Pedido>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let antes = receta(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa receta no existe"))?;
    let (nombre, origenes, destino, retencion) = validar(&e, &p).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    if destino != antes.destino && antes.ultimo_ok.is_some() {
        return Err(error(StatusCode::CONFLICT, "No se puede cambiar el destino de una receta que ya tiene copias: crea otra receta"));
    }
    let datos = e.0.config.datos.clone();
    if destino["tipo"] == "s3" {
        match &p.s3 {
            Some(s) => guardar_nube(&datos, id, s).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?,
            None if !archivo_nube(&datos, id).exists() => return Err(error(StatusCode::BAD_REQUEST, "Faltan las credenciales de la nube")),
            None => {}
        }
    } else {
        let _ = std::fs::remove_file(archivo_nube(&datos, id));
    }
    e.0.datos
        .c()
        .execute(
            "UPDATE respaldos_recetas SET nombre=?2,origenes=?3,destino=?4,cada_horas=?5,hora=?6,retencion=?7,prueba_dias=?8,activa=?9 WHERE id=?1",
            params![id, nombre, json!(origenes).to_string(), destino.to_string(), p.cada_horas, p.hora, retencion.to_string(), p.prueba_dias, p.activa],
        )
        .map_err(|_| error(StatusCode::CONFLICT, &format!("Ya hay una receta llamada «{nombre}»")))?;
    let r = receta(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa receta no existe"))?;
    Ok(Json(vista(&e, &r)))
}

#[derive(Deserialize)]
pub struct ConContrasena {
    mi_contrasena: String,
}

/// DELETE /api/respaldos/{id} {mi_contrasena}: quita la receta y su clave de este servidor. **Las copias ya hechas no se borran**
/// (siguen en el destino: con la clave se pueden abrir desde otro Crewdeck o con restic).
pub async fn quitar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<ConContrasena>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let r = receta(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa receta no existe"))?;
    if unidad_activa(id) {
        return Err(error(StatusCode::CONFLICT, "Hay un trabajo en marcha: cancélalo o espera a que termine"));
    }
    let _ = e.0.datos.c().execute("DELETE FROM respaldos_recetas WHERE id=?1", [id]);
    let datos = e.0.config.datos.clone();
    let _ = std::fs::remove_file(archivo_clave(&datos, id));
    let _ = std::fs::remove_file(archivo_nube(&datos, id));
    let _ = std::fs::remove_dir_all(dir_trabajo(&e, id));
    let _ = crate::ayudante::pedir("respaldo_olvidar", json!({ "receta": id }), Duration::from_secs(20)).await;
    crate::monitoreo::cerrar_por_prefijo(&e, 0, &format!("respaldo:{id}:"));
    crate::bitacora::anotar(&e, "respaldo", &format!("{} quitó la receta «{}» (las copias siguen en {})", yo.usuario, r.nombre, describir_destino(&e, &r.destino)), Value::Null);
    Ok(Json(json!({ "ok": true, "copias_conservadas_en": describir_destino(&e, &r.destino) })))
}

/// POST /api/respaldos/{id}/clave {mi_contrasena} → {clave}. Sin ella no se puede restaurar desde otro equipo: guárdala aparte.
pub async fn ver_clave(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<ConContrasena>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let r = receta(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa receta no existe"))?;
    let clave = std::fs::read_to_string(archivo_clave(&e.0.config.datos, id)).map_err(|_| error(StatusCode::NOT_FOUND, "No encuentro la clave de esa receta"))?;
    crate::bitacora::anotar(&e, "respaldo", &format!("{} consultó la clave del respaldo «{}»", yo.usuario, r.nombre), json!({ "respaldo": id }));
    Ok(Json(json!({ "clave": clave.trim() })))
}

/// GET /api/respaldos/{id}/copias → copias que hay en el destino (según el último trabajo).
pub async fn ver_copias(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    receta(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa receta no existe"))?;
    let mut v = copias(id);
    v.reverse();
    Ok(Json(json!({ "copias": v })))
}

#[derive(Deserialize)]
pub struct FiltroHistorial {
    receta: Option<i64>,
}

/// GET /api/respaldos/historial?receta=
pub async fn historial(State(e): State<Estado>, h: HeaderMap, Query(f): Query<FiltroHistorial>) -> R<Json<Value>> {
    admin(&e, &h)?;
    al_dia(&e);
    let c = e.0.datos.c();
    let v: Vec<Value> = c
        .prepare("SELECT id,receta,receta_nombre,accion,empezo,termino,ok,error,resumen,por FROM respaldos_historial WHERE (?1 IS NULL OR receta=?1) ORDER BY id DESC LIMIT 300")
        .and_then(|mut q| {
            q.query_map([f.receta], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "receta": r.get::<_, i64>(1)?, "receta_nombre": r.get::<_, String>(2)?, "accion": r.get::<_, String>(3)?,
                    "empezo": r.get::<_, i64>(4)?, "termino": r.get::<_, Option<i64>>(5)?, "ok": r.get::<_, bool>(6)?, "error": r.get::<_, Option<String>>(7)?,
                    "resumen": r.get::<_, Option<String>>(8)?.and_then(|x| serde_json::from_str::<Value>(&x).ok()), "por": r.get::<_, String>(9)?,
                }))
            })
            .map(|f| f.filter_map(Result::ok).collect())
        })
        .unwrap_or_default();
    drop(c);
    // Sin filtro de receta, también los respaldos que hacen las computadoras (DISENO §5.28), por fecha.
    let mut v = v;
    if f.receta.is_none() {
        v.extend(crate::computadoras::historial(&e, 300));
        v.sort_by_key(|x| std::cmp::Reverse(x["empezo"].as_i64().unwrap_or(0)));
        v.truncate(300);
    }
    Ok(Json(json!({ "historial": v })))
}

/// POST /api/respaldos/{id}/ahora
pub async fn ahora(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    lanzar(&e, id, "respaldar", json!({}), &yo.usuario).await.map_err(|(c, m)| error(c, &m))?;
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/respaldos/{id}/probar: prueba de restauración (comprueba una parte de los datos y restaura un archivo al azar).
pub async fn probar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    lanzar(&e, id, "probar", json!({}), &yo.usuario).await.map_err(|(c, m)| error(c, &m))?;
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/respaldos/{id}/cancelar
pub async fn cancelar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    receta(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa receta no existe"))?;
    crate::ayudante::pedir("respaldo_cancelar", json!({ "receta": id }), Duration::from_secs(30)).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    crate::bitacora::anotar(&e, "respaldo", &format!("{} canceló el trabajo de respaldo {id}", yo.usuario), json!({ "respaldo": id }));
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct PedidoRestaurar {
    /// Id de la copia (de /copias) o «latest».
    copia: String,
    /// Opcional: solo esta ruta de dentro de la copia (p. ej. /mnt/crewdeck/fotos/2025).
    #[serde(default)]
    ruta: String,
    mi_contrasena: String,
}

/// POST /api/respaldos/{id}/restaurar → {destino}. Nunca sobrescribe: restaura en una carpeta nueva junto al destino del respaldo
/// (disco) o en /srv/crewdeck-restaurado/ (equipo o nube), con la fecha en el nombre.
pub async fn restaurar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<PedidoRestaurar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let r = receta(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa receta no existe"))?;
    if !copia_valida(&p.copia) {
        return Err(error(StatusCode::BAD_REQUEST, "Copia no válida"));
    }
    let ruta = p.ruta.trim().trim_end_matches('/').to_string();
    if !ruta.is_empty() && (!ruta.starts_with('/') || ruta.split('/').any(|x| x == "..") || ruta.chars().any(char::is_control) || ruta.len() > 1000) {
        return Err(error(StatusCode::BAD_REQUEST, "Ruta no válida"));
    }
    let fecha: String = e.0.datos.c().query_row("SELECT strftime('%Y-%m-%d_%H%M','now','localtime')", [], |x| x.get(0)).unwrap_or_else(|_| crate::datos::ahora().to_string());
    let limpio: String = r.nombre.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let base = match r.destino["tipo"].as_str() {
        Some("disco") => Ruta::new(r.destino["ruta"].as_str().unwrap_or("/srv")).parent().map(|x| x.to_path_buf()).unwrap_or_else(|| PathBuf::from("/srv")),
        _ => PathBuf::from("/srv/crewdeck-restaurado"),
    };
    let destino = base.join(format!("restaurado-{limpio}-{fecha}"));
    lanzar(&e, id, "restaurar", json!({ "copia": p.copia, "ruta": ruta, "destino": destino }), &yo.usuario).await.map_err(|(c, m)| error(c, &m))?;
    Ok(Json(json!({ "destino": destino })))
}

fn copia_valida(c: &str) -> bool {
    c == "latest" || ((8..=64).contains(&c.len()) && c.chars().all(|x| x.is_ascii_hexdigit()))
}

/// Prepara el pedido y se lo pasa al ayudante, que lo valida y lo lanza.
async fn lanzar(e: &Estado, id: i64, accion: &str, extra: Value, por: &str) -> Result<(), (StatusCode, String)> {
    let r = receta(e, id).ok_or((StatusCode::NOT_FOUND, "Esa receta no existe".to_string()))?;
    if unidad_activa(id) {
        return Err((StatusCode::CONFLICT, "Ya hay un trabajo de esta receta en marcha".into()));
    }
    // El trabajo anterior pudo terminar hace menos de un minuto: que quede registrado antes de pisar su estado.
    if let Some(est) = estado_trabajo(id) {
        registrar_fin(e, &r, &est);
    }
    let r = receta(e, id).ok_or((StatusCode::NOT_FOUND, "Esa receta no existe".to_string()))?;
    let datos = e.0.config.datos.clone();
    let dt = dir_trabajo(e, id);
    let _ = std::fs::create_dir_all(&dt);
    // Orígenes a rutas absolutas.
    let mut origenes: Vec<String> = vec![];
    for o in &r.origenes {
        match o["tipo"].as_str().unwrap_or("") {
            "carpeta" => {
                let ruta: Option<String> = e.0.datos.c().query_row("SELECT ruta FROM carpetas WHERE id=?1", [o["valor"].as_i64().unwrap_or(0)], |x| x.get(0)).optional().ok().flatten();
                match ruta {
                    Some(x) => origenes.push(x),
                    None => return Err((StatusCode::CONFLICT, "Una de las carpetas de la receta ya no existe: edita la receta".into())),
                }
            }
            "disco" => origenes.push(format!("{}/{}", crate::ayudante::BASE_MONTAJES, o["valor"].as_str().unwrap_or(""))),
            "volumen" => origenes.push(format!("/var/lib/docker/volumes/{}/_data", o["valor"].as_str().unwrap_or(""))),
            "forgejo" => origenes.push(datos.join("forgejo").to_string_lossy().into_owned()),
            _ => {
                if accion == "respaldar" {
                    let d = dt.join("crewdeck");
                    let _ = std::fs::remove_dir_all(&d);
                    let o = crate::respaldo::Opciones { para_git: false, con_secretos: false, chats: true, adjuntos: true };
                    crate::respaldo::preparar(e, &d, &o).await.map_err(|m| (StatusCode::INTERNAL_SERVER_ERROR, format!("No se pudieron preparar los datos de Crewdeck: {m}")))?;
                }
                origenes.push(dt.join("crewdeck").to_string_lossy().into_owned());
            }
        }
    }
    let mut destino = r.destino.clone();
    if destino["tipo"] == "equipo" {
        let (host, puerto, usuario): (String, i64, String) = e
            .0
            .datos
            .c()
            .query_row("SELECT host,puerto,usuario FROM equipos WHERE id=?1", [destino["equipo"].as_i64().unwrap_or(0)], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?)))
            .map_err(|_| (StatusCode::CONFLICT, "El equipo de destino ya no existe: edita la receta".to_string()))?;
        destino["host"] = json!(host);
        destino["puerto"] = json!(puerto);
        destino["usuario"] = json!(usuario);
    }
    let trabajo = format!("{}-{}", crate::datos::ahora(), accion);
    let etiqueta: String = e.0.datos.c().query_row("SELECT etiqueta FROM respaldos_recetas WHERE id=?1", [id], |x| x.get(0)).unwrap_or_default();
    let pedido = json!({
        "trabajo": trabajo, "accion": accion, "nombre": r.nombre, "origenes": origenes, "destino": destino,
        "retencion": r.retencion, "datos": datos, "extra": extra, "etiqueta": etiqueta,
    });
    std::fs::write(dt.join("pedido.json"), pedido.to_string()).map_err(|x| (StatusCode::INTERNAL_SERVER_ERROR, x.to_string()))?;
    crate::ayudante::pedir("respaldo_lanzar", json!({ "receta": id }), Duration::from_secs(30)).await.map_err(|m| (StatusCode::BAD_REQUEST, m))?;
    let ahora = crate::datos::ahora();
    if accion == "respaldar" {
        let _ = e.0.datos.c().execute("UPDATE respaldos_recetas SET ultimo_intento=?2 WHERE id=?1", params![id, ahora]);
    }
    let _ = e.0.datos.c().execute(
        "INSERT INTO respaldos_historial (receta,receta_nombre,accion,empezo,por,resumen) VALUES (?1,?2,?3,?4,?5,?6)",
        params![id, r.nombre, accion, ahora, por, json!({ "trabajo": trabajo }).to_string()],
    );
    Ok(())
}

/// Respaldo previo a un despliegue de producción (X5): lo lanza y espera a que termine.
pub(crate) async fn respaldar_y_esperar(e: &Estado, id: i64, por: &str, max: Duration) -> Result<(), String> {
    let desde = crate::datos::ahora();
    lanzar(e, id, "respaldar", json!({}), por).await.map_err(|(_, m)| m)?;
    let fin = std::time::Instant::now() + max;
    while std::time::Instant::now() < fin {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let Some(est) = estado_trabajo(id) else { continue };
        if est["accion"] == "respaldar" && est["termino"].as_i64().is_some_and(|t| t >= desde) {
            if let Some(r) = receta(e, id) {
                registrar_fin(e, &r, &est);
            }
            return if est["ok"].as_bool().unwrap_or(false) { Ok(()) } else { Err(est["error"].as_str().unwrap_or("el respaldo falló").to_string()) };
        }
    }
    Err("el respaldo tardó demasiado".into())
}

/// Cuando un trabajo termina: historial, aviso (si falló) y bitácora. Una sola vez por trabajo.
fn registrar_fin(e: &Estado, r: &Receta, est: &Value) {
    let trabajo = est["trabajo"].as_str().unwrap_or("");
    if trabajo.is_empty() || est["termino"].is_null() {
        return;
    }
    // Se lee de nuevo: la receta pudo quitarse o registrarse mientras tanto (no reabrir avisos de recetas que ya no están).
    let cambiadas = e.0.datos.c().execute("UPDATE respaldos_recetas SET registrado=?2 WHERE id=?1 AND registrado<>?2", params![r.id, trabajo]).unwrap_or(0);
    if cambiadas == 0 {
        return;
    }
    let ok = est["ok"].as_bool().unwrap_or(false);
    let accion = est["accion"].as_str().unwrap_or("?");
    let err = est["error"].as_str().map(String::from);
    let mut resumen = est["resumen"].clone();
    if resumen.is_null() {
        resumen = json!({});
    }
    resumen["trabajo"] = json!(trabajo);
    let _ = e.0.datos.c().execute(
        "UPDATE respaldos_historial SET termino=?2, ok=?3, error=?4, resumen=?5 WHERE id=(SELECT id FROM respaldos_historial WHERE receta=?1 AND resumen LIKE ?6 ORDER BY id DESC LIMIT 1)",
        params![r.id, est["termino"].as_i64(), ok, err, resumen.to_string(), format!("%\"trabajo\":\"{trabajo}\"%")],
    );
    let equipo = crate::sistema::nombre_equipo();
    match (accion, ok) {
        ("respaldar", true) => {
            let _ = e.0.datos.c().execute("UPDATE respaldos_recetas SET ultimo_ok=?2 WHERE id=?1", params![r.id, est["termino"].as_i64()]);
            let nuevo = resumen["datos_nuevos"].as_u64().unwrap_or(0);
            crate::bitacora::anotar(e, "respaldo", &format!("Respaldo «{}» hecho: {} nuevos ({} archivos revisados)", r.nombre, bytes(nuevo), resumen["archivos"].as_u64().unwrap_or(0)), json!({ "respaldo": r.id }));
            crate::monitoreo::aviso_externo(e, 0, &equipo, &format!("respaldo:{}:fallo", r.id), false, "", &format!("el respaldo «{}» vuelve a funcionar", r.nombre));
            crate::monitoreo::aviso_externo(e, 0, &equipo, &format!("respaldo:{}:viejo", r.id), false, "", &format!("el respaldo «{}» ya está al día", r.nombre));
        }
        ("probar", true) => {
            let _ = e.0.datos.c().execute("UPDATE respaldos_recetas SET ultima_prueba=?2 WHERE id=?1", params![r.id, est["termino"].as_i64()]);
            crate::bitacora::anotar(e, "respaldo", &format!("Prueba de restauración de «{}» bien: {}", r.nombre, resumen["detalle"].as_str().unwrap_or("")), json!({ "respaldo": r.id }));
            crate::monitoreo::aviso_externo(e, 0, &equipo, &format!("respaldo:{}:prueba", r.id), false, "", &format!("la prueba de restauración de «{}» ya sale bien", r.nombre));
        }
        ("restaurar", true) => {
            crate::bitacora::anotar(e, "respaldo", &format!("Restauración de «{}» hecha en {}", r.nombre, resumen["destino"].as_str().unwrap_or("?")), json!({ "respaldo": r.id }));
        }
        (_, false) => {
            let m = err.unwrap_or_else(|| "falló sin explicar por qué".into());
            let (tipo, que) = match accion {
                "probar" => (format!("respaldo:{}:prueba", r.id), "La prueba de restauración"),
                "restaurar" => (String::new(), "La restauración"),
                _ => (format!("respaldo:{}:fallo", r.id), "El respaldo"),
            };
            crate::bitacora::anotar(e, "respaldo", &format!("{que} de «{}» falló: {m}", r.nombre), json!({ "respaldo": r.id }));
            if !tipo.is_empty() {
                crate::monitoreo::aviso_externo(e, 0, &equipo, &tipo, true, &format!("{que} de «{}» falló: {m}", r.nombre), "");
            }
        }
        _ => {}
    }
}

fn bytes(n: u64) -> String {
    let u = ["B", "KB", "MB", "GB", "TB"];
    let mut x = n as f64;
    let mut i = 0;
    while x >= 1024.0 && i < u.len() - 1 {
        x /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{x:.1} {}", u[i])
    }
}

/// ¿Toca respaldar? `hora_local` y `hoy` (AAAA-MM-DD) y `dia_ultimo` (fecha local del último intento) los da SQLite.
fn toca(r: &Receta, ahora: i64, hora_local: i64, hoy: &str, dia_ultimo: Option<&str>) -> bool {
    if !r.activa {
        return false;
    }
    let Some(u) = r.ultimo_intento else {
        // Nunca se hizo: la primera, a su hora (o ya, si es de cada pocas horas).
        return r.cada_horas < 24 || hora_local == r.hora;
    };
    match r.cada_horas {
        24 => hora_local == r.hora && dia_ultimo != Some(hoy),
        168 => hora_local == r.hora && ahora - u > 6 * 86400,
        c => ahora - u >= c * 3600 - 60,
    }
}

/// Cada minuto: registra lo que terminó, lanza lo que toca (respaldos y pruebas) y avisa si un respaldo se quedó viejo.
pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let ahora = crate::datos::ahora();
            let (hora_local, hoy): (i64, String) = e
                .0
                .datos
                .c()
                .query_row("SELECT CAST(strftime('%H','now','localtime') AS INTEGER), date('now','localtime')", [], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap_or((-1, String::new()));
            for r in recetas(&e) {
                let est = estado_trabajo(r.id);
                if let Some(est) = &est {
                    registrar_fin(&e, &r, est);
                }
                if unidad_activa(r.id) {
                    continue;
                }
                let Some(r) = receta(&e, r.id) else { continue };
                let dia_ultimo: Option<String> = r.ultimo_intento.and_then(|u| e.0.datos.c().query_row("SELECT date(?1,'unixepoch','localtime')", [u], |x| x.get(0)).ok());
                if toca(&r, ahora, hora_local, &hoy, dia_ultimo.as_deref()) {
                    if let Err((_, m)) = lanzar(&e, r.id, "respaldar", json!({}), "horario").await {
                        crate::bitacora::anotar(&e, "respaldo", &format!("No se pudo empezar el respaldo «{}»: {m}", r.nombre), json!({ "respaldo": r.id }));
                        crate::monitoreo::aviso_externo(&e, 0, &crate::sistema::nombre_equipo(), &format!("respaldo:{}:fallo", r.id), true, &format!("El respaldo «{}» no pudo empezar: {m}", r.nombre), "");
                        let _ = e.0.datos.c().execute("UPDATE respaldos_recetas SET ultimo_intento=?2 WHERE id=?1", params![r.id, ahora]);
                    }
                    continue;
                }
                // Prueba de restauración: tras un respaldo bueno, cada `prueba_dias` (la primera, a la semana de tener copias).
                if r.activa && r.prueba_dias > 0 {
                    if let Some(ok) = r.ultimo_ok {
                        let desde = r.ultima_prueba.unwrap_or(ok.min(r.creada + 7 * 86400 - r.prueba_dias * 86400));
                        if ahora - desde >= r.prueba_dias * 86400 && hora_local == (r.hora + 2) % 24 {
                            let _ = lanzar(&e, r.id, "probar", json!({}), "horario").await;
                            continue;
                        }
                    }
                }
                // Viejo: sin respaldo bueno en el doble de su intervalo (mínimo un día y medio).
                if r.activa {
                    let limite = (r.cada_horas * 3600 * 2).max(36 * 3600);
                    let referencia = r.ultimo_ok.unwrap_or(r.creada);
                    crate::monitoreo::aviso_externo(
                        &e,
                        0,
                        &crate::sistema::nombre_equipo(),
                        &format!("respaldo:{}:viejo", r.id),
                        ahora - referencia > limite,
                        &format!("El respaldo «{}» no se hace desde hace más de {} horas", r.nombre, limite / 3600),
                        &format!("el respaldo «{}» ya está al día", r.nombre),
                    );
                }
            }
        }
    });
}

// =====================================================================
// Ayudante (root): valida el pedido del núcleo y lanza el trabajo
// =====================================================================

/// Ruta resuelta (sin enlaces): fuera de las rutas del sistema (como las carpetas de Crewdeck), o dentro de una de las
/// `excepciones` (volúmenes de Docker, datos preparados de Crewdeck), que están en zonas del sistema.
fn ruta_permitida(p: &Ruta, excepciones: &[&str]) -> Result<PathBuf, String> {
    let c = std::fs::canonicalize(p).map_err(|_| format!("{} no existe", p.display()))?;
    let s = format!("{}/", c.display());
    let excepcion = excepciones.iter().any(|r| {
        // Volúmenes: solo `<volumen>/_data` y lo de dentro; el resto de excepciones, la carpeta misma y lo de dentro.
        s.starts_with(r) && (*r != VOLUMENES || s[r.len()..].split('/').nth(1) == Some("_data"))
    });
    if !excepcion {
        if c == Ruta::new("/") || c == Ruta::new("/home") || c == Ruta::new("/mnt") || c == Ruta::new("/media") {
            return Err(format!("{} es demasiado general: elige una carpeta dentro", c.display()));
        }
        for x in crate::api::RUTAS_PROHIBIDAS {
            let x = Ruta::new(x);
            if c.starts_with(x) || x.starts_with(&c) {
                return Err(format!("{} es del sistema: no se usa en respaldos", c.display()));
            }
        }
    }
    if c.components().any(|x| matches!(x.as_os_str().to_str(), Some(".ssh") | Some(".gnupg"))) {
        return Err(format!("{} es una carpeta de llaves: no se respalda", c.display()));
    }
    Ok(c)
}

fn solapa(a: &Ruta, b: &Ruta) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub fn atender_root(accion: &str, a: &Value, gid: u32) -> Result<Value, String> {
    let id = a["receta"].as_i64().filter(|x| *x > 0).ok_or("Receta no válida")?;
    let unidad = format!("crewdeck-respaldo-{id}");
    let dir = PathBuf::from(DIR_ROOT).join(id.to_string());
    match accion {
        "respaldo_cancelar" => {
            let _ = Command::new("systemctl").args(["stop", &unidad]).status();
            Ok(json!({ "ok": true }))
        }
        "respaldo_olvidar" => {
            let _ = Command::new("systemctl").args(["stop", &unidad]).status();
            let _ = std::fs::remove_dir_all(&dir);
            Ok(json!({ "ok": true }))
        }
        "respaldo_lanzar" => {
            if Command::new("systemctl").args(["is-active", "--quiet", &unidad]).status().is_ok_and(|s| s.success()) {
                return Err("Ya hay un trabajo de esta receta en marcha".into());
            }
            if !Ruta::new("/usr/bin/restic").exists() {
                return Err("Falta restic en este servidor (sudo apt install restic)".into());
            }
            let datos = PathBuf::from(std::env::var("CREWDECK_DATOS").unwrap_or_else(|_| "/var/lib/crewdeck".into()));
            let pedido_ruta = datos.join("respaldos-trabajo").join(id.to_string()).join("pedido.json");
            let meta = std::fs::symlink_metadata(&pedido_ruta).map_err(|_| "No encuentro el pedido".to_string())?;
            if !meta.is_file() || meta.len() > 64 * 1024 {
                return Err("Pedido no válido".into());
            }
            let p: Value = serde_json::from_str(&std::fs::read_to_string(&pedido_ruta).map_err(|e| e.to_string())?).map_err(|_| "Pedido no válido".to_string())?;
            let t = validar_trabajo(&p, &datos, id)?;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(DIR_ROOT, std::fs::Permissions::from_mode(0o755));
                let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750));
                let _ = std::os::unix::fs::chown(&dir, Some(0), Some(gid));
            }
            let mut t = t;
            t["gid"] = json!(gid);
            // Nube por rclone: una copia de solo su sección, hecha ahora (root, 600).
            if let Some(n) = t["rclone_nube"].as_i64() {
                let s = crate::nubes::seccion_texto(&datos, n).ok_or("Esa nube ya no está conectada")?;
                let c = dir.join("rclone.conf");
                escribir_secreto(&c, &s)?;
                t["rclone_conf"] = json!(c);
            }
            escribir_secreto(&dir.join("trabajo.json"), &t.to_string())?;
            {
                // escribir_secreto deja la carpeta en 700: el núcleo (grupo crewdeck) tiene que poder leer estado.json y copias.json.
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750));
            }
            escribir_estado(&dir, gid, &json!({ "trabajo": t["trabajo"], "accion": t["accion"], "fase": "empezando", "empezo": crate::datos::ahora() }));
            let yo = crate::ejecutable().map_err(|e| e.to_string())?;
            // Modo blindado: esta unidad la lanza Crewdeck y puede leer la clave del respaldo en secretos/.
            crate::guardia::registrar_unidad(&unidad);
            let o = Command::new("systemd-run")
                .args([&format!("--unit={unidad}"), "--collect", "--quiet", "--description=Crewdeck: trabajo de respaldo", "-p", "LimitCORE=0"])
                .args(["-p", "Nice=10", "-p", "IOSchedulingClass=idle", "-p", "PrivateTmp=yes", "-p", "NoNewPrivileges=yes", "-p", "ProtectKernelTunables=yes", "-p", "ProtectControlGroups=yes"])
                // La copia de las claves de la nube se borra siempre: al terminar, al cancelar o si se corta.
                .args(["-p", &format!("ExecStopPost=/usr/bin/rm -f {}", dir.join("rclone.conf").display())])
                // Y el archivo de credenciales de S3 que se crea para restic (nunca van por el entorno).
                .args(t["nube"].as_str().map(|n| vec!["-p".to_string(), format!("ExecStopPost=/usr/bin/rm -f {n}.aws")]).unwrap_or_default())
                .arg(yo)
                .args(["respaldo-trabajo", &id.to_string()])
                .output()
                .map_err(|e| e.to_string())?;
            if !o.status.success() {
                return Err(format!("No se pudo lanzar el trabajo: {}", String::from_utf8_lossy(&o.stderr).trim()));
            }
            Ok(json!({ "ok": true }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

use std::process::Command;

/// Valida el pedido del núcleo sin fiarse de él. Devuelve el trabajo que se ejecutará.
fn validar_trabajo(p: &Value, datos: &Ruta, id: i64) -> Result<Value, String> {
    let accion = p["accion"].as_str().unwrap_or("");
    if !["respaldar", "probar", "restaurar"].contains(&accion) {
        return Err("Acción no válida".into());
    }
    let trabajo = p["trabajo"].as_str().unwrap_or("");
    if trabajo.is_empty() || trabajo.len() > 40 || !trabajo.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("Trabajo no válido".into());
    }
    let preparado = format!("{}/", datos.join("respaldos-trabajo").join(id.to_string()).join("crewdeck").display());
    let datos_real = std::fs::canonicalize(datos).unwrap_or_else(|_| datos.to_path_buf());
    let forgejo = std::fs::canonicalize(datos.join("forgejo")).ok();
    let forgejo_txt = forgejo.as_ref().map(|f| format!("{}/", f.display())).unwrap_or_default();
    let mut raices: Vec<&str> = vec![VOLUMENES, &preparado];
    if forgejo.is_some() {
        raices.push(&forgejo_txt);
    }
    let mut origenes = vec![];
    let mut pausar = false;
    for o in p["origenes"].as_array().ok_or("Sin orígenes")?.iter().take(MAX_ORIGENES) {
        let s = o.as_str().ok_or("Origen no válido")?;
        if accion == "respaldar" {
            let c = ruta_permitida(Ruta::new(s), &raices)?;
            if !c.is_dir() {
                return Err(format!("{} no es una carpeta", c.display()));
            }
            // Dentro de los datos de Crewdeck solo se acepta la carpeta de Forgejo entera (no otra cosa de ahí).
            if c.starts_with(&datos_real) && !c.starts_with(datos_real.join("respaldos-trabajo")) {
                if forgejo.as_deref() != Some(c.as_path()) {
                    return Err(format!("{} es de los datos de Crewdeck: no se respalda así", c.display()));
                }
                pausar = true;
            }
            origenes.push(c.to_string_lossy().into_owned());
        }
    }
    if accion == "respaldar" && origenes.is_empty() {
        return Err("Sin orígenes".into());
    }
    let d = &p["destino"];
    let (repo, sftp, nube) = match d["tipo"].as_str().unwrap_or("") {
        "disco" => {
            let r = d["ruta"].as_str().unwrap_or("");
            if !ruta_remota_valida(r) {
                return Err("Destino no válido".into());
            }
            // Lo que no exista se crea, pero la carpeta existente más cercana debe estar permitida.
            let mut existente = Ruta::new(r).to_path_buf();
            let mut falta: Vec<std::ffi::OsString> = vec![];
            while !existente.exists() {
                falta.push(existente.file_name().ok_or("Destino no válido")?.to_os_string());
                existente = existente.parent().ok_or("Destino no válido")?.to_path_buf();
            }
            let mut final_ = ruta_permitida(&existente, &[])?;
            for x in falta.iter().rev() {
                final_.push(x);
            }
            if origenes.iter().any(|o| solapa(Ruta::new(o), &final_)) || solapa(&final_, datos) {
                return Err("El destino no puede estar dentro de lo que se respalda (ni al revés)".into());
            }
            (final_.to_string_lossy().into_owned(), None, false)
        }
        "equipo" => {
            let host = d["host"].as_str().unwrap_or("");
            let usuario = d["usuario"].as_str().unwrap_or("");
            let puerto = d["puerto"].as_i64().filter(|x| (1..=65535).contains(x)).ok_or("Puerto no válido")?;
            let r = d["ruta"].as_str().unwrap_or("");
            if !crate::equipos::host_valido(host) || !crate::equipos::usuario_valido(usuario) || !ruta_remota_valida(r) {
                return Err("Destino no válido".into());
            }
            let ssh = datos.join("secretos").join("ssh");
            let cmd = format!(
                "ssh -i {} -o UserKnownHostsFile={} -o StrictHostKeyChecking=yes -o BatchMode=yes -o ConnectTimeout=15 -p {puerto} {usuario}@{host} -s sftp",
                ssh.join("id_ed25519").display(),
                ssh.join("known_hosts").display()
            );
            (format!("sftp:{usuario}@{host}:{r}"), Some(cmd), false)
        }
        "s3" => {
            let ep = d["endpoint"].as_str().unwrap_or("");
            let b = d["bucket"].as_str().unwrap_or("");
            let pf = d["prefijo"].as_str().unwrap_or("");
            if !endpoint_valido(ep) || !bucket_valido(b) || !prefijo_valido(pf) {
                return Err("Destino no válido".into());
            }
            (format!("s3:{ep}/{b}{}", if pf.is_empty() { String::new() } else { format!("/{pf}") }), None, true)
        }
        "nube" => {
            let n = d["nube"].as_i64().filter(|x| *x > 0 && *x < 1_000_000).ok_or("Destino no válido")?;
            let base = d["base"].as_str().unwrap_or("").trim_matches('/');
            let r = d["ruta"].as_str().unwrap_or("").trim_matches('/');
            if !crate::nubes::base_valida(base) || r.is_empty() || !crate::nubes::base_valida(r) {
                return Err("Destino no válido".into());
            }
            let camino = if base.is_empty() { r.to_string() } else { format!("{base}/{r}") };
            (format!("rclone:n{n}:{camino}"), None, false)
        }
        _ => return Err("Destino no válido".into()),
    };
    let ret = &p["retencion"];
    let n = |k: &str| ret[k].as_i64().filter(|x| (0..=1000).contains(x)).unwrap_or(0);
    let mut t = json!({
        "trabajo": trabajo, "accion": accion, "receta": id, "etiqueta": etiqueta_valida(p, id), "origenes": origenes, "repo": repo, "sftp": sftp,
        "clave": archivo_clave(datos, id), "nube": if nube { Some(archivo_nube(datos, id)) } else { None },
        "rclone_nube": if d["tipo"] == "nube" { d["nube"].as_i64() } else { None },
        "retencion": { "diarios": n("diarios"), "semanales": n("semanales"), "mensuales": n("mensuales") },
        "pausar": if pausar { Some(crate::forgejo::CONTENEDOR) } else { None },
    });
    if accion == "restaurar" {
        let x = &p["extra"];
        let copia = x["copia"].as_str().unwrap_or("");
        if !copia_valida(copia) {
            return Err("Copia no válida".into());
        }
        let ruta = x["ruta"].as_str().unwrap_or("");
        if !ruta.is_empty() && (!ruta.starts_with('/') || ruta.split('/').any(|y| y == "..") || ruta.chars().any(char::is_control)) {
            return Err("Ruta no válida".into());
        }
        let dest = Ruta::new(x["destino"].as_str().unwrap_or(""));
        if dest.exists() {
            return Err("La carpeta de destino ya existe: no se sobrescribe nada".into());
        }
        let nombre = dest.file_name().and_then(|n| n.to_str()).ok_or("Destino no válido")?;
        if !nombre.starts_with("restaurado-") || !nombre.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) {
            return Err("Destino no válido".into());
        }
        let madre = dest.parent().ok_or("Destino no válido")?;
        if madre == Ruta::new("/srv/crewdeck-restaurado") {
            let _ = std::fs::create_dir_all(madre);
        }
        let c = ruta_permitida(madre, &[])?;
        t["restaurar"] = json!({ "copia": copia, "ruta": ruta, "destino": c.join(nombre) });
    }
    Ok(t)
}

fn escribir_estado(dir: &Ruta, gid: u32, v: &Value) {
    use std::os::unix::fs::PermissionsExt;
    let tmp = dir.join("estado.json.tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o640));
        let _ = std::os::unix::fs::chown(&tmp, Some(0), Some(gid));
        let _ = std::fs::rename(&tmp, dir.join("estado.json"));
    }
}

// =====================================================================
// Trabajo (`crewdeck respaldo-trabajo <id>`, root, unidad aparte)
// =====================================================================

pub fn trabajo_main(args: &[String]) -> ! {
    let Some(id) = args.first().and_then(|x| x.parse::<i64>().ok()).filter(|x| *x > 0) else {
        eprintln!("Uso: crewdeck respaldo-trabajo <receta>");
        std::process::exit(2);
    };
    let dir = PathBuf::from(DIR_ROOT).join(id.to_string());
    let t: Value = match std::fs::read_to_string(dir.join("trabajo.json")).ok().and_then(|x| serde_json::from_str(&x).ok()) {
        Some(t) => t,
        None => {
            eprintln!("No encuentro el trabajo");
            std::process::exit(1);
        }
    };
    let gid = t["gid"].as_u64().unwrap_or(0) as u32;
    let mut est = json!({ "trabajo": t["trabajo"], "accion": t["accion"], "fase": "empezando", "empezo": crate::datos::ahora() });
    let r = ejecutar(&t, &dir, gid, &mut est);
    est["termino"] = json!(crate::datos::ahora());
    match r {
        Ok(resumen) => {
            est["ok"] = json!(true);
            est["fase"] = json!("hecho");
            est["resumen"] = resumen;
        }
        Err(m) => {
            est["ok"] = json!(false);
            est["fase"] = json!("falló");
            est["error"] = json!(m);
        }
    }
    escribir_estado(&dir, gid, &est);
    let _ = std::fs::remove_dir_all(dir.join("prueba"));
    std::process::exit(if est["ok"] == true { 0 } else { 1 })
}

/// `restic` con el repositorio, la clave y las credenciales por variables de entorno (nunca en argumentos).
fn restic(t: &Value) -> Result<Command, String> {
    let mut c = Command::new("/usr/bin/restic");
    c.env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("HOME", "/root")
        .env("RESTIC_REPOSITORY", t["repo"].as_str().unwrap_or(""))
        .env("RESTIC_PASSWORD_FILE", t["clave"].as_str().unwrap_or(""))
        .env("RESTIC_CACHE_DIR", CACHE)
        .env("RESTIC_PROGRESS_FPS", "0.2");
    if let Some(s) = t["sftp"].as_str() {
        c.args(["-o", &format!("sftp.command={s}")]);
    }
    if let Some(r) = t["rclone_conf"].as_str() {
        c.env("RCLONE_CONFIG", r);
    }
    if let Some(n) = t["nube"].as_str() {
        // Las claves de S3 por un archivo de credenciales (0600, junto al de la nube), nunca por el entorno: root
        // leería /proc/<pid>/environ de restic.
        let v: Value = std::fs::read_to_string(n).ok().and_then(|x| serde_json::from_str(&x).ok()).ok_or("Faltan las credenciales de la nube")?;
        let (k, s) = (v["access_key"].as_str().unwrap_or(""), v["secret"].as_str().unwrap_or(""));
        if [k, s].iter().any(|x| x.contains(['\n', '\r'])) {
            return Err("Credenciales de la nube no válidas".into());
        }
        let cred = PathBuf::from(format!("{n}.aws"));
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let _ = std::fs::remove_file(&cred);
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&cred).map_err(|e| e.to_string())?;
            f.write_all(format!("[default]\naws_access_key_id = {k}\naws_secret_access_key = {s}\n").as_bytes()).map_err(|e| e.to_string())?;
        }
        c.env("AWS_SHARED_CREDENTIALS_FILE", &cred).env("AWS_PROFILE", "default");
    }
    c.stdin(std::process::Stdio::null());
    Ok(c)
}

/// Traduce los errores típicos de restic.
fn explicar(salida: &str) -> String {
    let s = salida.to_lowercase();
    let ultima = salida.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let m = if s.contains("wrong password") || s.contains("no key found") {
        "la clave no abre ese respaldo (¿es de otra receta?)"
    } else if s.contains("host key verification failed") {
        "el otro equipo no es el que se vinculó (su huella cambió)"
    } else if s.contains("permission denied") {
        "permiso denegado en el destino"
    } else if s.contains("no space left") {
        "no queda espacio en el destino"
    } else if s.contains("connection refused") || s.contains("no route to host") || s.contains("timed out") || s.contains("timeout") {
        "no se pudo conectar con el destino"
    } else if s.contains("access denied") || s.contains("invalidaccesskeyid") || s.contains("signaturedoesnotmatch") {
        "la nube rechazó las credenciales"
    } else if s.contains("nosuchbucket") || s.contains("bucket does not exist") {
        "ese bucket no existe en la nube"
    } else if s.contains("repository is already locked") {
        "el respaldo está bloqueado por otro trabajo (si no hay ninguno, se libera solo en 30 minutos)"
    } else {
        ""
    };
    let detalle: String = ultima.chars().take(300).collect();
    if m.is_empty() {
        detalle
    } else {
        format!("{m} ({detalle})")
    }
}

fn correr(c: &mut Command) -> Result<String, String> {
    let o = c.output().map_err(|e| format!("No se pudo ejecutar restic: {e}"))?;
    let todo = format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(explicar(&todo))
    }
}

/// Abre el repositorio; si no existe todavía, lo crea (solo al respaldar).
fn abrir_o_crear(t: &Value, crear: bool) -> Result<bool, String> {
    let o = restic(t)?.args(["cat", "config"]).output().map_err(|e| format!("No se pudo ejecutar restic: {e}"))?;
    if o.status.success() {
        return Ok(false);
    }
    let err = String::from_utf8_lossy(&o.stderr).to_lowercase();
    let no_existe = o.status.code() == Some(10) || err.contains("is there a repository") || err.contains("does not exist") || err.contains("no such file");
    if !no_existe || !crear {
        return Err(explicar(&String::from_utf8_lossy(&o.stderr)));
    }
    if let Some(r) = t["repo"].as_str().filter(|r| r.starts_with('/')) {
        let _ = std::fs::create_dir_all(r);
    }
    correr(restic(t)?.arg("init"))?;
    Ok(true)
}

/// Un contenedor en pausa mientras dura el respaldo (solo si estaba en marcha); al soltarla, se reanuda.
struct Pausa(&'static str);

impl Pausa {
    fn nueva(nombre: &str) -> Option<Pausa> {
        let nombre: &'static str = if nombre == crate::forgejo::CONTENEDOR { crate::forgejo::CONTENEDOR } else { return None };
        let o = Command::new("docker").args(["inspect", "-f", "{{.State.Running}} {{.State.Paused}}", nombre]).output().ok()?;
        if String::from_utf8_lossy(&o.stdout).trim() != "true false" {
            return None;
        }
        Command::new("docker").args(["pause", nombre]).status().ok().filter(|s| s.success()).map(|_| Pausa(nombre))
    }
}

impl Drop for Pausa {
    fn drop(&mut self) {
        for _ in 0..3 {
            if Command::new("docker").args(["unpause", self.0]).status().is_ok_and(|s| s.success()) {
                return;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

fn ejecutar(t: &Value, dir: &Ruta, gid: u32, est: &mut Value) -> Result<Value, String> {
    let _ = std::fs::create_dir_all(CACHE);
    let etiqueta = etiqueta_valida(t, t["receta"].as_i64().unwrap_or(0));
    match t["accion"].as_str().unwrap_or("") {
        "respaldar" => {
            est["fase"] = json!("abriendo el destino");
            escribir_estado(dir, gid, est);
            let nuevo = abrir_o_crear(t, true)?;
            est["fase"] = json!("copiando");
            escribir_estado(dir, gid, est);
            // Forgejo en pausa mientras restic lee sus archivos: la base de datos (SQLite) queda coherente. Se reanuda
            // al terminar, también si algo falla (la guardia lo hace al salir de este bloque).
            let pausa = t["pausar"].as_str().filter(|x| *x == crate::forgejo::CONTENEDOR).and_then(Pausa::nueva);
            let mut c = restic(t)?;
            c.args(["backup", "--json", "--tag", &etiqueta, "--exclude", ".ssh", "--exclude", ".gnupg", "--exclude-caches", "--one-file-system"]);
            for o in t["origenes"].as_array().into_iter().flatten() {
                c.arg(o.as_str().unwrap_or(""));
            }
            c.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
            let mut h = c.spawn().map_err(|e| format!("No se pudo ejecutar restic: {e}"))?;
            let err_h = h.stderr.take();
            let errores = std::thread::spawn(move || {
                let mut s = String::new();
                if let Some(mut e) = err_h {
                    use std::io::Read;
                    let _ = e.read_to_string(&mut s);
                }
                s
            });
            let mut resumen = Value::Null;
            let mut ultimo = std::time::Instant::now() - Duration::from_secs(10);
            if let Some(out) = h.stdout.take() {
                use std::io::BufRead;
                for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
                    match v["message_type"].as_str() {
                        Some("status") if ultimo.elapsed() >= Duration::from_secs(3) => {
                            est["progreso"] = json!({ "porcentaje": (v["percent_done"].as_f64().unwrap_or(0.0) * 100.0).round(), "hechos": v["bytes_done"], "total": v["total_bytes"], "quedan_s": v["seconds_remaining"] });
                            escribir_estado(dir, gid, est);
                            ultimo = std::time::Instant::now();
                        }
                        Some("summary") => resumen = v,
                        _ => {}
                    }
                }
            }
            let st = h.wait().map_err(|e| e.to_string())?;
            drop(pausa);
            let errores = errores.join().unwrap_or_default();
            // 3 = respaldo hecho pero algún archivo no se pudo leer.
            if !st.success() && st.code() != Some(3) {
                return Err(explicar(&errores));
            }
            est["progreso"] = Value::Null;
            est["fase"] = json!("limpiando copias viejas");
            escribir_estado(dir, gid, est);
            let r = &t["retencion"];
            let mut f = restic(t)?;
            f.args(["forget", "--prune", "--tag", &etiqueta, "--group-by", "tags", "--keep-last", "1"]);
            for (k, a) in [("diarios", "--keep-daily"), ("semanales", "--keep-weekly"), ("mensuales", "--keep-monthly")] {
                let n = r[k].as_i64().unwrap_or(0);
                if n > 0 {
                    f.args([a, &n.to_string()]);
                }
            }
            let limpieza = correr(&mut f).err();
            guardar_copias(t, dir, gid, &etiqueta);
            let ilegibles: Vec<String> = errores.lines().filter(|l| l.contains("error")).take(5).map(|l| l.chars().take(200).collect()).collect();
            Ok(json!({
                "repositorio_nuevo": nuevo,
                "copia": resumen["snapshot_id"], "archivos": resumen["total_files_processed"], "archivos_nuevos": resumen["files_new"],
                "archivos_cambiados": resumen["files_changed"], "datos_nuevos": resumen["data_added"], "total": resumen["total_bytes_processed"],
                "segundos": resumen["total_duration"], "no_leidos": ilegibles, "limpieza_fallo": limpieza,
            }))
        }
        "probar" => {
            est["fase"] = json!("comprobando una parte de los datos");
            escribir_estado(dir, gid, est);
            abrir_o_crear(t, false)?;
            correr(restic(t)?.args(["check", "--read-data-subset=5%"]))?;
            est["fase"] = json!("restaurando un archivo al azar");
            escribir_estado(dir, gid, est);
            let ls = correr(restic(t)?.args(["ls", "--json", "latest", "--tag", &etiqueta]))?;
            let archivos: Vec<(String, u64)> = ls
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .filter(|v| v["type"] == "file" && v["size"].as_u64().is_some_and(|s| s <= 200 * 1024 * 1024))
                .filter_map(|v| Some((v["path"].as_str()?.to_string(), v["size"].as_u64()?)))
                .collect();
            let Some((ruta, tam)) = archivos.get(rand::random::<usize>() % archivos.len().max(1)).cloned() else {
                guardar_copias(t, dir, gid, &etiqueta);
                return Ok(json!({ "detalle": "datos comprobados (la última copia no tiene archivos que restaurar)" }));
            };
            let prueba = dir.join("prueba");
            let _ = std::fs::remove_dir_all(&prueba);
            correr(restic(t)?.args(["restore", "latest", "--tag", &etiqueta, "--target"]).arg(&prueba).args(["--include", &ruta]))?;
            let restaurado = prueba.join(ruta.trim_start_matches('/'));
            let real = std::fs::metadata(&restaurado).map(|m| m.len()).map_err(|_| format!("restic dijo que restauró {ruta} pero no aparece"))?;
            let _ = std::fs::remove_dir_all(&prueba);
            if real != tam {
                return Err(format!("{ruta} se restauró con {real} bytes en vez de {tam}"));
            }
            guardar_copias(t, dir, gid, &etiqueta);
            Ok(json!({ "detalle": format!("datos comprobados y {ruta} restaurado bien ({})", bytes(tam)), "archivo": ruta, "tam": tam }))
        }
        "restaurar" => {
            let x = &t["restaurar"];
            let destino = x["destino"].as_str().unwrap_or("");
            est["fase"] = json!("restaurando");
            escribir_estado(dir, gid, est);
            abrir_o_crear(t, false)?;
            let mut c = restic(t)?;
            c.args(["restore", x["copia"].as_str().unwrap_or("latest")]);
            if x["copia"] == "latest" {
                c.args(["--tag", &etiqueta]);
            }
            c.args(["--target", destino]);
            if let Some(r) = x["ruta"].as_str().filter(|r| !r.is_empty()) {
                c.args(["--include", r]);
            }
            correr(&mut c)?;
            Ok(json!({ "destino": destino }))
        }
        _ => Err("Acción no válida".into()),
    }
}

/// Lista de copias del destino (para la pantalla y para restaurar): todas, marcando las de esta receta («propia»).
/// Las de otras etiquetas (otra receta u otro Crewdeck con el mismo destino, o un respaldo al que se conectó) se pueden
/// restaurar, pero el olvido solo poda las propias.
fn guardar_copias(t: &Value, dir: &Ruta, gid: u32, etiqueta: &str) {
    let Ok(mut c) = restic(t) else { return };
    let Ok(s) = correr(c.args(["snapshots", "--json"])) else { return };
    let v: Vec<Value> = serde_json::from_str::<Value>(&s)
        .ok()
        .and_then(|x| x.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .map(|x| {
            let propia = x["tags"].as_array().is_some_and(|a| a.iter().any(|t| t.as_str() == Some(etiqueta)));
            json!({ "id": x["id"], "corto": x["short_id"], "fecha": x["time"], "rutas": x["paths"], "resumen": x["summary"], "propia": propia, "equipo": x["hostname"] })
        })
        .collect();
    use std::os::unix::fs::PermissionsExt;
    let tmp = dir.join("copias.json.tmp");
    if std::fs::write(&tmp, json!(v).to_string()).is_ok() {
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o640));
        let _ = std::os::unix::fs::chown(&tmp, Some(0), Some(gid));
        let _ = std::fs::rename(&tmp, dir.join("copias.json"));
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn validaciones() {
        assert!(ruta_remota_valida("/mnt/respaldos/casa"));
        assert!(!ruta_remota_valida("/mnt/../etc"));
        assert!(!ruta_remota_valida("relativa"));
        assert!(!ruta_remota_valida("/mnt/a b"));
        assert!(bucket_valido("mis-respaldos.2026"));
        assert!(!bucket_valido("Mayus"));
        assert!(endpoint_valido("https://s3.us-west-000.backblazeb2.com"));
        assert!(!endpoint_valido("https://x/ruta"));
        assert!(!endpoint_valido("ftp://x"));
        assert!(copia_valida("latest") && copia_valida("a1b2c3d4") && !copia_valida("a1b2") && !copia_valida("--target"));
        assert!(nombre_volumen_valido("mi_app_datos") && !nombre_volumen_valido("../x") && !nombre_volumen_valido("-x"));
        assert!(solapa(Ruta::new("/mnt/a"), Ruta::new("/mnt/a/b")) && !solapa(Ruta::new("/mnt/a"), Ruta::new("/mnt/ab")));
    }

    #[test]
    fn rutas_permitidas() {
        assert!(ruta_permitida(Ruta::new("/etc"), &[]).is_err());
        assert!(ruta_permitida(Ruta::new("/"), &[]).is_err());
        assert!(ruta_permitida(Ruta::new("/var"), &[]).is_err());
        let d = std::env::temp_dir().join(format!("crewdeck-prueba-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(ruta_permitida(&d, &[]).is_ok());
        // Un enlace a una carpeta del sistema no vale.
        let enlace = d.join("enlace");
        let _ = std::os::unix::fs::symlink("/etc", &enlace);
        assert!(ruta_permitida(&enlace, &[]).is_err());
        std::fs::create_dir_all(d.join(".ssh")).unwrap();
        assert!(ruta_permitida(&d.join(".ssh"), &[]).is_err());
        // Excepción: la carpeta misma vale (los datos preparados de Crewdeck).
        let dentro = d.join("prep");
        std::fs::create_dir_all(&dentro).unwrap();
        let exc = format!("{}/", std::fs::canonicalize(&dentro).unwrap().display());
        assert!(ruta_permitida(Ruta::new("/var/lib"), &[&exc]).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn forgejo_como_origen() {
        let d = std::env::temp_dir().join(format!("crewdeck-prueba-fj-{}", std::process::id()));
        let datos = d.join("datos");
        for x in ["forgejo/git", "otra", "normal"] {
            std::fs::create_dir_all(if x == "normal" { d.join(x) } else { datos.join(x) }).unwrap();
        }
        let pedido = |o: &Ruta| json!({ "accion": "respaldar", "trabajo": "1-respaldar", "origenes": [o.to_string_lossy()],
            "destino": { "tipo": "disco", "ruta": d.join("destino").to_string_lossy() }, "retencion": {} });
        let t = validar_trabajo(&pedido(&datos.join("forgejo")), &datos, 1).unwrap();
        assert_eq!(t["pausar"], crate::forgejo::CONTENEDOR, "Forgejo se respalda en pausa");
        assert!(validar_trabajo(&pedido(&datos.join("otra")), &datos, 1).is_err(), "nada más de los datos de Crewdeck");
        assert!(validar_trabajo(&pedido(&datos.join("forgejo/git")), &datos, 1).is_err(), "solo la carpeta de Forgejo entera");
        let t = validar_trabajo(&pedido(&d.join("normal")), &datos, 1).unwrap();
        assert!(t["pausar"].is_null());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn horario() {
        let base = Receta {
            id: 1, nombre: "x".into(), origenes: vec![], destino: Value::Null, cada_horas: 24, hora: 3, retencion: Value::Null, prueba_dias: 30,
            activa: true, creada: 0, ultimo_intento: None, ultimo_ok: None, ultima_prueba: None, registrado: String::new(),
        };
        assert!(toca(&base, 1000, 3, "2026-12-17", None));
        assert!(!toca(&base, 1000, 4, "2026-12-17", None));
        let r = Receta { ultimo_intento: Some(500), ..base.clone() };
        assert!(!toca(&r, 1000, 3, "2026-12-17", Some("2026-12-17")));
        assert!(toca(&r, 1000, 3, "2026-12-18", Some("2026-12-17")));
        let r6 = Receta { cada_horas: 6, ultimo_intento: Some(0), ..base.clone() };
        assert!(!toca(&r6, 5 * 3600, 9, "", None) && toca(&r6, 6 * 3600, 9, "", None));
        assert!(!toca(&Receta { activa: false, ..base }, 1000, 3, "x", None));
    }
}
