//! Etiquetas de archivos y carpetas (ideas de Arke, ene-2027). Cada persona pone las suyas (son privadas): un nombre
//! libre y un color elegido de una paleta fija. Se guardan por fuente y ruta; al renombrar o mover desde Archivos, las
//! etiquetas siguen al archivo. Al pedir una etiqueta se comprueba que cada archivo sigue existiendo (los que ya no,
//! se olvidan).

use crate::api::{error, Estado, R};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::os::unix::fs::MetadataExt;

pub const COLORES: &[&str] = &["rojo", "naranja", "amarillo", "verde", "azul", "morado", "gris"];
const MAX_POR_PERSONA: i64 = 20_000;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS etiquetas_def (
            usuario INTEGER NOT NULL,
            nombre TEXT NOT NULL,
            color TEXT NOT NULL,
            PRIMARY KEY (usuario, nombre)
        );
        CREATE TABLE IF NOT EXISTS etiquetas_archivos (
            usuario INTEGER NOT NULL,
            fuente TEXT NOT NULL,
            ruta TEXT NOT NULL,
            etiqueta TEXT NOT NULL,
            PRIMARY KEY (usuario, fuente, ruta, etiqueta)
        );
        CREATE INDEX IF NOT EXISTS etiquetas_archivos_et ON etiquetas_archivos (usuario, etiqueta);",
    )
}

fn nombre_valido(n: &str) -> bool {
    let n = n.trim();
    !n.is_empty() && n.chars().count() <= 30 && !n.chars().any(char::is_control)
}

/// «/a/b» sin barra final; la raíz no se etiqueta.
fn normal(ruta: &str) -> Option<String> {
    let mut v = vec![];
    for c in ruta.split('/') {
        match c {
            "" | "." => {}
            ".." => return None,
            x => v.push(x),
        }
    }
    (!v.is_empty()).then(|| format!("/{}", v.join("/")))
}

/// Al renombrar o mover dentro de una fuente: las etiquetas de `de` (y de lo que tenga dentro) pasan a `a`. En las
/// carpetas personales solo las de su dueño (la fuente «personal» es distinta para cada quien).
pub(crate) fn mover_ruta(e: &Estado, usuario: i64, fuente: &str, de: &str, a: &str) {
    mover_en(&e.0.datos.c(), usuario, fuente, de, a);
}

fn mover_en(c: &rusqlite::Connection, usuario: i64, fuente: &str, de: &str, a: &str) {
    let (Some(de), Some(a)) = (normal(de), normal(a)) else { return };
    let solo = if fuente == "personal" { Some(usuario) } else { None };
    let _ = c.execute(
        "UPDATE OR REPLACE etiquetas_archivos SET ruta = ?3 || substr(ruta, length(?2) + 1)
         WHERE fuente = ?1 AND (ruta = ?2 OR substr(ruta, 1, length(?2) + 1) = ?2 || '/') AND (?4 IS NULL OR usuario = ?4)",
        params![fuente, de, a, solo],
    );
}

fn defs(e: &Estado, u: i64) -> Vec<Value> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare(
        "SELECT d.nombre, d.color, (SELECT count(*) FROM etiquetas_archivos a WHERE a.usuario = d.usuario AND a.etiqueta = d.nombre)
         FROM etiquetas_def d WHERE d.usuario = ?1 ORDER BY d.nombre COLLATE NOCASE",
    ) else {
        return vec![];
    };
    q.query_map([u], |r| Ok(json!({ "nombre": r.get::<_, String>(0)?, "color": r.get::<_, String>(1)?, "n": r.get::<_, i64>(2)? })))
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

#[derive(Deserialize)]
pub struct Carpeta {
    #[serde(default)]
    fuente: Option<String>,
    #[serde(default)]
    ruta: Option<String>,
}

