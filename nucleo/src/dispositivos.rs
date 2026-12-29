//! Encargo 57a (PLAN-FASE7 §57; DISENO §5.26): el teléfono como cliente.
//!
//! - **Conectar:** quien tiene sesión pide un código de un solo uso (10 min) y lo enseña en un QR con el enlace
//!   `crewdeck://conectar?d=<dirección>&c=<código>`; la app lo manda a `POST /api/dispositivos/conectar` y recibe un
//!   token propio del teléfono. Solo se guarda su hash. Un mismo teléfono (mismo usuario, nombre y modelo) reutiliza
//!   su fila al volver a conectarse, así que conserva la lista de lo ya subido.
//! - **El token solo abre `/api/fotos/*`** (`Authorization: Bearer …`): no sirve para el panel ni para el resto de la API.
//! - **Fotos:** van a la carpeta personal del usuario, `Fotos del teléfono/<teléfono>/AAAA/MM/`. La subida se reanuda:
//!   el núcleo escribe en un `.parcial` (en `datos/fotos-parciales/`) y lo mueve a su sitio cuando llega completo.
//! - **Liberar espacio:** antes de borrar algo del teléfono, la app pregunta qué está de verdad en el servidor.
//! - **Aviso:** si un teléfono que respaldaba pasa 7 días sin conectarse, se avisa (como las computadoras del 54).

use crate::api::{error, usuario_actual, Estado, R};
use crate::datos::Usuario;
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path as Ruta, PathBuf};
use std::sync::Mutex;

const CADUCA_CODIGO: i64 = 600;
const ALFABETO: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const MAX_TAM: u64 = 64 << 30;
pub const DIAS_AVISO: i64 = 7;
const CARPETA_FOTOS: &str = "Fotos del teléfono";
const CARPETA_RECIBIDOS: &str = "Recibidos del teléfono";
/// Topes de lo que un teléfono puede tener a medio subir (cada `.parcial` ocupa disco del núcleo).
const MAX_PARCIALES: usize = 20;
const MAX_BYTES_PARCIALES: u64 = 8 << 30;
/// Un `.parcial` que no se toca en 7 días se borra (en la revisión de cada hora).
const DIAS_PARCIAL: u64 = 7;
/// Lo que se deja libre siempre en la carpeta de datos.
const MARGEN_LIBRE: u64 = 2 << 30;

/// `O_NOFOLLOW` de Linux (sin traer `libc` solo por esto): abrir un enlace simbólico falla.
#[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
pub(crate) const O_NOFOLLOW: i32 = 0o100000;
#[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
pub(crate) const O_NOFOLLOW: i32 = 0o400000;

/// Códigos pendientes: código → (usuario, caduca). En memoria: al reiniciar el núcleo, se pide otro.
/// Código → (usuario, caduca, con permiso de VPN).
static CODIGOS: Mutex<Option<HashMap<String, (i64, i64, bool)>>> = Mutex::new(None);
/// Subidas en marcha (teléfono, id local): dos PUT del mismo id no escriben a la vez en el mismo `.parcial`.
static SUBIENDO: Mutex<Option<HashSet<(i64, String)>>> = Mutex::new(None);

/// Mientras vive, esa foto está «subiéndose»; al soltarla (también si la petición se corta), deja de estarlo.
struct Subiendo((i64, String));

impl Subiendo {
    fn tomar(dispositivo: i64, id_local: &str) -> Option<Subiendo> {
        let clave = (dispositivo, id_local.to_string());
        let mut g = SUBIENDO.lock().unwrap_or_else(|x| x.into_inner());
        let nueva = g.get_or_insert_with(HashSet::new).insert(clave.clone());
        drop(g);
        nueva.then(|| Subiendo(clave))
    }
}

impl Drop for Subiendo {
    fn drop(&mut self) {
        let mut g = SUBIENDO.lock().unwrap_or_else(|x| x.into_inner());
        if let Some(m) = g.as_mut() {
            m.remove(&self.0);
        }
    }
}

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS dispositivos (
            id INTEGER PRIMARY KEY,
            usuario INTEGER NOT NULL,
            nombre TEXT NOT NULL,
            modelo TEXT NOT NULL DEFAULT '',
            token_hash TEXT NOT NULL UNIQUE,
            creado INTEGER NOT NULL,
            ultima_vez INTEGER,
            ultima_ip TEXT,
            fotos INTEGER NOT NULL DEFAULT 0,
            bytes INTEGER NOT NULL DEFAULT 0,
            ultima_foto INTEGER
        );
        CREATE TABLE IF NOT EXISTS fotos_subidas (
            dispositivo INTEGER NOT NULL,
            id_local TEXT NOT NULL,
            ruta TEXT NOT NULL,
            tamano INTEGER NOT NULL,
            subida INTEGER NOT NULL,
            PRIMARY KEY (dispositivo, id_local)
        );",
    )?;
    // 68b: permisos del teléfono («fotos», «fotos vpn») y su par de la VPN de Crewdeck. En bases viejas se añaden.
    for (col, def) in [("permisos", "TEXT NOT NULL DEFAULT 'fotos'"), ("vpn", "INTEGER")] {
        let hay: bool = c.prepare("SELECT 1 FROM pragma_table_info('dispositivos') WHERE name=?1").and_then(|mut s| s.exists([col])).unwrap_or(false);
        if !hay {
            c.execute(&format!("ALTER TABLE dispositivos ADD COLUMN {col} {def}"), [])?;
        }
    }
    Ok(())
}

fn hash(t: &str) -> String {
    hex::encode(Sha256::digest(t.as_bytes()))
}

fn aleatorio(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut b);
    b
}

fn codigo_nuevo() -> String {
    aleatorio(8).iter().map(|b| ALFABETO[*b as usize % ALFABETO.len()] as char).collect()
}

/// Lo que el usuario escribe a mano: sin espacios ni guiones, en mayúsculas.
fn normalizar_codigo(c: &str) -> String {
    c.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect()
}

