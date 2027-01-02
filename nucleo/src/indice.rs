//! Búsqueda por nombre en todos los discos (ideas de Arke, ene-2027). Un índice en memoria de los nombres de los discos
//! de Crewdeck, las carpetas añadidas y las carpetas personales; se rehace en segundo plano cada 30 minutos (y al
//! pedirlo). No sigue enlaces, no entra en otros discos montados dentro ni en `.git`, `node_modules`, cachés o la
//! papelera. Las nubes, los «otros discos» y el sistema no se indexan. Cada persona solo encuentra lo que ya puede ver
//! en Archivos: los miembros, su carpeta personal; los administradores, además los discos y carpetas (nunca la
//! carpeta personal de otro). El tope de nombres depende de la memoria del equipo (`max_entradas`).

use crate::api::{error, Estado, R};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::RwLock;
use std::time::Duration;

/// Tope de nombres según la memoria del equipo: ~0,5 % de la RAM (unos 110 bytes por nombre), entre 200 000 y 2 millones.
fn max_entradas() -> usize {
    let kb = std::fs::read_to_string("/proc/meminfo").ok().and_then(|t| t.lines().find(|l| l.starts_with("MemTotal:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())).unwrap_or(2 << 20);
    ((kb * 1024 / 200 / 110) as usize).clamp(200_000, 2_000_000)
}
const CADA: Duration = Duration::from_secs(30 * 60);
const NO_ENTRAR: &[&str] = &[".git", "node_modules", ".cache", "__pycache__", ".papelera-crewdeck", "lost+found", ".Trash-1000", "$RECYCLE.BIN", "System Volume Information"];

struct Fuente {
    id: String,
    nombre: String,
    /// Dueño de una carpeta personal (id de usuario); None = fuente compartida (solo administradores).
    dueno: Option<i64>,
}

/// 32 bytes por nombre: los textos van seguidos en `Indice::texto` (el nombre y, si difiere, su clave en minúsculas
/// y sin acentos justo detrás), así no hay una reserva de memoria por cada nombre.
struct Entrada {
    tam: u64,
    off: u32,
    dir: u32,
    modificado: u32,
    fuente: u16,
    largo: u16,
    largo_clave: u16,
    carpeta: bool,
}

#[derive(Default)]
struct Indice {
    fuentes: Vec<Fuente>,
    dirs: Vec<Box<str>>,
    entradas: Vec<Entrada>,
    texto: String,
    cortado: bool,
    hecho: i64,
    tarda_ms: u64,
}

fn indice() -> &'static RwLock<Indice> {
    static I: RwLock<Indice> = RwLock::new(Indice { fuentes: Vec::new(), dirs: Vec::new(), entradas: Vec::new(), texto: String::new(), cortado: false, hecho: 0, tarda_ms: 0 });
    &I
}
impl Indice {
    fn nombre(&self, x: &Entrada) -> &str {
        &self.texto[x.off as usize..x.off as usize + x.largo as usize]
    }
    /// La clave de búsqueda. Si no se guardó aparte (el nombre solo cambia en mayúsculas ASCII), se escribe en `buf`.
    fn clave<'a>(&'a self, x: &Entrada, buf: &'a mut String) -> &'a str {
        if x.largo_clave == 0 {
            buf.clear();
            buf.extend(self.nombre(x).chars().map(|c| c.to_ascii_lowercase()));
            return buf;
        }
        let i = x.off as usize + x.largo as usize;
        &self.texto[i..i + x.largo_clave as usize]
    }
}

static EN_CURSO: AtomicBool = AtomicBool::new(false);
static ULTIMO_PEDIDO: AtomicI64 = AtomicI64::new(0);

/// Minúsculas y sin acentos («Canción Ñandú» → «cancion nandu»).
pub(crate) fn plano(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            x => x,
        })
        .collect()
}

