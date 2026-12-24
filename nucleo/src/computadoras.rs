//! Respaldo de computadoras (DISENO §5.28, encargo 54).
//! Una carpeta compartida por SMB con uso `timemachine` (Mac) o `computadoras` (Windows y Linux) recibe los respaldos
//! que hacen las propias computadoras. Aquí solo se mira qué hay: qué computadoras se respaldan, cuánto ocupan y cuándo
//! fue la última vez. Se anota en el historial de Respaldos y se avisa si una deja de respaldarse. No se borra nada.
//! Todo lo lee el núcleo (los archivos los escribe Samba como el usuario crewdeck): no hace falta el ayudante.

use crate::api::{admin, Estado, R};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

/// Cada cuánto se revisan las carpetas.
const CADA: Duration = Duration::from_secs(15 * 60);
/// Tope de archivos por revisión (un sparsebundle de 2 TB tiene ~250 000 bandas de 8 MB).
const TOPE: usize = 2_000_000;
/// Como mucho una línea de historial por computadora en este tiempo (un respaldo largo se ve en varias revisiones).
const ENTRE_LINEAS: i64 = 30 * 60;
const PAPELERA: &str = ".papelera-crewdeck";

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS computadoras (
            carpeta INTEGER NOT NULL, clave TEXT NOT NULL, nombre TEXT NOT NULL, tipo TEXT NOT NULL,
            tam INTEGER NOT NULL DEFAULT 0, ultimo INTEGER NOT NULL DEFAULT 0, visto INTEGER NOT NULL,
            PRIMARY KEY (carpeta, clave));
         CREATE TABLE IF NOT EXISTS computadoras_historial (
            id INTEGER PRIMARY KEY, carpeta INTEGER NOT NULL, carpeta_nombre TEXT NOT NULL, clave TEXT NOT NULL,
            nombre TEXT NOT NULL, tipo TEXT NOT NULL, fecha INTEGER NOT NULL, tam INTEGER NOT NULL DEFAULT 0);
         CREATE INDEX IF NOT EXISTS computadoras_historial_fecha ON computadoras_historial(fecha);",
    )
}

// ---------- Detección (sin base de datos: la prueban las pruebas del núcleo) ----------

#[derive(Debug, Clone, PartialEq)]
pub struct Hallada {
    pub clave: String,
    pub nombre: String,
    /// `mac`, `windows`, `linux`, `restic` u `otro`.
    pub tipo: &'static str,
    pub tam: u64,
    pub ultimo: i64,
}

