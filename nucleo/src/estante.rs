//! Estante de Archivos (ideas de Arke, ene-2027): junta archivos de varias carpetas (y fuentes) y los copia o mueve de
//! una vez a otra, en segundo plano. Cada trabajo lleva su progreso por elemento y se puede pausar, seguir o cancelar.
//! Se copia a un nombre temporal y se renombra al terminar cada archivo; nunca se pisa nada (si el nombre existe, va
//! como «nombre (2).ext»). Al mover dentro del mismo disco se renombra (instantáneo); entre discos, se copia y el
//! original se borra solo si la copia salió entera. (Las migraciones entre nubes con comprobación son `copias.rs`.)

use crate::api::{error, Estado, R};
use axum::extract::{Path as Ruta, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SEGUIR: u8 = 0;
const PAUSAR: u8 = 1;
const CANCELAR: u8 = 2;
const MAX_ELEMENTOS: usize = 2000;
const MAX_TRABAJOS: usize = 40;

struct Elemento {
    nombre: String,
    origen: PathBuf,
    tam: u64,
    estado: &'static str,
    error: Option<String>,
    como: Option<String>,
}

struct Info {
    estado: &'static str,
    elementos: Vec<Elemento>,
    actual: Option<usize>,
    fin: Option<i64>,
}

struct Trabajo {
    id: u64,
    usuario: i64,
    nombre_usuario: String,
    mover: bool,
    fuente_destino: String,
    ruta_destino: String,
    total: u64,
    creado: i64,
    hechos: AtomicU64,
    control: AtomicU8,
    info: Mutex<Info>,
}

fn trabajos() -> &'static Mutex<Vec<Arc<Trabajo>>> {
    static T: Mutex<Vec<Arc<Trabajo>>> = Mutex::new(Vec::new());
    &T
}

fn legible(b: u64) -> String {
    let g = b as f64 / (1u64 << 30) as f64;
    if g >= 1.0 {
        format!("{g:.1} GB")
    } else {
        format!("{:.0} MB", (b as f64 / (1u64 << 20) as f64).ceil())
    }
}

fn vista(t: &Trabajo) -> Value {
    let i = t.info.lock().unwrap_or_else(|e| e.into_inner());
    let pausado = t.control.load(Ordering::Relaxed) == PAUSAR && i.estado == "copiando";
    json!({
        "id": t.id, "mover": t.mover, "fuente_destino": t.fuente_destino, "ruta_destino": t.ruta_destino,
        "estado": if pausado { "pausado" } else { i.estado }, "total": t.total, "hechos": t.hechos.load(Ordering::Relaxed),
        "creado": t.creado, "fin": i.fin,
        "actual": i.actual.and_then(|n| i.elementos.get(n)).map(|x| x.nombre.clone()),
        "elementos": i.elementos.iter().map(|x| json!({ "nombre": x.nombre, "tam": x.tam, "estado": x.estado, "error": x.error, "como": x.como })).collect::<Vec<_>>(),
    })
}

/// «foto.jpg» → «foto (2).jpg», «foto (3).jpg»… hasta uno libre.
pub(crate) fn nombre_libre(dir: &Path, nombre: &str) -> PathBuf {
    let p = dir.join(nombre);
    if p.symlink_metadata().is_err() {
        return p;
    }
    let (base, ext) = match nombre.rfind('.') {
        Some(i) if i > 0 => (&nombre[..i], &nombre[i..]),
        _ => (nombre, ""),
    };
    (2..10_000).map(|n| dir.join(format!("{base} ({n}){ext}"))).find(|p| p.symlink_metadata().is_err()).unwrap_or_else(|| dir.join(format!("{base} ({}){ext}", crate::datos::ahora())))
}