fn recorrer(ix: &mut Indice, f: u16, raiz: &Path, tope: usize, saltar: &Path) {
    let Ok(m) = raiz.metadata() else { return };
    let dev = m.dev();
    let mut pila: Vec<(PathBuf, String)> = vec![(raiz.to_path_buf(), String::new())];
    while let Some((dir, rel)) = pila.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let di = ix.dirs.len() as u32;
        ix.dirs.push(if rel.is_empty() { "/".into() } else { rel.clone().into() });
        for x in rd.flatten() {
            if ix.entradas.len() >= tope {
                ix.cortado = true;
                return;
            }
            let Ok(m) = x.path().symlink_metadata() else { continue };
            let nombre = x.file_name().to_string_lossy().to_string();
            if nombre.len() > u16::MAX as usize || ix.texto.len() > (u32::MAX as usize - 2 * nombre.len()) {
                continue;
            }
            let carpeta = m.is_dir();
            let clave = plano(&nombre);
            let off = ix.texto.len() as u32;
            ix.texto.push_str(&nombre);
            // Solo se guarda aparte si cambia algo más que las mayúsculas ASCII (acentos, ñ, otras letras).
            let largo_clave = if clave != nombre.to_ascii_lowercase() && clave.len() <= u16::MAX as usize {
                ix.texto.push_str(&clave);
                clave.len() as u16
            } else {
                0
            };
            ix.entradas.push(Entrada {
                tam: if m.is_file() { m.len() } else { 0 },
                off,
                dir: di,
                modificado: m.mtime().clamp(0, u32::MAX as i64) as u32,
                fuente: f,
                largo: nombre.len() as u16,
                largo_clave,
                carpeta,
            });
            // La carpeta de datos de Crewdeck (bóveda, base de datos, carpetas personales de todos) no se indexa aunque
            // esté dentro de un disco o de una carpeta añadida (auditoría 2027-01-01).
            if carpeta && m.dev() == dev && !NO_ENTRAR.contains(&nombre.as_str()) && x.path() != saltar {
                pila.push((x.path(), format!("{rel}/{nombre}")));
            }
        }
    }
}

fn f_es_personal(f: &Fuente) -> bool {
    f.dueno.is_some()
}

fn rehacer(e: &Estado) {
    if EN_CURSO.swap(true, Ordering::SeqCst) {
        return;
    }
    let t0 = std::time::Instant::now();
    let mut ix = Indice::default();
    let mut raices = vec![];
    for (id, nombre, raiz) in crate::archivos::fuentes_compartidas(e) {
        raices.push((Fuente { id, nombre, dueno: None }, raiz));
    }
    for (uid, raiz) in crate::archivos::carpetas_personales(e) {
        raices.push((Fuente { id: "personal".into(), nombre: "Mi carpeta".into(), dueno: Some(uid) }, raiz));
    }
    let tope = max_entradas();
    let datos = crate::archivos::dir_datos_real(e);
    for (i, (f, raiz)) in raices.into_iter().enumerate() {
        ix.fuentes.push(f);
        let saltar = if f_es_personal(&ix.fuentes[i]) { PathBuf::new() } else { datos.clone() };
        if saltar != PathBuf::new() && raiz.starts_with(&datos) {
            continue; // una carpeta añadida dentro de los datos de Crewdeck
        }
        recorrer(&mut ix, i as u16, &raiz, tope, &saltar);
        if ix.cortado {
            break;
        }
    }
    ix.entradas.shrink_to_fit();
    ix.dirs.shrink_to_fit();
    ix.texto.shrink_to_fit();
    ix.hecho = crate::datos::ahora();
    ix.tarda_ms = t0.elapsed().as_millis() as u64;
    let viejo = std::mem::replace(&mut *indice().write().unwrap_or_else(|e| e.into_inner()), ix);
    drop(viejo);
    devolver_memoria();
    EN_CURSO.store(false, Ordering::SeqCst);
}

/// El recorrido deja mucha memoria liberada en trozos pequeños que glibc no devuelve sola: se le pide que lo haga.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn devolver_memoria() {
    extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    unsafe {
        malloc_trim(0);
    }
}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn devolver_memoria() {}