fn mtime(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Tamaño y fecha del archivo más reciente bajo `dir` (sin seguir enlaces). `cuenta` lleva el tope entre llamadas.
fn medir(dir: &Path, cuenta: &mut usize) -> (u64, i64) {
    let (mut tam, mut ultimo) = (0u64, 0i64);
    let mut pila = vec![dir.to_path_buf()];
    while let Some(d) = pila.pop() {
        let Ok(l) = std::fs::read_dir(&d) else { continue };
        for x in l.flatten() {
            *cuenta += 1;
            if *cuenta > TOPE {
                return (tam, ultimo);
            }
            let Ok(m) = std::fs::symlink_metadata(x.path()) else { continue };
            if m.is_dir() {
                pila.push(x.path());
            } else if m.is_file() {
                tam += m.len();
                ultimo = ultimo.max(mtime(&m));
            }
        }
    }
    (tam, ultimo)
}

fn subcarpetas(d: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(d)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|x| x.file_type().is_ok_and(|t| t.is_dir()))
        .map(|x| x.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.'))
        .collect();
    v.sort();
    v
}

fn hay_duplicity(d: &Path) -> bool {
    std::fs::read_dir(d).into_iter().flatten().flatten().any(|x| x.file_name().to_string_lossy().starts_with("duplicity-"))
}

fn es_restic(d: &Path) -> bool {
    d.join("config").is_file() && d.join("data").is_dir() && d.join("snapshots").is_dir()
}

fn es_historial_windows(d: &Path) -> bool {
    d.join("Configuration").is_dir() || d.join("Data").is_dir()
}

/// Qué computadoras se respaldan en `raiz`.
pub fn detectar(raiz: &Path) -> Vec<Hallada> {
    let mut v = vec![];
    let mut cuenta = 0usize;
    // Déjà Dup apuntando a la raíz de la carpeta: sus archivos sueltos cuentan como una computadora.
    if hay_duplicity(raiz) {
        let (mut tam, mut ultimo) = (0, 0);
        for x in std::fs::read_dir(raiz).into_iter().flatten().flatten() {
            if x.file_name().to_string_lossy().starts_with("duplicity-") {
                if let Ok(m) = x.metadata() {
                    tam += m.len();
                    ultimo = ultimo.max(mtime(&m));
                }
            }
        }
        v.push(Hallada { clave: String::new(), nombre: "Déjà Dup".into(), tipo: "linux", tam, ultimo });
    }
    for n in subcarpetas(raiz) {
        if n == PAPELERA {
            continue;
        }
        let p = raiz.join(&n);
        let bundle = [".sparsebundle", ".backupbundle"].iter().find_map(|s| n.strip_suffix(s));
        if let Some(nombre) = bundle {
            let (tam, ultimo) = medir(&p, &mut cuenta);
            v.push(Hallada { clave: n.clone(), nombre: nombre.to_string(), tipo: "mac", tam, ultimo });
            continue;
        }
        if es_restic(&p) || hay_duplicity(&p) {
            let (tam, ultimo) = medir(&p, &mut cuenta);
            v.push(Hallada { clave: n.clone(), nombre: n.clone(), tipo: if es_restic(&p) { "restic" } else { "linux" }, tam, ultimo });
            continue;
        }
        // Historial de archivos de Windows: <usuario>/<EQUIPO>/{Configuration,Data}.
        let win: Vec<String> = subcarpetas(&p).into_iter().filter(|s| es_historial_windows(&p.join(s))).collect();
        if !win.is_empty() {
            for s in win {
                let (tam, ultimo) = medir(&p.join(&s), &mut cuenta);
                v.push(Hallada { clave: format!("{n}/{s}"), nombre: format!("{s} ({n})"), tipo: "windows", tam, ultimo });
            }
            continue;
        }
        let (tam, ultimo) = medir(&p, &mut cuenta);
        v.push(Hallada { clave: n.clone(), nombre: n, tipo: "otro", tam, ultimo });
    }
    v
}

// ---------- Revisión (base de datos, historial y avisos) ----------

/// Carpetas compartidas con uso de respaldo: (id, nombre, uso, max_gb, aviso_dias, fuente, ruta).
fn carpetas(e: &Estado) -> Vec<Value> {
    crate::smb::todas(e).into_iter().filter(|c| c["uso"].as_str().is_some_and(|u| u != "normal")).collect()
}

fn tipo_aviso(carpeta: i64, clave: &str) -> String {
    format!("computadora:{carpeta}:{clave}")
}

static REVISANDO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Revisa todas las carpetas de respaldo. Las que no están disponibles (disco desmontado) se dejan como estaban.
pub async fn revisar(e: &Estado) {
    let _g = REVISANDO.lock().await;
    let cs = carpetas(e);
    let ids: Vec<i64> = cs.iter().filter_map(|c| c["id"].as_i64()).collect();
    // Lo de carpetas que ya no son de respaldo (o se dejaron de compartir) se olvida.
    let viejas: Vec<i64> = {
        let c = e.0.datos.c();
        let mut q = c.prepare("SELECT DISTINCT carpeta FROM computadoras").expect("sql");
        let v = q.query_map([], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect::<Vec<i64>>()).unwrap_or_default();
        v.into_iter().filter(|x| !ids.contains(x)).collect()
    };
    for v in viejas {
        let _ = e.0.datos.c().execute("DELETE FROM computadoras WHERE carpeta=?1", [v]);
        crate::monitoreo::cerrar_por_prefijo(e, 0, &format!("computadora:{v}:"));
    }
    for c in cs {
        let id = c["id"].as_i64().unwrap_or(0);
        let Ok(raiz) = crate::archivos::ruta_real(e, c["fuente"].as_str().unwrap_or(""), c["ruta"].as_str().unwrap_or("")) else { continue };
        let Ok(halladas) = tokio::task::spawn_blocking(move || detectar(&raiz)).await else { continue };
        guardar(e, id, c["nombre"].as_str().unwrap_or(""), c["aviso_dias"].as_i64().unwrap_or(7), &halladas);
    }
    let _ = e.0.datos.poner_ajuste("computadoras_revisado", &crate::datos::ahora().to_string());
}

fn guardar(e: &Estado, carpeta: i64, carpeta_nombre: &str, aviso_dias: i64, halladas: &[Hallada]) {
    let ahora = crate::datos::ahora();
    let mut lineas = vec![];
    let quitadas: Vec<String> = {
        let c = e.0.datos.c();
        for h in halladas {
            let ultima_linea: Option<i64> = c
                .query_row("SELECT MAX(fecha) FROM computadoras_historial WHERE carpeta=?1 AND clave=?2", params![carpeta, h.clave], |r| r.get(0))
                .optional()
                .ok()
                .flatten()
                .flatten();
            let _ = c.execute(
                "INSERT INTO computadoras (carpeta,clave,nombre,tipo,tam,ultimo,visto) VALUES (?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(carpeta,clave) DO UPDATE SET nombre=?3, tipo=?4, tam=?5, ultimo=?6, visto=?7",
                params![carpeta, h.clave, h.nombre, h.tipo, h.tam as i64, h.ultimo, ahora],
            );
            if h.ultimo > 0 && ultima_linea.is_none_or(|f| h.ultimo > f + ENTRE_LINEAS) {
                let _ = c.execute(
                    "INSERT INTO computadoras_historial (carpeta,carpeta_nombre,clave,nombre,tipo,fecha,tam) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                    params![carpeta, carpeta_nombre, h.clave, h.nombre, h.tipo, h.ultimo, h.tam as i64],
                );
                lineas.push(h.nombre.clone());
            }
        }
        // Las que ya no están en la carpeta se olvidan.
        let mut q = c.prepare("SELECT clave FROM computadoras WHERE carpeta=?1").expect("sql");
        let todas: Vec<String> = q.query_map([carpeta], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        let fuera: Vec<String> = todas.into_iter().filter(|k| !halladas.iter().any(|h| &h.clave == k)).collect();
        for k in &fuera {
            let _ = c.execute("DELETE FROM computadoras WHERE carpeta=?1 AND clave=?2", params![carpeta, k]);
        }
        // Historial acotado: las 2000 líneas más recientes.
        let _ = c.execute("DELETE FROM computadoras_historial WHERE id NOT IN (SELECT id FROM computadoras_historial ORDER BY fecha DESC LIMIT 2000)", []);
        fuera
    };
    for k in quitadas {
        crate::monitoreo::cerrar_por_prefijo(e, 0, &tipo_aviso(carpeta, &k));
    }
    let equipo = crate::sistema::nombre_equipo();
    for h in halladas {
        let atrasada = atrasada(h.ultimo, aviso_dias, ahora);
        let texto = format!("«{}» no se respalda en «{carpeta_nombre}» desde hace {} días", h.nombre, (ahora - h.ultimo).max(0) / 86_400);
        crate::monitoreo::aviso_externo(e, 0, &equipo, &tipo_aviso(carpeta, &h.clave), atrasada, &texto, &format!("«{}» volvió a respaldarse en «{carpeta_nombre}»", h.nombre));
    }
    if !lineas.is_empty() {
        crate::bitacora::anotar(e, "respaldo", &format!("Respaldos de computadoras en «{carpeta_nombre}»: {}", lineas.join(", ")), json!({ "ruta": "respaldos/computadoras" }));
    }
}

fn atrasada(ultimo: i64, aviso_dias: i64, ahora: i64) -> bool {
    aviso_dias > 0 && ultimo > 0 && ahora - ultimo > aviso_dias * 86_400
}

pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            revisar(&e).await;
            tokio::time::sleep(CADA).await;
        }
    });
}