/// Un nombre que sirva de archivo o carpeta en cualquier sistema (como en las notas): sin `/\:*?"<>|`, controles ni puntos finales.
pub(crate) fn nombre_seguro(s: &str, max: usize) -> String {
    let t: String = s.chars().map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '-' } else { c }).take(max).collect();
    let t = t.trim().trim_end_matches(['.', ' ']).to_string();
    if t.is_empty() || t == "." || t == ".." {
        "_".into()
    } else {
        t
    }
}

/// La dirección que va en el enlace: http(s) sin espacios, comillas ni nada raro.
fn direccion_valida(d: &str) -> bool {
    let d = d.trim_end_matches('/');
    (d.starts_with("http://") || d.starts_with("https://")) && d.len() <= 200 && d.chars().all(|c| c.is_ascii_graphic() && !"\"'<>\\`{}|^ ".contains(c)) && d.split("://").nth(1).is_some_and(|r| !r.is_empty())
}

/// El id local que manda la app (el de MediaStore u otro): corto y sin nada raro.
fn id_local_valido(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || ":_-.".contains(c))
}

/// Año y mes (hora local del servidor) de una fecha en segundos; 0 → ahora.
fn anio_mes(e: &Estado, t: i64) -> (String, String) {
    let t = if t > 0 { t } else { crate::datos::ahora() };
    let f: String = e.0.datos.c().query_row("SELECT strftime('%Y-%m', ?1, 'unixepoch', 'localtime')", [t], |r| r.get(0)).unwrap_or_else(|_| "1970-01".into());
    let (a, m) = f.split_once('-').unwrap_or(("1970", "01"));
    (a.into(), m.into())
}

/// Un nombre libre en `dir`: «foto.jpg», «foto (2).jpg»…
fn libre(dir: &Ruta, nombre: &str) -> PathBuf {
    let (base, ext) = match nombre.rsplit_once('.') {
        Some((b, x)) if !b.is_empty() => (b.to_string(), format!(".{x}")),
        _ => (nombre.to_string(), String::new()),
    };
    let mut n = 1;
    loop {
        let p = dir.join(if n == 1 { nombre.to_string() } else { format!("{base} ({n}){ext}") });
        if p.symlink_metadata().is_err() {
            return p;
        }
        n += 1;
    }
}

/// Crea `rel` dentro de `base` carpeta a carpeta sin seguir enlaces simbólicos: la carpeta personal se sincroniza con
/// Syncthing (`sendreceive`), así que un miembro puede dejar ahí un enlace hecho en su computadora y el núcleo escribiría
/// fuera. Si algún tramo ya existe y no es una carpeta de verdad, o la ruta final sale de `base`, se rechaza.
fn carpeta_segura(base: &Ruta, rel: &str) -> Result<PathBuf, String> {
    let raiz = base.canonicalize().map_err(|_| "No encuentro la carpeta personal".to_string())?;
    let mut p = raiz.clone();
    for c in rel.split('/').filter(|c| !c.is_empty()) {
        if c == "." || c == ".." {
            return Err("Ruta no válida".into());
        }
        p.push(c);
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_dir() => {}
            Ok(_) => return Err(format!("«{c}» no es una carpeta (¿es un enlace?): cámbiale el nombre o bórrala")),
            Err(x) if x.kind() == std::io::ErrorKind::NotFound => match std::fs::create_dir(&p) {
                Ok(()) => {}
                // Otro la creó entre medias: se vuelve a mirar qué es.
                Err(x) if x.kind() == std::io::ErrorKind::AlreadyExists => {
                    if !std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_dir()) {
                        return Err(format!("«{c}» no es una carpeta (¿es un enlace?): cámbiale el nombre o bórrala"));
                    }
                }
                Err(_) => return Err("No se pudo crear la carpeta".into()),
            },
            Err(_) => return Err("No se pudo crear la carpeta".into()),
        }
    }
    let fin = p.canonicalize().map_err(|_| "No se pudo crear la carpeta".to_string())?;
    if !fin.starts_with(&raiz) || fin != p {
        return Err("La carpeta de destino sale de tu carpeta personal (¿hay un enlace?): no se guarda".into());
    }
    Ok(fin)
}

/// Mueve `origen` a un nombre libre de `dir` sin pisar nunca nada: un enlace duro falla si el nombre ya existe (aunque
/// aparezca entre `libre()` y este momento, o sea un enlace simbólico), y entonces se prueba el siguiente.
fn mover_sin_pisar(origen: &Ruta, dir: &Ruta, nombre: &str) -> std::io::Result<PathBuf> {
    for _ in 0..100 {
        let destino = libre(dir, nombre);
        match std::fs::hard_link(origen, &destino) {
            Ok(()) => {
                let _ = std::fs::remove_file(origen);
                return Ok(destino);
            }
            Err(x) if x.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(x) => return Err(x),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "sin nombre libre"))
}

/// Bytes libres en la carpeta de datos (`None` si no se puede medir).
fn libre_en_datos(e: &Estado) -> Option<u64> {
    crate::archivos::espacio(&e.0.config.datos).1
}

/// ¿Caben `faltan` bytes más dejando el margen? Si no se puede medir, se deja seguir (el error de escritura avisa).
fn cabe(libre: Option<u64>, faltan: u64) -> bool {
    libre.is_none_or(|l| faltan.saturating_add(MARGEN_LIBRE) <= l)
}

/// (cuántos, bytes) de los `.parcial` de un teléfono, sin contar `menos`.
fn parciales_de(e: &Estado, dispositivo: i64, menos: &Ruta) -> (usize, u64) {
    let pre = format!("{dispositivo}-");
    let Ok(l) = std::fs::read_dir(dir_parciales(e)) else { return (0, 0) };
    l.flatten()
        .filter(|x| x.file_name().to_str().is_some_and(|n| n.starts_with(&pre) && n.ends_with(".parcial")) && x.path() != menos)
        .fold((0, 0), |(n, b), x| (n + 1, b + x.metadata().map(|m| m.len()).unwrap_or(0)))
}

/// ¿Se puede empezar o seguir esta subida con lo que ya tiene a medias el teléfono? Un video grande solo sí cabe
/// (lo limita el espacio libre); lo que se corta es acumular muchas subidas a medias.
fn dentro_del_tope(otros: (usize, u64), nueva: bool, tamano: u64) -> Result<(), &'static str> {
    if nueva && otros.0 >= MAX_PARCIALES {
        return Err("Este teléfono tiene demasiadas subidas a medias: deja que terminen o espera unos días");
    }
    if otros.0 > 0 && otros.1.saturating_add(tamano) > MAX_BYTES_PARCIALES {
        return Err("Este teléfono tiene demasiado a medio subir: deja que terminen las otras subidas");
    }
    Ok(())
}