/// Primer índice al minuto de arrancar y luego cada 30 minutos, en un hilo aparte.
pub fn al_arrancar(e: Estado) {
    let _ = std::thread::Builder::new().name("indice".into()).spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        loop {
            rehacer(&e);
            std::thread::sleep(CADA);
        }
    });
}

/// Puntuación de una coincidencia (menor = mejor) o None si no están todas las palabras.
fn puntua(clave: &str, q: &str, palabras: &[&str]) -> Option<u8> {
    if !palabras.iter().all(|p| clave.contains(p)) {
        return None;
    }
    let sin_ext = clave.rsplit_once('.').map(|x| x.0).filter(|x| !x.is_empty()).unwrap_or(clave);
    Some(if clave == q || sin_ext == q {
        0
    } else if clave.starts_with(q) {
        1
    } else if clave.contains(q) {
        if clave.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(q)) { 2 } else { 3 }
    } else {
        4
    })
}

#[derive(Deserialize)]
pub struct Pregunta {
    q: String,
    #[serde(default)]
    limite: Option<usize>,
}

pub async fn buscar(State(e): State<Estado>, h: HeaderMap, Query(p): Query<Pregunta>) -> R<Json<Value>> {
    let u = crate::archivos::quien_pub(&e, &h)?;
    let q = plano(p.q.trim());
    if q.chars().count() < 2 {
        return Err(error(StatusCode::BAD_REQUEST, "Escribe al menos dos letras"));
    }
    let limite = p.limite.unwrap_or(200).clamp(1, 500);
    let admin = u.rol == "administrador";
    // Ocultos (algo de la ruta empieza por «.»): solo con el permiso de Archivos; claves (.env, .ssh…), nunca.
    let ver_ocultos = crate::ocultos::lectura(&u);
    let r = tokio::task::spawn_blocking(move || {
        let ix = indice().read().unwrap_or_else(|e| e.into_inner());
        let palabras: Vec<&str> = q.split_whitespace().collect();
        let mut buf = String::with_capacity(256);
        let q1 = q.as_str();
        let vale: Vec<bool> = ix.fuentes.iter().map(|f| match f.dueno { Some(d) => d == u.id, None => admin }).collect();
        let mut hits: Vec<(u8, usize, usize)> = vec![];
        let mut total = 0usize;
        for (i, x) in ix.entradas.iter().enumerate() {
            if !vale[x.fuente as usize] {
                continue;
            }
            {
                let dir = &ix.dirs[x.dir as usize];
                let nombre = ix.nombre(x);
                let oculto = nombre.starts_with('.') || dir.contains("/.");
                if oculto && (!ver_ocultos || crate::ocultos::nombre_vedado(nombre) || dir.split('/').any(crate::ocultos::nombre_vedado)) {
                    continue;
                }
            }
            let clave = ix.clave(x, &mut buf);
            if let Some(s) = puntua(clave, q1, &palabras) {
                total += 1;
                hits.push((s, ix.dirs[x.dir as usize].len(), i));
            }
        }
        hits.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then_with(|| ix.nombre(&ix.entradas[a.2]).cmp(ix.nombre(&ix.entradas[b.2]))));
        let res: Vec<Value> = hits
            .iter()
            .take(limite)
            .map(|&(_, _, i)| {
                let x = &ix.entradas[i];
                let f = &ix.fuentes[x.fuente as usize];
                let dir = &ix.dirs[x.dir as usize];
                let nombre = ix.nombre(x);
                let ruta = if &**dir == "/" { format!("/{nombre}") } else { format!("{dir}/{nombre}") };
                json!({ "fuente": f.id, "fuente_nombre": f.nombre, "carpeta": &**dir, "ruta": ruta, "nombre": nombre,
                    "tipo": if x.carpeta { "carpeta" } else { "archivo" }, "tam": x.tam, "modificado": x.modificado,
                    "sensible": !x.carpeta && crate::archivos::sensible(nombre) })
            })
            .collect();
        json!({ "resultados": res, "total": total, "indexado": ix.hecho, "tarda_ms": ix.tarda_ms, "cortado": ix.cortado, "en_curso": EN_CURSO.load(Ordering::Relaxed) })
    })
    .await
    .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo buscar"))?;
    Ok(Json(r))
}