/// Con fuente y ruta: las etiquetas de lo que hay en esa carpeta. Siempre: las etiquetas de quien pide, con cuántos.
pub async fn ver(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Carpeta>) -> R<Json<Value>> {
    let u = crate::archivos::quien_pub(&e, &h)?;
    let mut en = serde_json::Map::new();
    if let (Some(f), Some(r)) = (q.fuente.as_deref(), q.ruta.as_deref()) {
        let pre = normal(r).unwrap_or_default();
        let c = e.0.datos.c();
        let mut st = c
            .prepare("SELECT ruta, etiqueta FROM etiquetas_archivos WHERE usuario = ?1 AND fuente = ?2 AND substr(ruta, 1, length(?3) + 1) = ?3 || '/' ORDER BY etiqueta COLLATE NOCASE")
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudieron leer las etiquetas"))?;
        let filas: Vec<(String, String)> = st.query_map(params![u.id, f, pre], |x| Ok((x.get(0)?, x.get(1)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        for (ruta, et) in filas {
            let resto = &ruta[pre.len() + 1..];
            if resto.contains('/') {
                continue; // solo lo de este nivel
            }
            en.entry(resto.to_string()).or_insert_with(|| json!([])).as_array_mut().map(|a| a.push(json!(et)));
        }
    }
    Ok(Json(json!({ "etiquetas": defs(&e, u.id), "en": en, "colores": COLORES })))
}

#[derive(Deserialize)]
pub struct Poner {
    fuente: String,
    rutas: Vec<String>,
    #[serde(default)]
    poner: Vec<String>,
    #[serde(default)]
    quitar: Vec<String>,
    /// Color para las etiquetas nuevas (si no, se elige uno).
    #[serde(default)]
    color: Option<String>,
}

pub async fn poner(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Poner>) -> R<Json<Value>> {
    let u = crate::archivos::quien_pub(&e, &h)?;
    if p.rutas.is_empty() || p.rutas.len() > 2000 {
        return Err(error(StatusCode::BAD_REQUEST, "Indica qué archivos (hasta 2000)"));
    }
    if p.poner.iter().chain(&p.quitar).any(|n| !nombre_valido(n)) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre de etiqueta no válido (hasta 30 letras)"));
    }
    // Que quien pide vea esos archivos (misma comprobación que para abrirlos).
    let mut rutas = vec![];
    for r in &p.rutas {
        crate::archivos::origen_para_copiar(&e, &u, &p.fuente, r, false)?;
        rutas.push(normal(r).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Ruta no válida"))?);
    }
    let mut c = e.0.datos.c();
    let hay: i64 = c.query_row("SELECT count(*) FROM etiquetas_archivos WHERE usuario = ?1", [u.id], |r| r.get(0)).unwrap_or(0);
    if hay + (rutas.len() * p.poner.len()) as i64 > MAX_POR_PERSONA {
        return Err(error(StatusCode::BAD_REQUEST, "Demasiadas etiquetas puestas: quita algunas"));
    }
    let t = c.transaction().map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudieron guardar"))?;
    for n in &p.poner {
        let n = n.trim();
        let existe: bool = t.query_row("SELECT 1 FROM etiquetas_def WHERE usuario = ?1 AND nombre = ?2", params![u.id, n], |_| Ok(true)).unwrap_or(false);
        if !existe {
            let usados: i64 = t.query_row("SELECT count(*) FROM etiquetas_def WHERE usuario = ?1", [u.id], |r| r.get(0)).unwrap_or(0);
            if usados >= 100 {
                return Err(error(StatusCode::BAD_REQUEST, "Hasta 100 etiquetas distintas"));
            }
            let color = p.color.as_deref().filter(|c| COLORES.contains(c)).unwrap_or(COLORES[usados as usize % COLORES.len()]);
            let _ = t.execute("INSERT INTO etiquetas_def (usuario, nombre, color) VALUES (?1, ?2, ?3)", params![u.id, n, color]);
        }
        for r in &rutas {
            let _ = t.execute("INSERT OR IGNORE INTO etiquetas_archivos (usuario, fuente, ruta, etiqueta) VALUES (?1, ?2, ?3, ?4)", params![u.id, p.fuente, r, n]);
        }
    }
    for n in &p.quitar {
        for r in &rutas {
            let _ = t.execute("DELETE FROM etiquetas_archivos WHERE usuario = ?1 AND fuente = ?2 AND ruta = ?3 AND etiqueta = ?4", params![u.id, p.fuente, r, n.trim()]);
        }
    }
    t.commit().map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudieron guardar"))?;
    drop(c);
    Ok(Json(json!({ "etiquetas": defs(&e, u.id) })))
}

#[derive(Deserialize)]
pub struct Cambiar {
    nombre: String,
    #[serde(default)]
    nuevo: Option<String>,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    borrar: bool,
}

/// Renombrar una etiqueta, cambiarle el color o borrarla (se quita de todos los archivos).
pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Cambiar>) -> R<Json<Value>> {
    let u = crate::archivos::quien_pub(&e, &h)?;
    let c = e.0.datos.c();
    let n = p.nombre.trim();
    if p.borrar {
        let _ = c.execute("DELETE FROM etiquetas_archivos WHERE usuario = ?1 AND etiqueta = ?2", params![u.id, n]);
        let _ = c.execute("DELETE FROM etiquetas_def WHERE usuario = ?1 AND nombre = ?2", params![u.id, n]);
    } else {
        if let Some(col) = p.color.as_deref() {
            if !COLORES.contains(&col) {
                return Err(error(StatusCode::BAD_REQUEST, "Color no válido"));
            }
            let _ = c.execute("UPDATE etiquetas_def SET color = ?3 WHERE usuario = ?1 AND nombre = ?2", params![u.id, n, col]);
        }
        if let Some(nuevo) = p.nuevo.as_deref().map(str::trim).filter(|x| *x != n) {
            if !nombre_valido(nuevo) {
                return Err(error(StatusCode::BAD_REQUEST, "Nombre de etiqueta no válido (hasta 30 letras)"));
            }
            let ya: bool = c.query_row("SELECT 1 FROM etiquetas_def WHERE usuario = ?1 AND nombre = ?2", params![u.id, nuevo], |_| Ok(true)).unwrap_or(false);
            if ya {
                return Err(error(StatusCode::CONFLICT, "Ya tienes una etiqueta con ese nombre"));
            }
            let _ = c.execute("UPDATE etiquetas_def SET nombre = ?3 WHERE usuario = ?1 AND nombre = ?2", params![u.id, n, nuevo]);
            let _ = c.execute("UPDATE etiquetas_archivos SET etiqueta = ?3 WHERE usuario = ?1 AND etiqueta = ?2", params![u.id, n, nuevo]);
        }
    }
    drop(c);
    Ok(Json(json!({ "etiquetas": defs(&e, u.id) })))
}

#[derive(Deserialize)]
pub struct Con {
    etiqueta: String,
}

/// Todo lo que lleva una etiqueta, en cualquier fuente que quien pide pueda ver (con tamaño y fecha de ahora).
pub async fn con(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Con>) -> R<Json<Value>> {
    let u = crate::archivos::quien_pub(&e, &h)?;
    let filas: Vec<(String, String)> = {
        let c = e.0.datos.c();
        let mut st = c
            .prepare("SELECT fuente, ruta FROM etiquetas_archivos WHERE usuario = ?1 AND etiqueta = ?2 ORDER BY ruta COLLATE NOCASE LIMIT 5000")
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudieron leer las etiquetas"))?;
        let v = st.query_map(params![u.id, q.etiqueta.trim()], |r| Ok((r.get(0)?, r.get(1)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    let nombres: std::collections::HashMap<String, String> = crate::archivos::nombres_fuentes(&e);
    let (e2, u2) = (e.clone(), u.clone());
    let (res, olvidar) = tokio::task::spawn_blocking(move || {
        let mut res = vec![];
        let mut olvidar = vec![];
        for (f, r) in filas {
            match crate::archivos::origen_para_copiar(&e2, &u2, &f, &r, false) {
                Ok(p) => {
                    let Ok(m) = p.symlink_metadata() else { continue };
                    let nombre = p.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
                    let carpeta = r.rsplit_once('/').map(|x| x.0).filter(|x| !x.is_empty()).unwrap_or("/").to_string();
                    res.push(json!({ "fuente": f, "fuente_nombre": if f == "personal" { "Mi carpeta".to_string() } else { nombres.get(&f).cloned().unwrap_or_else(|| f.clone()) },
                        "carpeta": carpeta, "ruta": r, "nombre": nombre, "tipo": if m.is_dir() { "carpeta" } else { "archivo" },
                        "tam": if m.is_file() { m.len() } else { 0 }, "modificado": m.mtime(), "sensible": m.is_file() && crate::archivos::sensible(&nombre) }));
                }
                Err(x) if x.0 == StatusCode::NOT_FOUND => olvidar.push((f, r)),
                Err(_) => {} // fuente sin montar o sin acceso ahora: se deja
            }
        }
        (res, olvidar)
    })
    .await
    .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer"))?;
    if !olvidar.is_empty() {
        let c = e.0.datos.c();
        for (f, r) in &olvidar {
            let _ = c.execute("DELETE FROM etiquetas_archivos WHERE usuario = ?1 AND fuente = ?2 AND ruta = ?3", params![u.id, f, r]);
        }
    }
    let total = res.len();
    Ok(Json(json!({ "resultados": res, "total": total, "olvidados": olvidar.len() })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn rutas_normales() {
        assert_eq!(normal("/a/b/"), Some("/a/b".into()));
        assert_eq!(normal("a//b"), Some("/a/b".into()));
        assert_eq!(normal("/"), None);
        assert_eq!(normal("/a/../b"), None);
        assert!(nombre_valido("Facturas 2026") && !nombre_valido("  ") && !nombre_valido(&"x".repeat(31)));
    }

    #[test]
    fn mover_lleva_las_etiquetas() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crear_tablas(&c).unwrap();
        for (u, f, r) in [(1, "disco:d", "/Fotos"), (1, "disco:d", "/Fotos/a.jpg"), (2, "disco:d", "/Fotos/a.jpg"), (1, "disco:d", "/Fotos2/b.jpg"), (1, "personal", "/Fotos/x"), (2, "personal", "/Fotos/x")] {
            c.execute("INSERT INTO etiquetas_archivos VALUES (?1, ?2, ?3, 'viaje')", params![u, f, r]).unwrap();
        }
        mover_en(&c, 1, "disco:d", "/Fotos", "/Viajes/Fotos");
        mover_en(&c, 1, "personal", "/Fotos/", "F");
        let mut st = c.prepare("SELECT usuario, fuente, ruta FROM etiquetas_archivos ORDER BY usuario, fuente, ruta").unwrap();
        let v: Vec<(i64, String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect();
        assert_eq!(
            v,
            vec![
                (1, "disco:d".into(), "/Fotos2/b.jpg".into()),
                (1, "disco:d".into(), "/Viajes/Fotos".into()),
                (1, "disco:d".into(), "/Viajes/Fotos/a.jpg".into()),
                (1, "personal".into(), "/F/x".into()),
                (2, "disco:d".into(), "/Viajes/Fotos/a.jpg".into()),
                (2, "personal".into(), "/Fotos/x".into()),
            ]
        );
    }
}