fn esperar_turno(t: &Trabajo) -> bool {
    loop {
        match t.control.load(Ordering::Relaxed) {
            SEGUIR => return true,
            CANCELAR => return false,
            _ => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

/// Copia un archivo a trozos (así se puede pausar o cancelar a medias), a un temporal que se renombra al final.
fn copiar_archivo(t: &Trabajo, de: &Path, a: &Path) -> Result<(), String> {
    let m = de.metadata().map_err(|_| "no se pudo leer".to_string())?;
    let dir = a.parent().ok_or("destino raro")?;
    let mut b = [0u8; 6];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut b);
    let tmp = dir.join(format!(".copiando-{}", hex::encode(b)));
    let r = (|| -> Result<(), String> {
        let mut f = std::fs::File::open(de).map_err(|_| "no se pudo leer".to_string())?;
        let mut g = std::fs::File::create(&tmp).map_err(|_| "no se puede escribir en el destino".to_string())?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            if !esperar_turno(t) {
                return Err("cancelado".into());
            }
            let n = f.read(&mut buf).map_err(|_| "error al leer".to_string())?;
            if n == 0 {
                break;
            }
            g.write_all(&buf[..n]).map_err(|_| "error al escribir (¿disco lleno?)".to_string())?;
            t.hechos.fetch_add(n as u64, Ordering::Relaxed);
        }
        g.flush().map_err(|_| "error al escribir".to_string())?;
        let _ = g.set_permissions(m.permissions());
        if let Ok(fecha) = m.modified() {
            let _ = g.set_modified(fecha);
        }
        drop(g);
        if a.symlink_metadata().is_ok() {
            return Err("apareció otro con ese nombre".into());
        }
        std::fs::rename(&tmp, a).map_err(|_| "no se pudo terminar".to_string())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// Copia un elemento entero (archivo, carpeta con todo lo de dentro, o enlace simbólico tal cual).
fn copiar(t: &Trabajo, de: &Path, a: &Path) -> Result<(), String> {
    let m = de.symlink_metadata().map_err(|_| "ya no existe".to_string())?;
    if m.file_type().is_symlink() {
        let l = std::fs::read_link(de).map_err(|_| "no se pudo leer el enlace".to_string())?;
        return std::os::unix::fs::symlink(l, a).map_err(|_| "no se pudo crear el enlace".to_string());
    }
    if m.is_file() {
        return copiar_archivo(t, de, a);
    }
    if !m.is_dir() {
        return Ok(()); // tuberías, sockets, dispositivos: no se copian
    }
    std::fs::create_dir(a).map_err(|_| "no se puede crear la carpeta en el destino".to_string())?;
    let mut hijos: Vec<_> = std::fs::read_dir(de).map_err(|_| "no se pudo leer la carpeta".to_string())?.flatten().collect();
    hijos.sort_by_key(|x| x.file_name());
    for x in hijos {
        copiar(t, &x.path(), &a.join(x.file_name()))?;
    }
    let _ = std::fs::set_permissions(a, m.permissions());
    Ok(())
}

fn borrar(p: &Path) -> std::io::Result<()> {
    if p.symlink_metadata()?.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

fn poner(t: &Trabajo, i: usize, estado: &'static str, error: Option<String>, como: Option<String>) {
    let mut info = t.info.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(x) = info.elementos.get_mut(i) {
        x.estado = estado;
        x.error = error;
        if como.is_some() {
            x.como = como;
        }
    }
}

fn trabajar(t: &Trabajo, dir: &Path) -> (usize, usize) {
    let n = t.info.lock().unwrap_or_else(|e| e.into_inner()).elementos.len();
    let dev_destino = dir.metadata().map(|m| m.dev()).ok();
    let (mut bien, mut mal) = (0, 0);
    for i in 0..n {
        if !esperar_turno(t) {
            break;
        }
        let (nombre, origen, tam) = {
            let mut info = t.info.lock().unwrap_or_else(|e| e.into_inner());
            info.actual = Some(i);
            let x = &mut info.elementos[i];
            x.estado = "copiando";
            (x.nombre.clone(), x.origen.clone(), x.tam)
        };
        let destino = nombre_libre(dir, &nombre);
        let como = destino.file_name().map(|x| x.to_string_lossy().to_string()).filter(|x| *x != nombre);
        if destino.starts_with(&origen) {
            poner(t, i, "error", Some("no se puede copiar una carpeta dentro de sí misma".into()), None);
            mal += 1;
            continue;
        }
        let mismo_disco = t.mover && origen.symlink_metadata().map(|m| Some(m.dev()) == dev_destino).unwrap_or(false);
        let r = if mismo_disco {
            std::fs::rename(&origen, &destino)
                .map(|_| {
                    t.hechos.fetch_add(tam, Ordering::Relaxed);
                })
                .map_err(|_| "no se pudo mover".to_string())
        } else {
            let antes = t.hechos.load(Ordering::Relaxed);
            let r = copiar(t, &origen, &destino);
            if r.is_err() {
                // Lo que quedó a medias de este elemento es nuestro (nombre recién elegido): se quita.
                let _ = borrar(&destino);
            } else {
                // Cuadra el progreso con el tamaño medido al empezar (pudo cambiar mientras tanto).
                let hecho = t.hechos.load(Ordering::Relaxed) - antes;
                if hecho < tam {
                    t.hechos.fetch_add(tam - hecho, Ordering::Relaxed);
                }
            }
            r.and_then(|_| if t.mover { borrar(&origen).map_err(|_| "se copió, pero no se pudo quitar el original".to_string()) } else { Ok(()) })
        };
        match r {
            Ok(()) => {
                bien += 1;
                poner(t, i, "hecho", None, como);
            }
            Err(m) if m == "cancelado" => {
                poner(t, i, "cancelado", None, None);
                break;
            }
            Err(m) => {
                mal += 1;
                poner(t, i, "error", Some(m), None);
            }
        }
    }
    let cancelado = t.control.load(Ordering::Relaxed) == CANCELAR;
    let mut info = t.info.lock().unwrap_or_else(|e| e.into_inner());
    for x in info.elementos.iter_mut().filter(|x| x.estado == "pendiente" || x.estado == "copiando") {
        x.estado = "cancelado";
    }
    info.actual = None;
    info.fin = Some(crate::datos::ahora());
    info.estado = if cancelado { "cancelado" } else if mal > 0 { "con_errores" } else { "hecho" };
    (bien, mal)
}

#[derive(Deserialize)]
pub struct Sitio {
    fuente: String,
    #[serde(default)]
    ruta: String,
}

#[derive(Deserialize)]
pub struct Pedido {
    origenes: Vec<Sitio>,
    destino: Sitio,
    #[serde(default)]
    mover: bool,
}

pub async fn crear(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Pedido>) -> R<(StatusCode, Json<Value>)> {
    let u = crate::archivos::quien_pub(&e, &h)?;
    if p.origenes.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "No hay nada que copiar"));
    }
    if p.origenes.len() > MAX_ELEMENTOS {
        return Err(error(StatusCode::BAD_REQUEST, "Demasiados elementos de una vez (hasta 2000)"));
    }
    let (base_dest, dir) = crate::archivos::carpeta_para_escribir(&e, &u, &p.destino.fuente, &p.destino.ruta)?;
    let mut elementos = vec![];
    let mut vistos = std::collections::HashSet::new();
    for o in &p.origenes {
        let x = crate::archivos::origen_para_copiar(&e, &u, &o.fuente, &o.ruta, p.mover)?;
        if dir.starts_with(&x) {
            return Err(error(StatusCode::BAD_REQUEST, "No se puede copiar una carpeta dentro de sí misma"));
        }
        if p.mover && x.parent() == Some(dir.as_path()) {
            continue; // ya está ahí
        }
        if !vistos.insert(x.clone()) {
            continue;
        }
        let nombre = x.file_name().map(|n| n.to_string_lossy().to_string()).ok_or_else(|| error(StatusCode::BAD_REQUEST, "No se puede copiar una fuente entera"))?;
        elementos.push(Elemento { nombre, origen: x, tam: 0, estado: "pendiente", error: None, como: None });
    }
    if elementos.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "Ya están todos en esta carpeta"));
    }
    // Tamaños (y sitio en el destino) antes de empezar.
    let rutas: Vec<PathBuf> = elementos.iter().map(|x| x.origen.clone()).collect();
    let tams = tokio::task::spawn_blocking(move || {
        rutas
            .iter()
            .map(|r| match r.symlink_metadata() {
                Ok(m) if m.is_dir() => crate::archivos::tamano_carpeta(r),
                Ok(m) if m.is_file() => m.len(),
                _ => 0,
            })
            .collect::<Vec<u64>>()
    })
    .await
    .unwrap_or_default();
    let dev = dir.metadata().map(|m| m.dev()).ok();
    let mut hace_falta = 0u64;
    for (x, t) in elementos.iter_mut().zip(tams) {
        x.tam = t;
        let mismo = p.mover && x.origen.symlink_metadata().map(|m| Some(m.dev()) == dev).unwrap_or(false);
        if !mismo {
            hace_falta = hace_falta.saturating_add(t);
        }
    }
    let personal = (p.destino.fuente == "personal").then_some(base_dest.as_path());
    let limite = crate::archivos::limite_subida(&e, &u, personal, &dir).await;
    if hace_falta > limite {
        return Err(error(StatusCode::INSUFFICIENT_STORAGE, &format!("No cabe: hacen falta {} y quedan {} (se deja siempre un margen libre, o se pasó la cuota de tu carpeta)", legible(hace_falta), legible(limite))));
    }
    let total = elementos.iter().map(|x| x.tam).sum();
    static N: AtomicU64 = AtomicU64::new(1);
    let id = N.fetch_add(1, Ordering::Relaxed);
    let t = Arc::new(Trabajo {
        id,
        usuario: u.id,
        nombre_usuario: u.usuario.clone(),
        mover: p.mover,
        fuente_destino: p.destino.fuente.clone(),
        ruta_destino: if p.destino.ruta.is_empty() { "/".into() } else { p.destino.ruta.clone() },
        total,
        creado: crate::datos::ahora(),
        hechos: AtomicU64::new(0),
        control: AtomicU8::new(SEGUIR),
        info: Mutex::new(Info { estado: "copiando", elementos, actual: None, fin: None }),
    });
    {
        let mut l = trabajos().lock().unwrap_or_else(|e| e.into_inner());
        while l.len() >= MAX_TRABAJOS {
            // Se olvidan los terminados más viejos.
            let Some(i) = l.iter().position(|t| t.info.lock().map(|i| i.fin.is_some()).unwrap_or(true)) else {
                return Err(error(StatusCode::TOO_MANY_REQUESTS, "Hay demasiadas copias en marcha: espera a que acaben algunas"));
            };
            l.remove(i);
        }
        l.push(t.clone());
    }
    let (e2, t2) = (e.clone(), t.clone());
    std::thread::Builder::new()
        .name(format!("estante-{id}"))
        .spawn(move || {
            let (bien, mal) = trabajar(&t2, &dir);
            let cancelado = t2.control.load(Ordering::Relaxed) == CANCELAR;
            let verbo = if t2.mover { "movió" } else { "copió" };
            crate::bitacora::anotar(
                &e2,
                "sistema",
                &format!(
                    "{} {verbo} {bien} elemento{} a {}:{}{}{}",
                    t2.nombre_usuario,
                    if bien == 1 { "" } else { "s" },
                    t2.fuente_destino,
                    t2.ruta_destino,
                    if mal > 0 { format!(" ({mal} con error)") } else { String::new() },
                    if cancelado { " (cancelado)" } else { "" }
                ),
                json!({ "ruta": "archivos" }),
            );
        })
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo empezar la copia"))?;
    Ok((StatusCode::ACCEPTED, Json(vista(&t))))
}

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = crate::archivos::quien_pub(&e, &h)?;
    let l = trabajos().lock().unwrap_or_else(|e| e.into_inner());
    Ok(Json(json!({ "copias": l.iter().filter(|t| t.usuario == u.id).map(|t| vista(t)).collect::<Vec<_>>() })))
}