/// Borra los `.parcial` que llevan más de 7 días sin tocarse (subidas abandonadas).
fn purgar_parciales(e: &Estado) {
    let Ok(l) = std::fs::read_dir(dir_parciales(e)) else { return };
    let tope = std::time::Duration::from_secs(DIAS_PARCIAL * 86_400);
    for x in l.flatten().filter(|x| x.file_name().to_string_lossy().ends_with(".parcial")) {
        if x.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|d| d > tope) {
            let _ = std::fs::remove_file(x.path());
        }
    }
}

// ---------- el teléfono (token) ----------

pub struct Dispositivo {
    pub id: i64,
    pub nombre: String,
    pub usuario: Usuario,
}

/// `Authorization: Bearer <token>` → el teléfono y su usuario (que debe seguir existiendo y no ser invitado).
/// Segundos sin recibir nada de una subida antes de darla por cortada (la app sigue desde ahí en otra vuelta).
const ESPERA_TROZO_S: u64 = 60;

fn dispositivo_de(e: &Estado, h: &HeaderMap, ip: Option<std::net::IpAddr>) -> R<Dispositivo> {
    let t = h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(str::trim).filter(|t| !t.is_empty());
    let t = t.ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Falta el token del teléfono"))?;
    let fila: Option<(i64, String, i64)> =
        e.0.datos.c().query_row("SELECT id,nombre,usuario FROM dispositivos WHERE token_hash=?1", [hash(t)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional().ok().flatten();
    let (id, nombre, uid) = fila.ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Este teléfono ya no está conectado: conéctalo otra vez desde Crewdeck"))?;
    let usuario = e.0.datos.usuario(uid).filter(|u| u.rol != "invitado").ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Ese usuario ya no puede usar el respaldo"))?;
    let _ = e.0.datos.c().execute("UPDATE dispositivos SET ultima_vez=?2, ultima_ip=?3 WHERE id=?1", params![id, crate::datos::ahora(), ip.map(|i| i.to_string())]);
    Ok(Dispositivo { id, nombre, usuario })
}

fn ya_subidas(e: &Estado, dispositivo: i64) -> Vec<String> {
    let c = e.0.datos.c();
    let Ok(mut s) = c.prepare("SELECT id_local FROM fotos_subidas WHERE dispositivo=?1") else { return vec![] };
    s.query_map([dispositivo], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
}

fn dir_parciales(e: &Estado) -> PathBuf {
    let d = e.0.config.datos.join("fotos-parciales");
    let _ = std::fs::create_dir_all(&d);
    let _ = std::fs::set_permissions(&d, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    d
}

fn parcial(e: &Estado, dispositivo: i64, id_local: &str) -> PathBuf {
    dir_parciales(e).join(format!("{dispositivo}-{}.parcial", &hash(id_local)[..24]))
}

/// GET /api/fotos/yo → quién soy y qué ya subí (la app lo llama al arrancar y cada hora, aunque no tenga nada que subir).
pub async fn yo(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap) -> R<Json<Value>> {
    let d = dispositivo_de(&e, &h, Some(dir.ip()))?;
    Ok(Json(json!({ "dispositivo": { "id": d.id, "nombre": d.nombre }, "usuario": d.usuario.usuario, "ya_subidas": ya_subidas(&e, d.id), "carpeta": format!("{CARPETA_FOTOS}/{}", nombre_seguro(&d.nombre, 60)) })))
}

#[derive(Deserialize)]
pub struct Estado1 {
    id: String,
}

/// GET /api/fotos/estado?id= → cuántos bytes tiene ya el servidor de esa foto (para seguir donde se quedó).
pub async fn estado(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Estado1>) -> R<Json<Value>> {
    let d = dispositivo_de(&e, &h, None)?;
    if !id_local_valido(&q.id) {
        return Err(error(StatusCode::BAD_REQUEST, "Id no válido"));
    }
    let hecha: Option<(String, i64)> = e.0.datos.c().query_row("SELECT ruta,tamano FROM fotos_subidas WHERE dispositivo=?1 AND id_local=?2", params![d.id, q.id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten();
    if let Some((ruta, tam)) = hecha {
        return Ok(Json(json!({ "completa": true, "bytes": tam, "ruta": ruta })));
    }
    let n = std::fs::metadata(parcial(&e, d.id, &q.id)).map(|m| m.len()).unwrap_or(0);
    Ok(Json(json!({ "completa": false, "bytes": n })))
}

#[derive(Deserialize)]
pub struct Subida {
    id: String,
    nombre: String,
    tamano: u64,
    #[serde(default)]
    fecha: i64,
    #[serde(default)]
    desde: u64,
}

/// PUT /api/fotos/subir?id=&nombre=&tamano=&fecha=&desde= (cuerpo: los bytes desde `desde`).
/// 201 completa · 202 cortada (dice cuántos bytes hay) · 200 si ya estaba · 409 si `desde` no coincide con lo que hay.
pub async fn subir(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Query(q): Query<Subida>, cuerpo: Body) -> R<(StatusCode, Json<Value>)> {
    use tokio::io::AsyncWriteExt;
    use tokio_stream::StreamExt;
    let d = dispositivo_de(&e, &h, Some(dir.ip()))?;
    if !id_local_valido(&q.id) {
        return Err(error(StatusCode::BAD_REQUEST, "Id no válido"));
    }
    if q.nombre.trim().is_empty() || q.nombre.chars().count() > 200 {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre no válido"));
    }
    if q.tamano > MAX_TAM || q.desde > q.tamano {
        return Err(error(StatusCode::BAD_REQUEST, "Tamaño no válido"));
    }
    let hecha: Option<(String, i64)> = e.0.datos.c().query_row("SELECT ruta,tamano FROM fotos_subidas WHERE dispositivo=?1 AND id_local=?2", params![d.id, q.id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten();
    if let Some((ruta, tam)) = hecha.filter(|(_, t)| *t as u64 == q.tamano) {
        return Ok((StatusCode::OK, Json(json!({ "ya": true, "ruta": ruta, "bytes": tam }))));
    }
    let _candado = Subiendo::tomar(d.id, &q.id).ok_or_else(|| error(StatusCode::CONFLICT, "Ya se está subiendo"))?;
    let p = parcial(&e, d.id, &q.id);
    let meta = std::fs::metadata(&p).ok();
    let hay = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    if q.desde != hay {
        return Err(crate::api::Error(StatusCode::CONFLICT, "El servidor tiene otra cantidad de bytes: sigue desde ahí".into(), Some(json!({ "bytes": hay }))));
    }
    dentro_del_tope(parciales_de(&e, d.id, &p), meta.is_none(), q.tamano).map_err(|m| error(StatusCode::TOO_MANY_REQUESTS, m))?;
    if !cabe(libre_en_datos(&e), q.tamano - hay) {
        return Err(error(StatusCode::INSUFFICIENT_STORAGE, "No hay espacio en el servidor"));
    }
    let mut f = tokio::fs::OpenOptions::new().create(true).append(true).open(&p).await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    let mut s = cuerpo.into_data_stream();
    let mut n = hay;
    let mut cortada = false;
    // Si el teléfono deja de mandar (perdió la señal y la conexión quedó colgada), no se espera para siempre: con el
    // candado tomado, los reintentos de la app chocarían con «Ya se está subiendo» hasta que la conexión muriera.
    loop {
        let trozo = match tokio::time::timeout(std::time::Duration::from_secs(ESPERA_TROZO_S), s.next()).await {
            Ok(Some(t)) => t,
            Ok(None) => break,
            Err(_) => {
                cortada = true;
                break;
            }
        };
        match trozo {
            Ok(t) => {
                n += t.len() as u64;
                if n > q.tamano {
                    drop(f);
                    let _ = tokio::fs::remove_file(&p).await;
                    return Err(error(StatusCode::BAD_REQUEST, "Llegaron más bytes de los anunciados; empieza otra vez"));
                }
                if f.write_all(&t).await.is_err() {
                    drop(f);
                    // Se queda con lo que tenía antes de esta vuelta: la app sigue desde ahí cuando haya espacio.
                    if let Ok(x) = std::fs::OpenOptions::new().write(true).open(&p) {
                        let _ = x.set_len(hay);
                    }
                    return Err(error(StatusCode::INSUFFICIENT_STORAGE, "No hay espacio en el servidor"));
                }
            }
            Err(_) => {
                cortada = true;
                break;
            }
        }
    }
    let _ = f.flush().await;
    drop(f);
    let n = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
    if cortada || n < q.tamano {
        return Ok((StatusCode::ACCEPTED, Json(json!({ "completa": false, "bytes": n }))));
    }
    // Completa: a su sitio, con nombre libre.
    let (anio, mes) = anio_mes(&e, q.fecha);
    let rel_dir = format!("{CARPETA_FOTOS}/{}/{anio}/{mes}", nombre_seguro(&d.nombre, 60));
    // El `.parcial` se queda donde está si la carpeta no vale: al arreglarla, la app vuelve a mandar el final y se guarda.
    let destino_dir = carpeta_segura(&crate::archivos::dir_personal(&e, &d.usuario), &rel_dir).map_err(|m| error(StatusCode::CONFLICT, &m))?;
    let destino = mover_sin_pisar(&p, &destino_dir, &nombre_seguro(&q.nombre, 120)).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    if q.fecha > 0 {
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(f) = std::fs::File::options().write(true).custom_flags(O_NOFOLLOW).open(&destino) {
            let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(q.fecha as u64));
        }
    }
    let ruta = format!("{rel_dir}/{}", destino.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default());
    let ahora = crate::datos::ahora();
    {
        let c = e.0.datos.c();
        let _ = c.execute(
            "INSERT INTO fotos_subidas (dispositivo,id_local,ruta,tamano,subida) VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT(dispositivo,id_local) DO UPDATE SET ruta=?3, tamano=?4, subida=?5",
            params![d.id, q.id, ruta, q.tamano as i64, ahora],
        );
        let _ = c.execute("UPDATE dispositivos SET fotos=fotos+1, bytes=bytes+?2, ultima_foto=?3 WHERE id=?1", params![d.id, q.tamano as i64, ahora]);
    }
    Ok((StatusCode::CREATED, Json(json!({ "completa": true, "ruta": ruta, "bytes": n }))))
}

#[derive(Deserialize)]
pub struct Comprobar {
    ids: Vec<String>,
}

/// POST /api/fotos/comprobar {ids} → {confirmadas}: solo las que siguen en su sitio, completas y con el mismo tamaño.
/// La app solo ofrece borrar del teléfono lo confirmado.
pub async fn comprobar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Comprobar>) -> R<Json<Value>> {
    let d = dispositivo_de(&e, &h, None)?;
    if p.ids.len() > 5000 {
        return Err(error(StatusCode::BAD_REQUEST, "Como mucho 5000 de una vez"));
    }
    let base = crate::archivos::dir_personal(&e, &d.usuario);
    let mut ok = vec![];
    {
        let c = e.0.datos.c();
        for id in p.ids.iter().filter(|x| id_local_valido(x)) {
            let f: Option<(String, i64)> = c.query_row("SELECT ruta,tamano FROM fotos_subidas WHERE dispositivo=?1 AND id_local=?2", params![d.id, id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten();
            if let Some((ruta, tam)) = f {
                if !ruta.split('/').any(|x| x == ".." || x.is_empty()) && std::fs::symlink_metadata(base.join(&ruta)).is_ok_and(|m| m.is_file() && m.len() == tam as u64) {
                    ok.push(id.clone());
                }
            }
        }
    }
    Ok(Json(json!({ "confirmadas": ok })))
}

#[derive(Deserialize)]
pub struct Liberado {
    cantidad: u64,
    bytes: u64,
}

/// POST /api/fotos/liberado {cantidad, bytes}: la app avisa de lo que borró del teléfono (para la bitácora).
pub async fn liberado(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Liberado>) -> R<Json<Value>> {
    let d = dispositivo_de(&e, &h, None)?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} liberó espacio en «{}»: borró {} fotos y videos ya respaldados ({} MB)", d.usuario.usuario, d.nombre, p.cantidad, p.bytes >> 20), json!({ "dispositivo": d.id }));
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Compartido {
    nombre: String,
}

/// POST /api/fotos/compartir?nombre= (cuerpo: el archivo) → «Recibidos del teléfono/» de la carpeta personal.
pub async fn compartir(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Query(q): Query<Compartido>, cuerpo: Body) -> R<(StatusCode, Json<Value>)> {
    use tokio::io::AsyncWriteExt;
    use tokio_stream::StreamExt;
    let d = dispositivo_de(&e, &h, Some(dir.ip()))?;
    if q.nombre.trim().is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "Falta el nombre"));
    }
    let personal = crate::archivos::dir_personal(&e, &d.usuario);
    let carpeta = carpeta_segura(&personal, CARPETA_RECIBIDOS).map_err(|m| error(StatusCode::CONFLICT, &m))?;
    // Espacio libre (con el margen) y cuota, como al subir desde el explorador.
    let limite = crate::archivos::limite_subida(&e, &d.usuario, Some(&personal), &carpeta).await.min(MAX_TAM);
    let largo = h.get(axum::http::header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok()).unwrap_or(0);
    if largo > limite {
        return Err(error(StatusCode::INSUFFICIENT_STORAGE, "No hay sitio en Crewdeck para este archivo"));
    }
    let tmp = carpeta.join(format!(".subiendo-{}", hex::encode(aleatorio(8))));
    // Nuevo de verdad y sin seguir enlaces: nunca se escribe en algo que ya estaba ahí.
    let f = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(O_NOFOLLOW).open(&tmp)
    };
    let mut f = tokio::fs::File::from_std(f.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?);
    let mut s = cuerpo.into_data_stream();
    let mut n: u64 = 0;
    while let Some(t) = s.next().await {
        let bien = match t {
            Ok(t) => {
                n += t.len() as u64;
                n <= limite && f.write_all(&t).await.is_ok()
            }
            Err(_) => false,
        };
        if !bien {
            drop(f);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(error(StatusCode::BAD_REQUEST, "La subida se cortó o no hay espacio"));
        }
    }
    let _ = f.flush().await;
    drop(f);
    let destino = mover_sin_pisar(&tmp, &carpeta, &nombre_seguro(&q.nombre, 120)).map_err(|_| {
        let _ = std::fs::remove_file(&tmp);
        error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar")
    })?;
    let ruta = format!("{CARPETA_RECIBIDOS}/{}", destino.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default());
    Ok((StatusCode::CREATED, Json(json!({ "ruta": ruta, "bytes": n }))))
}

// ---------- el panel (sesión) ----------

/// Para el WebSocket de la VPN (68b): el teléfono del token, si tiene permiso `vpn` → (id, nombre).
pub(crate) fn con_vpn(e: &Estado, h: &HeaderMap, ip: Option<std::net::IpAddr>) -> R<(i64, String)> {
    let d = dispositivo_de(e, h, ip)?;
    let permisos: String = e.0.datos.c().query_row("SELECT permisos FROM dispositivos WHERE id=?1", [d.id], |r| r.get(0)).unwrap_or_default();
    if !permisos.split_whitespace().any(|p| p == "vpn") {
        return Err(error(StatusCode::FORBIDDEN, "Este teléfono no tiene permiso para la VPN: conéctalo otra vez marcando «También como VPN»"));
    }
    Ok((d.id, d.nombre))
}

/// El nombre de su par en la VPN (hasta 40 letras, único por el id).
fn nombre_par(id: i64, nombre: &str) -> String {
    let base = format!("Teléfono {id}: {nombre}");
    base.chars().take(40).collect::<String>().trim_end().to_string()
}

fn sin_invitados(u: &Usuario) -> R<()> {
    if u.rol == "invitado" {
        return Err(error(StatusCode::FORBIDDEN, "Los invitados no pueden conectar teléfonos"));
    }
    Ok(())
}

/// GET /api/dispositivos → los míos (un administrador ve los de todos).
pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let todos = u.rol == "administrador";
    let c = e.0.datos.c();
    let mut s = c
        .prepare(
            "SELECT d.id,d.usuario,COALESCE(u.usuario,''),d.nombre,d.modelo,d.creado,d.ultima_vez,d.ultima_ip,d.fotos,d.bytes,d.ultima_foto,d.permisos,v.ip
             FROM dispositivos d LEFT JOIN usuarios u ON u.id=d.usuario LEFT JOIN vpn_dispositivos v ON v.id=d.vpn WHERE ?1 OR d.usuario=?2 ORDER BY d.creado",
        )
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Error de la base de datos"))?;
    let v: Vec<Value> = s
        .query_map(params![todos, u.id], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "usuario": r.get::<_, String>(2)?, "mio": r.get::<_, i64>(1)? == u.id,
                "nombre": r.get::<_, String>(3)?, "modelo": r.get::<_, String>(4)?, "creado": r.get::<_, i64>(5)?,
                "ultima_vez": r.get::<_, Option<i64>>(6)?, "ultima_ip": r.get::<_, Option<String>>(7)?,
                "fotos": r.get::<_, i64>(8)?, "bytes": r.get::<_, i64>(9)?, "ultima_foto": r.get::<_, Option<i64>>(10)?,
                "permisos": r.get::<_, String>(11)?.split_whitespace().collect::<Vec<_>>(), "vpn_ip": r.get::<_, Option<String>>(12)?,
            }))
        })
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    drop(s);
    drop(c);
    // La VPN se ofrece al conectar un teléfono solo a administradores y con la VPN de Crewdeck encendida (68b).
    Ok(Json(json!({ "dispositivos": v, "dias_aviso": DIAS_AVISO, "vpn_disponible": todos && crate::vpn::activa(&e) })))
}