// ---------- API ----------

fn vista(e: &Estado) -> Value {
    let ahora = crate::datos::ahora();
    let filas: Vec<(i64, String, String, String, i64, i64)> = {
        let c = e.0.datos.c();
        let mut q = c.prepare("SELECT carpeta,clave,nombre,tipo,tam,ultimo FROM computadoras ORDER BY nombre COLLATE NOCASE").expect("sql");
        let v = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    let cs: Vec<Value> = carpetas(e)
        .into_iter()
        .map(|c| {
            let id = c["id"].as_i64().unwrap_or(0);
            let dias = c["aviso_dias"].as_i64().unwrap_or(7);
            let real = crate::archivos::ruta_real(e, c["fuente"].as_str().unwrap_or(""), c["ruta"].as_str().unwrap_or(""));
            let (_, libre) = real.as_ref().map(|p| crate::archivos::espacio(p)).unwrap_or((None, None));
            let comps: Vec<Value> = filas
                .iter()
                .filter(|f| f.0 == id)
                .map(|f| json!({ "clave": f.1, "nombre": f.2, "tipo": f.3, "tam": f.4, "ultimo": if f.5 > 0 { json!(f.5) } else { Value::Null }, "atrasada": atrasada(f.5, dias, ahora) }))
                .collect();
            let usado: i64 = filas.iter().filter(|f| f.0 == id).map(|f| f.4).sum();
            json!({
                "id": id, "nombre": c["nombre"], "uso": c["uso"], "max_gb": c["max_gb"], "aviso_dias": dias, "usuarios": c["usuarios"],
                "fuente": c["fuente"], "ruta": c["ruta"], "disponible": real.is_ok(), "usado": usado, "libre": libre, "computadoras": comps,
            })
        })
        .collect();
    let equipo = crate::sistema::nombre_equipo();
    json!({
        "carpetas": cs,
        "direccion": format!("\\\\{equipo}"),
        "direccion_mac": format!("smb://{equipo}.local"),
        "avahi": crate::smb::hay_avahi(),
        "revisado": e.0.datos.ajuste("computadoras_revisado").and_then(|x| x.parse::<i64>().ok()),
    })
}

/// `GET /api/computadoras`
pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    Ok(Json(vista(&e)))
}