pub async fn accion(State(e): State<Estado>, h: HeaderMap, Ruta((id, acc)): Ruta<(u64, String)>) -> R<Json<Value>> {
    let u = crate::archivos::quien_pub(&e, &h)?;
    let mut l = trabajos().lock().unwrap_or_else(|e| e.into_inner());
    let i = l.iter().position(|t| t.id == id && t.usuario == u.id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa copia ya no está"))?;
    let t = l[i].clone();
    let terminado = t.info.lock().map(|x| x.fin.is_some()).unwrap_or(true);
    match (acc.as_str(), terminado) {
        ("pausar", false) => t.control.store(PAUSAR, Ordering::Relaxed),
        ("seguir", false) => t.control.store(SEGUIR, Ordering::Relaxed),
        ("cancelar", false) => t.control.store(CANCELAR, Ordering::Relaxed),
        ("quitar", true) => {
            l.remove(i);
            return Ok(Json(json!({ "ok": true })));
        }
        ("pausar" | "seguir" | "cancelar", true) => return Err(error(StatusCode::CONFLICT, "Esa copia ya terminó")),
        ("quitar", false) => return Err(error(StatusCode::CONFLICT, "Primero cancélala o espera a que termine")),
        _ => return Err(error(StatusCode::BAD_REQUEST, "Acción no válida")),
    }
    drop(l);
    Ok(Json(vista(&t)))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn trabajo(mover: bool) -> Trabajo {
        Trabajo {
            id: 1,
            usuario: 1,
            nombre_usuario: "ana".into(),
            mover,
            fuente_destino: String::new(),
            ruta_destino: String::new(),
            total: 0,
            creado: 0,
            hechos: AtomicU64::new(0),
            control: AtomicU8::new(SEGUIR),
            info: Mutex::new(Info { estado: "copiando", elementos: vec![], actual: None, fin: None }),
        }
    }
    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("crewdeck-estante-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn temporales(d: &Path) -> bool {
        std::fs::read_dir(d).unwrap().flatten().any(|x| x.file_name().to_string_lossy().starts_with(".copiando-"))
    }

    #[test]
    fn nombres_libres() {
        let d = dir("nombres");
        assert_eq!(nombre_libre(&d, "foto.jpg"), d.join("foto.jpg"));
        std::fs::write(d.join("foto.jpg"), b"x").unwrap();
        assert_eq!(nombre_libre(&d, "foto.jpg"), d.join("foto (2).jpg"));
        std::fs::write(d.join("foto (2).jpg"), b"x").unwrap();
        assert_eq!(nombre_libre(&d, "foto.jpg"), d.join("foto (3).jpg"));
        std::fs::create_dir(d.join(".oculta")).unwrap();
        assert_eq!(nombre_libre(&d, ".oculta"), d.join(".oculta (2)"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn copia_carpeta_entera_con_fechas_y_cancela_sin_restos() {
        let d = dir("copia");
        std::fs::create_dir_all(d.join("a/sub")).unwrap();
        std::fs::write(d.join("a/uno.txt"), b"hola").unwrap();
        std::fs::write(d.join("a/sub/dos.bin"), vec![7u8; 3 << 20]).unwrap();
        let viejo = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        std::fs::File::options().write(true).open(d.join("a/uno.txt")).unwrap().set_modified(viejo).unwrap();
        std::os::unix::fs::symlink("uno.txt", d.join("a/enlace")).unwrap();
        let t = trabajo(false);
        copiar(&t, &d.join("a"), &d.join("b")).unwrap();
        assert_eq!(std::fs::read(d.join("b/uno.txt")).unwrap(), b"hola");
        assert_eq!(std::fs::read(d.join("b/sub/dos.bin")).unwrap().len(), 3 << 20);
        assert_eq!(std::fs::read_link(d.join("b/enlace")).unwrap(), PathBuf::from("uno.txt"));
        assert_eq!(std::fs::metadata(d.join("b/uno.txt")).unwrap().modified().unwrap(), viejo);
        assert_eq!(t.hechos.load(Ordering::Relaxed), 4 + (3 << 20));
        assert!(!temporales(&d.join("b/sub")));
        let t2 = trabajo(false);
        t2.control.store(CANCELAR, Ordering::Relaxed);
        assert_eq!(copiar_archivo(&t2, &d.join("a/sub/dos.bin"), &d.join("c.bin")).unwrap_err(), "cancelado");
        assert!(!d.join("c.bin").exists() && !temporales(&d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn trabajo_copia_sin_pisar_y_mueve() {
        let d = dir("trabajo");
        std::fs::create_dir_all(d.join("o1")).unwrap();
        std::fs::create_dir_all(d.join("dest")).unwrap();
        std::fs::write(d.join("o1/foto.jpg"), b"nueva").unwrap();
        std::fs::write(d.join("dest/foto.jpg"), b"vieja").unwrap();
        let el = |n: &str, p: PathBuf, tam| Elemento { nombre: n.into(), origen: p, tam, estado: "pendiente", error: None, como: None };
        let t = trabajo(false);
        t.info.lock().unwrap().elementos = vec![el("foto.jpg", d.join("o1/foto.jpg"), 5), el("falta.txt", d.join("o1/falta.txt"), 0)];
        assert_eq!(trabajar(&t, &d.join("dest")), (1, 1));
        assert_eq!(std::fs::read(d.join("dest/foto.jpg")).unwrap(), b"vieja");
        assert_eq!(std::fs::read(d.join("dest/foto (2).jpg")).unwrap(), b"nueva");
        assert!(d.join("o1/foto.jpg").exists());
        let v = vista(&t);
        assert_eq!((v["estado"].as_str(), v["elementos"][0]["como"].as_str(), v["elementos"][1]["estado"].as_str()), (Some("con_errores"), Some("foto (2).jpg"), Some("error")));
        // Mover en el mismo disco: renombra y el original desaparece.
        let m = trabajo(true);
        m.info.lock().unwrap().elementos = vec![el("foto.jpg", d.join("o1/foto.jpg"), 5)];
        assert_eq!(trabajar(&m, &d.join("dest")), (1, 0));
        assert!(!d.join("o1/foto.jpg").exists() && d.join("dest/foto (3).jpg").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