#[derive(Deserialize)]
pub struct PedirCodigo {
    direccion: String,
    /// 68b: el teléfono también usará la VPN de Crewdeck (da acceso a la red de casa: solo administradores).
    #[serde(default)]
    vpn: bool,
}

/// POST /api/dispositivos/codigo {direccion} → {codigo, enlace, qr, caduca}. La dirección es la del panel (location.origin).
pub async fn pedir_codigo(State(e): State<Estado>, h: HeaderMap, Json(p): Json<PedirCodigo>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    sin_invitados(&u)?;
    let dir = p.direccion.trim().trim_end_matches('/');
    if !direccion_valida(dir) {
        return Err(error(StatusCode::BAD_REQUEST, "Dirección no válida"));
    }
    if p.vpn && u.rol != "administrador" {
        return Err(error(StatusCode::FORBIDDEN, "Solo un administrador puede dar acceso a la VPN"));
    }
    if p.vpn && !crate::vpn::activa(&e) {
        return Err(error(StatusCode::CONFLICT, "Enciende antes la VPN de Crewdeck (Red → VPN)"));
    }
    let codigo = codigo_nuevo();
    let caduca = crate::datos::ahora() + CADUCA_CODIGO;
    {
        let mut g = CODIGOS.lock().unwrap_or_else(|x| x.into_inner());
        let m = g.get_or_insert_with(HashMap::new);
        let ahora = crate::datos::ahora();
        m.retain(|_, (uid, c, _)| *c > ahora && *uid != u.id);
        m.insert(codigo.clone(), (u.id, caduca, p.vpn));
    }
    // Con HTTPS, la huella de la llave va en el QR: la app la fija desde el primer momento (punto 7).
    let h = crate::tls::huella().map(|h| format!("&h={}", crate::totp::uri_cod(h))).unwrap_or_default();
    let enlace = format!("crewdeck://conectar?d={}&c={codigo}{h}", crate::totp::uri_cod(dir));
    Ok(Json(json!({ "codigo": codigo, "enlace": enlace, "qr": crate::totp::qr_svg(&enlace), "caduca": caduca, "vpn": p.vpn })))
}