/// `POST /api/computadoras/revisar`: revisa ya.
pub async fn revisar_ahora(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    revisar(&e).await;
    Ok(Json(vista(&e)))
}

/// Líneas para `GET /api/respaldos/historial` (las más recientes primero).
pub fn historial(e: &Estado, tope: usize) -> Vec<Value> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT id,carpeta,carpeta_nombre,nombre,tipo,fecha,tam FROM computadoras_historial ORDER BY fecha DESC LIMIT ?1") else { return vec![] };
    let v = q
        .query_map([tope as i64], |r| {
            let fecha: i64 = r.get(5)?;
            Ok(json!({
                "id": format!("c{}", r.get::<_, i64>(0)?), "accion": "computadora", "carpeta": r.get::<_, i64>(1)?, "carpeta_nombre": r.get::<_, String>(2)?,
                "equipo": r.get::<_, String>(3)?, "tipo": r.get::<_, String>(4)?, "empezo": fecha, "termino": fecha, "ok": true, "tam": r.get::<_, i64>(6)?,
            }))
        })
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    v
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn archivo(p: &Path, n: usize) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![b'x'; n]).unwrap();
    }

    #[test]
    fn detecta_cada_tipo() {
        let d = std::env::temp_dir().join(format!("crewdeck-comp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        archivo(&d.join("MacBook de Ana.sparsebundle/bands/0"), 1000);
        archivo(&d.join("MacBook de Ana.sparsebundle/Info.plist"), 10);
        archivo(&d.join("iMac.backupbundle/bands/1"), 500);
        archivo(&d.join("ana/OFICINA/Configuration/Config1.xml"), 20);
        archivo(&d.join("ana/OFICINA/Data/C/Users/ana/doc.txt"), 300);
        archivo(&d.join("ana/PORTATIL/Data/x"), 5);
        archivo(&d.join("laptop-linux/duplicity-full.20261220.vol1.difftar.gpg"), 700);
        archivo(&d.join("servidor/config"), 1);
        archivo(&d.join("servidor/data/00/abc"), 40);
        std::fs::create_dir_all(d.join("servidor/snapshots")).unwrap();
        archivo(&d.join("varios/foto.jpg"), 60);
        archivo(&d.join(".papelera-crewdeck/x"), 9);
        archivo(&d.join(".oculta/x"), 9);
        archivo(&d.join("duplicity-full-signatures.20261220.sigtar.gpg"), 30);
        let mut v = detectar(&d);
        v.sort_by(|a, b| a.clave.cmp(&b.clave));
        let res: Vec<(&str, &str, &str, u64)> = v.iter().map(|h| (h.clave.as_str(), h.nombre.as_str(), h.tipo, h.tam)).collect();
        assert_eq!(
            res,
            vec![
                ("", "Déjà Dup", "linux", 30),
                ("MacBook de Ana.sparsebundle", "MacBook de Ana", "mac", 1010),
                ("ana/OFICINA", "OFICINA (ana)", "windows", 320),
                ("ana/PORTATIL", "PORTATIL (ana)", "windows", 5),
                ("iMac.backupbundle", "iMac", "mac", 500),
                ("laptop-linux", "laptop-linux", "linux", 700),
                ("servidor", "servidor", "restic", 41),
                ("varios", "varios", "otro", 60),
            ]
        );
        assert!(v.iter().all(|h| h.ultimo > 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cuando_avisar() {
        let ahora = 1_000_000_000;
        assert!(atrasada(ahora - 8 * 86_400, 7, ahora));
        assert!(!atrasada(ahora - 6 * 86_400, 7, ahora));
        assert!(!atrasada(ahora - 80 * 86_400, 0, ahora), "0 = nunca");
        assert!(!atrasada(0, 7, ahora), "sin fecha no se avisa");
    }
}