/// Rehacer el índice ya (como mucho una vez por minuto; el trabajo va en otro hilo).
pub async fn reindexar(State(e): State<Estado>, h: HeaderMap) -> R<(StatusCode, Json<Value>)> {
    crate::archivos::quien_pub(&e, &h)?;
    let ahora = crate::datos::ahora();
    if EN_CURSO.load(Ordering::Relaxed) || ahora - ULTIMO_PEDIDO.load(Ordering::Relaxed) < 60 {
        return Ok((StatusCode::ACCEPTED, Json(json!({ "en_curso": true }))));
    }
    ULTIMO_PEDIDO.store(ahora, Ordering::Relaxed);
    std::thread::spawn(move || rehacer(&e));
    Ok((StatusCode::ACCEPTED, Json(json!({ "en_curso": true }))))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn sin_acentos() {
        assert_eq!(plano("Canción ÑANDÚ.Mp3"), "cancion nandu.mp3");
    }

    #[test]
    fn puntuacion() {
        let p = |c: &str, q: &str| puntua(c, q, &q.split_whitespace().collect::<Vec<_>>());
        assert_eq!(p("factura.pdf", "factura"), Some(0));
        assert_eq!(p("factura 2026.pdf", "factura"), Some(1));
        assert_eq!(p("mi factura.pdf", "factura"), Some(2));
        assert_eq!(p("prefactura.pdf", "factura"), Some(3));
        assert_eq!(p("viaje playa 2026.jpg", "playa viaje"), Some(4));
        assert_eq!(p("viaje.jpg", "playa viaje"), None);
    }

    #[test]
    fn recorre_sin_entrar_donde_no_debe() {
        let d = std::env::temp_dir().join(format!("crewdeck-indice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Fotos/Año 2026")).unwrap();
        std::fs::create_dir_all(d.join("app/node_modules/paquete")).unwrap();
        std::fs::write(d.join("Fotos/Año 2026/Canción.mp3"), b"123").unwrap();
        std::fs::write(d.join("app/node_modules/paquete/index.js"), b"x").unwrap();
        std::os::unix::fs::symlink("/", d.join("raiz")).unwrap();
        let mut ix = Indice::default();
        recorrer(&mut ix, 0, &d, 1000, Path::new(""));
        assert!((200_000..=2_000_000).contains(&max_entradas()));
        let nombres: Vec<&str> = ix.entradas.iter().map(|x| ix.nombre(x)).collect();
        assert!(nombres.contains(&"Canción.mp3") && nombres.contains(&"node_modules") && nombres.contains(&"raiz"));
        assert!(!nombres.contains(&"index.js"), "no entra en node_modules");
        assert!(!nombres.contains(&"etc"), "no sigue enlaces");
        let c = ix.entradas.iter().find(|x| ix.nombre(x) == "Canción.mp3").unwrap();
        let mut b = String::new();
        assert_eq!((ix.clave(c, &mut b), &*ix.dirs[c.dir as usize], c.tam), ("cancion.mp3", "/Fotos/Año 2026", 3));
        assert_eq!(std::mem::size_of::<Entrada>(), 32);
        let sin = ix.entradas.iter().find(|x| ix.nombre(x) == "raiz").unwrap();
        assert_eq!((sin.largo_clave, ix.clave(sin, &mut b)), (0, "raiz"));
        std::fs::write(d.join("LEEME.TXT"), b"x").unwrap();
        let mut ix2 = Indice::default();
        recorrer(&mut ix2, 0, &d, 1000, Path::new(""));
        let m = ix2.entradas.iter().find(|x| ix2.nombre(x) == "LEEME.TXT").unwrap();
        assert_eq!((m.largo_clave, ix2.clave(m, &mut b)), (0, "leeme.txt"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