#[derive(Deserialize)]
pub struct Conectar {
    codigo: String,
    nombre: String,
    #[serde(default)]
    modelo: String,
    /// 68b: la clave pública de WireGuard que generó el teléfono (la privada no sale de él).
    #[serde(default)]
    clave_wg: String,
}

/// POST /api/dispositivos/conectar {codigo, nombre, modelo} (sin sesión) → 201 {token, dispositivo, usuario, ya_subidas}.
pub async fn conectar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, Json(p): Json<Conectar>) -> R<(StatusCode, Json<Value>)> {
    let ip = dir.ip();
    if crate::api::bloqueado(&e, ip) {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos. Espera 15 minutos."));
    }
    let codigo = normalizar_codigo(&p.codigo);
    // Con permiso de VPN hace falta la clave del teléfono: se comprueba antes de gastar el código.
    let clave_wg = p.clave_wg.trim().to_string();
    let con_vpn = {
        let mut g = CODIGOS.lock().unwrap_or_else(|x| x.into_inner());
        g.get_or_insert_with(HashMap::new).get(&codigo).is_some_and(|x| x.2)
    };
    if con_vpn && !crate::vpn::clave_valida(&clave_wg) {
        return Err(error(StatusCode::BAD_REQUEST, "Este código incluye la VPN y la app no mandó su clave: actualiza la app de Crewdeck"));
    }
    let uid = {
        let mut g = CODIGOS.lock().unwrap_or_else(|x| x.into_inner());
        let m = g.get_or_insert_with(HashMap::new);
        match m.remove(&codigo) {
            Some((uid, caduca, _)) if caduca > crate::datos::ahora() => Some(uid),
            _ => None,
        }
    };
    let Some(uid) = uid else {
        crate::api::anotar_fallo(&e, ip);
        return Err(error(StatusCode::FORBIDDEN, "El código no es válido o ya caducó: pide otro en Crewdeck"));
    };
    let u = e.0.datos.usuario(uid).filter(|u| u.rol != "invitado").ok_or_else(|| error(StatusCode::FORBIDDEN, "Ese usuario ya no puede conectar teléfonos"))?;
    let nombre: String = p.nombre.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
    let nombre = if nombre.is_empty() { "Teléfono".to_string() } else { nombre };
    let modelo: String = p.modelo.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
    let token = hex::encode(aleatorio(32));
    let ahora = crate::datos::ahora();
    let id = {
        let c = e.0.datos.c();
        let antes: Option<i64> = c.query_row("SELECT id FROM dispositivos WHERE usuario=?1 AND nombre=?2 AND modelo=?3", params![uid, nombre, modelo], |r| r.get(0)).optional().ok().flatten();
        match antes {
            Some(id) => {
                let _ = c.execute("UPDATE dispositivos SET token_hash=?2, ultima_vez=?3, ultima_ip=?4 WHERE id=?1", params![id, hash(&token), ahora, ip.to_string()]);
                id
            }
            None => {
                c.execute(
                    "INSERT INTO dispositivos (usuario,nombre,modelo,token_hash,creado,ultima_vez,ultima_ip) VALUES (?1,?2,?3,?4,?5,?5,?6)",
                    params![uid, nombre, modelo, hash(&token), ahora, ip.to_string()],
                )
                .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
                c.last_insert_rowid()
            }
        }
    };
    // 68b: su par de la VPN. Al volver a conectar el mismo teléfono, el par viejo se quita (la clave es nueva).
    let viejo: Option<i64> = e.0.datos.c().query_row("SELECT vpn FROM dispositivos WHERE id=?1", [id], |r| r.get(0)).ok().flatten();
    if let Some(v) = viejo {
        let _ = crate::vpn::baja_par(&e, v).await;
        let _ = e.0.datos.c().execute("UPDATE dispositivos SET vpn=NULL, permisos='fotos' WHERE id=?1", [id]);
    }
    let mut vpn = Value::Null;
    if con_vpn {
        match crate::vpn::alta_par(&e, &nombre_par(id, &nombre), &clave_wg, false, &u.usuario).await {
            Ok((vid, ip)) => {
                let _ = e.0.datos.c().execute("UPDATE dispositivos SET vpn=?2, permisos='fotos vpn' WHERE id=?1", params![id, vid]);
                vpn = crate::vpn::datos_cliente(&e, &ip).await.unwrap_or_else(|_| json!({ "direccion": format!("{ip}/32"), "ws": "/api/vpn/ws" }));
            }
            Err(x) => {
                // El teléfono queda conectado para las fotos; la VPN se puede reintentar con otro código.
                crate::bitacora::anotar(&e, "sistema", &format!("El teléfono «{nombre}» se conectó, pero no se pudo darle la VPN: {}", x.1), json!({ "dispositivo": id }));
                vpn = json!({ "error": x.1 });
            }
        }
    }
    let con = if con_vpn && vpn.get("error").is_none() { " con VPN" } else { "" };
    crate::bitacora::anotar(&e, "sistema", &format!("{} conectó el teléfono «{nombre}»{con}", u.usuario), json!({ "dispositivo": id }));
    Ok((StatusCode::CREATED, Json(json!({ "token": token, "dispositivo": { "id": id, "nombre": nombre }, "usuario": u.usuario, "ya_subidas": ya_subidas(&e, id), "vpn": vpn }))))
}

#[derive(Deserialize)]
pub struct Quitar {
    #[serde(default)]
    mi_contrasena: String,
}

/// DELETE /api/dispositivos/{id} {mi_contrasena}: el token deja de servir al momento. Las fotos se quedan en la carpeta.
pub async fn quitar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Quitar>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let fila: Option<(i64, String)> = e.0.datos.c().query_row("SELECT usuario,nombre FROM dispositivos WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten();
    let (dueno, nombre) = fila.filter(|(d, _)| *d == u.id || u.rol == "administrador").ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese teléfono no existe"))?;
    crate::api::exigir_contrasena(&e, dir.ip(), u.id, &p.mi_contrasena)?;
    let par: Option<i64> = e.0.datos.c().query_row("SELECT vpn FROM dispositivos WHERE id=?1", [id], |r| r.get(0)).ok().flatten();
    if let Some(v) = par {
        let _ = crate::vpn::baja_par(&e, v).await;
    }
    {
        let c = e.0.datos.c();
        let _ = c.execute("DELETE FROM dispositivos WHERE id=?1", [id]);
        let _ = c.execute("DELETE FROM fotos_subidas WHERE dispositivo=?1", [id]);
    }
    if let Ok(l) = std::fs::read_dir(dir_parciales(&e)) {
        for x in l.flatten().filter(|x| x.file_name().to_string_lossy().starts_with(&format!("{id}-"))) {
            let _ = std::fs::remove_file(x.path());
        }
    }
    crate::monitoreo::aviso_externo(&e, 0, "", &format!("telefono:{id}"), false, "", &format!("se quitó el teléfono «{nombre}»"));
    let quien = if dueno == u.id { String::new() } else { " (de otro usuario)".into() };
    crate::bitacora::anotar(&e, "sistema", &format!("{} quitó el teléfono «{nombre}»{quien}", u.usuario), json!({}));
    Ok(Json(json!({ "id": id, "quitado": true })))
}

/// Revisión externa, punto 1: al quitar una cuenta, sus teléfonos (y sus pares de la VPN) se dan de baja → nombres.
pub(crate) async fn baja_de_usuario(e: &Estado, uid: i64) -> Vec<String> {
    let filas: Vec<(i64, String, Option<i64>)> = {
        let c = e.0.datos.c();
        let Ok(mut s) = c.prepare("SELECT id,nombre,vpn FROM dispositivos WHERE usuario=?1") else { return vec![] };
        s.query_map([uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|f| f.flatten().collect()).unwrap_or_default()
    };
    for (id, _, vpn) in &filas {
        if let Some(v) = vpn {
            let _ = crate::vpn::baja_par(e, *v).await;
        }
        {
            let c = e.0.datos.c();
            let _ = c.execute("DELETE FROM dispositivos WHERE id=?1", [id]);
            let _ = c.execute("DELETE FROM fotos_subidas WHERE dispositivo=?1", [id]);
        }
        if let Ok(l) = std::fs::read_dir(dir_parciales(e)) {
            for x in l.flatten().filter(|x| x.file_name().to_string_lossy().starts_with(&format!("{id}-"))) {
                let _ = std::fs::remove_file(x.path());
            }
        }
    }
    filas.into_iter().map(|f| f.1).collect()
}

/// Cada hora: un teléfono que ya subió fotos y lleva 7 días sin conectarse abre un aviso; al volver, se cierra.
/// También se borran las subidas abandonadas (`.parcial` de más de 7 días).
pub fn revisar(e: &Estado) {
    purgar_parciales(e);
    let ahora = crate::datos::ahora();
    let filas: Vec<(i64, String, String, i64)> = {
        let c = e.0.datos.c();
        let Ok(mut s) = c.prepare("SELECT d.id,d.nombre,COALESCE(u.usuario,''),COALESCE(d.ultima_vez,d.creado) FROM dispositivos d LEFT JOIN usuarios u ON u.id=d.usuario WHERE d.fotos>0") else { return };
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
    };
    for (id, nombre, usuario, ultima) in filas {
        let atrasado = atrasado(ultima, ahora);
        let texto = format!("el teléfono «{nombre}» de {usuario} lleva {DIAS_AVISO} días sin respaldar fotos");
        crate::monitoreo::aviso_externo(e, 0, &crate::sistema::nombre_equipo(), &format!("telefono:{id}"), atrasado, &texto, &format!("el teléfono «{nombre}» volvió a respaldar"));
    }
}

fn atrasado(ultima: i64, ahora: i64) -> bool {
    ahora - ultima > DIAS_AVISO * 86_400
}

pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            revisar(&e);
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn permisos_en_bases_viejas() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE dispositivos (id INTEGER PRIMARY KEY, usuario INTEGER NOT NULL, nombre TEXT NOT NULL, modelo TEXT NOT NULL DEFAULT '', token_hash TEXT NOT NULL UNIQUE, creado INTEGER NOT NULL, ultima_vez INTEGER, ultima_ip TEXT, fotos INTEGER NOT NULL DEFAULT 0, bytes INTEGER NOT NULL DEFAULT 0, ultima_foto INTEGER); INSERT INTO dispositivos (usuario,nombre,token_hash,creado) VALUES (1,'Viejo','h',0);").unwrap();
        crear_tablas(&c).unwrap();
        crear_tablas(&c).unwrap(); // dos veces no falla
        let (p, v): (String, Option<i64>) = c.query_row("SELECT permisos, vpn FROM dispositivos", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((p.as_str(), v), ("fotos", None));
        assert_eq!(nombre_par(7, "Celular"), "Teléfono 7: Celular");
        assert_eq!(nombre_par(12, &"x".repeat(80)).chars().count(), 40);
    }

    #[test]
    fn codigos_y_nombres() {
        let c = codigo_nuevo();
        assert_eq!(c.len(), 8);
        assert!(c.bytes().all(|b| ALFABETO.contains(&b)));
        assert_eq!(normalizar_codigo(" abcd-2345 "), "ABCD2345");
        assert_eq!(nombre_seguro("IMG_2026:12/21.jpg", 120), "IMG_2026-12-21.jpg");
        assert_eq!(nombre_seguro("..", 60), "_");
        assert_eq!(nombre_seguro("Galaxy S23 ...", 60), "Galaxy S23");
        assert!(direccion_valida("http://192.168.0.10:8080"));
        assert!(direccion_valida("https://crew.casa.com/"));
        for d in ["ftp://x", "http://", "http://a b", "http://x\"y", "javascript:alert(1)", "http://x/<y>"] {
            assert!(!direccion_valida(d), "{d}");
        }
        assert!(id_local_valido("12345") && id_local_valido("media:external:991"));
        for i in ["", "../x", "a/b", "a b", &"x".repeat(65)] {
            assert!(!id_local_valido(i), "{i}");
        }
    }

    #[test]
    fn nombres_libres() {
        let d = std::env::temp_dir().join(format!("crewdeck-libre-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        assert_eq!(libre(&d, "foto.jpg"), d.join("foto.jpg"));
        std::fs::write(d.join("foto.jpg"), b"a").unwrap();
        std::fs::write(d.join("foto (2).jpg"), b"a").unwrap();
        assert_eq!(libre(&d, "foto.jpg"), d.join("foto (3).jpg"));
        std::fs::write(d.join("sin"), b"a").unwrap();
        assert_eq!(libre(&d, "sin"), d.join("sin (2)"));
        std::fs::write(d.join(".oculto"), b"a").unwrap();
        assert_eq!(libre(&d, ".oculto"), d.join(".oculto (2)"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn carpetas_sin_enlaces() {
        let d = std::env::temp_dir().join(format!("crewdeck-segura-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (base, fuera) = (d.join("personal"), d.join("fuera"));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&fuera).unwrap();
        // Normal: crea todo el camino dentro.
        let ok = carpeta_segura(&base, "Fotos del teléfono/Galaxy/2026/12").unwrap();
        assert!(ok.starts_with(base.canonicalize().unwrap()) && ok.is_dir());
        // Un tramo intermedio o el último que sea enlace (aunque apunte dentro o a algo que no existe): no.
        std::os::unix::fs::symlink(&fuera, base.join("Fotos del teléfono/Pixel")).unwrap();
        assert!(carpeta_segura(&base, "Fotos del teléfono/Pixel/2026/12").is_err());
        std::os::unix::fs::symlink(base.join("Fotos del teléfono/Galaxy"), base.join("Recibidos del teléfono")).unwrap();
        assert!(carpeta_segura(&base, "Recibidos del teléfono").is_err());
        std::os::unix::fs::symlink(d.join("no-existe"), base.join("Roto")).unwrap();
        assert!(carpeta_segura(&base, "Roto/x").is_err());
        std::fs::write(base.join("archivo"), b"a").unwrap();
        assert!(carpeta_segura(&base, "archivo/x").is_err());
        assert!(carpeta_segura(&base, "a/../../fuera").is_err());
        assert_eq!(std::fs::read_dir(&fuera).unwrap().count(), 0, "nada se crea fuera");
        // Mover sin pisar: ni un archivo que ya está ni un enlace con ese nombre.
        let dest = base.join("Fotos del teléfono/Galaxy/2026/12");
        std::fs::write(dest.join("foto.jpg"), b"vieja").unwrap();
        std::os::unix::fs::symlink(fuera.join("robada.jpg"), dest.join("foto (2).jpg")).unwrap();
        let o = d.join("o.parcial");
        std::fs::write(&o, b"nueva").unwrap();
        let r = mover_sin_pisar(&o, &dest, "foto.jpg").unwrap();
        assert_eq!(r, dest.join("foto (3).jpg"));
        assert_eq!(std::fs::read(&r).unwrap(), b"nueva");
        assert_eq!(std::fs::read(dest.join("foto.jpg")).unwrap(), b"vieja");
        assert!(!o.exists() && !fuera.join("robada.jpg").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn topes_de_parciales() {
        assert!(dentro_del_tope((0, 0), true, 30 << 30).is_ok(), "un video grande solo, sí");
        assert!(dentro_del_tope((MAX_PARCIALES - 1, 0), true, 10).is_ok());
        assert!(dentro_del_tope((MAX_PARCIALES, 0), true, 10).is_err());
        assert!(dentro_del_tope((MAX_PARCIALES, 0), false, 10).is_ok(), "seguir una que ya estaba, sí");
        assert!(dentro_del_tope((3, 7 << 30), false, 2 << 30).is_err());
        assert!(dentro_del_tope((3, 6 << 30), true, 1 << 30).is_ok());
        assert!(cabe(None, u64::MAX) && cabe(Some(3 << 30), 1 << 30) && !cabe(Some(3 << 30), (1 << 30) + 1));
        let a = Subiendo::tomar(7, "x").expect("la primera");
        assert!(Subiendo::tomar(7, "x").is_none(), "la segunda espera");
        assert!(Subiendo::tomar(7, "y").is_some() && Subiendo::tomar(8, "x").is_some());
        drop(a);
        assert!(Subiendo::tomar(7, "x").is_some(), "al soltarla, otra vez libre");
    }

    #[test]
    fn aviso_a_los_siete_dias() {
        assert!(!atrasado(1000, 1000 + 7 * 86_400));
        assert!(atrasado(1000, 1001 + 7 * 86_400));
    }
}
