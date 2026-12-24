//! Personalización (DISENO §5.31, encargo 55a): fondo por usuario e imagen del equipo; idioma por usuario.
//! Las imágenes se comprueban por su firma (JPEG, PNG o WebP; nunca SVG ni HTML) y se guardan en
//! `<datos>/personalizacion/` con permisos 600. Las sirve el núcleo con su tipo y `nosniff`.

use crate::api::{admin, error, usuario_actual, Estado, R};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const FONDOS: [&str; 5] = ["ninguno", "aurora", "dunas", "malla", "propio"];
pub const IDIOMAS: [&str; 2] = ["es", "en"];
const MAX_FONDO: usize = 4 * 1024 * 1024;
const MAX_EQUIPO: usize = 2 * 1024 * 1024;
const EXTS: [&str; 3] = ["jpg", "png", "webp"];

pub fn carpeta(datos: &Path) -> PathBuf {
    datos.join("personalizacion")
}

/// Tipo de imagen por su firma: (extensión, tipo MIME).
pub fn firma(b: &[u8]) -> Option<(&'static str, &'static str)> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("jpg", "image/jpeg"))
    } else if b.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(("png", "image/png"))
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some(("webp", "image/webp"))
    } else {
        None
    }
}

fn mime(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "webp" => "image/webp",
        _ => "image/jpeg",
    }
}

/// El archivo guardado con ese nombre base (sea cual sea su extensión).
fn buscar(datos: &Path, base: &str) -> Option<PathBuf> {
    let d = carpeta(datos);
    EXTS.iter().map(|x| d.join(format!("{base}.{x}"))).find(|p| p.is_file())
}

pub fn validar(b: &[u8], max: usize) -> Result<&'static str, String> {
    if b.is_empty() {
        return Err("No llegó ninguna imagen".into());
    }
    if b.len() > max {
        return Err(format!("La imagen pasa de {} MB: elige una más pequeña", max / (1024 * 1024)));
    }
    firma(b).map(|x| x.0).ok_or_else(|| "Solo se admiten imágenes JPEG, PNG o WebP".into())
}

fn guardar(datos: &Path, base: &str, b: &[u8], max: usize) -> Result<(), String> {
    let ext = validar(b, max)?;
    let d = carpeta(datos);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
    let tmp = d.join(format!(".{base}.nuevo"));
    std::fs::write(&tmp, b).map_err(|e| e.to_string())?;
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    quitar(datos, base);
    std::fs::rename(&tmp, d.join(format!("{base}.{ext}"))).map_err(|e| e.to_string())
}

fn quitar(datos: &Path, base: &str) {
    for x in EXTS {
        let _ = std::fs::remove_file(carpeta(datos).join(format!("{base}.{x}")));
    }
}

/// Versión (fecha de cambio) para que la web no se quede con la imagen de la caché.
fn version(p: &Path) -> i64 {
    std::fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn servir(p: Option<PathBuf>) -> R<Response> {
    let p = p.ok_or_else(|| error(StatusCode::NOT_FOUND, "No hay imagen"))?;
    let b = std::fs::read(&p).map_err(|_| error(StatusCode::NOT_FOUND, "No hay imagen"))?;
    let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("jpg");
    Ok((
        [
            (header::CONTENT_TYPE, mime(ext)),
            (header::CACHE_CONTROL, "private, max-age=86400"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_SECURITY_POLICY, "default-src 'none'"),
        ],
        b,
    )
        .into_response())
}

fn error_400(m: String) -> crate::api::Error {
    error(StatusCode::BAD_REQUEST, &m)
}

/// Lo que se añade a `GET /api/yo`.
pub fn extra_yo(e: &Estado, usuario: i64) -> Value {
    let datos = &e.0.config.datos;
    let fondo = crate::accesos::preferencia(e, usuario, "fondo").and_then(|v| v.as_str().map(String::from)).filter(|f| FONDOS.contains(&f.as_str())).unwrap_or_else(|| "ninguno".into());
    let propio = buscar(datos, &format!("fondo-{usuario}"));
    let fondo = if fondo == "propio" && propio.is_none() { "ninguno".into() } else { fondo };
    let idioma = crate::accesos::preferencia(e, usuario, "idioma")
        .and_then(|v| v.as_str().map(String::from))
        .or_else(|| e.0.datos.ajuste("idioma"))
        .filter(|i| IDIOMAS.contains(&i.as_str()))
        .unwrap_or_else(|| "es".into());
    let eq = buscar(datos, "equipo");
    json!({
        "fondo": fondo,
        "fondo_propio": propio.as_deref().map(version),
        "idioma": idioma,
        "equipo_imagen": eq.as_deref().map(version),
    })
}

/// Valida y guarda `fondo` e `idioma` de `PATCH /api/yo`.
pub fn poner_preferencias(e: &Estado, usuario: i64, fondo: Option<&str>, idioma: Option<&str>) -> R<()> {
    if let Some(f) = fondo {
        if !FONDOS.contains(&f) {
            return Err(error(StatusCode::BAD_REQUEST, "Fondo no válido"));
        }
        if f == "propio" && buscar(&e.0.config.datos, &format!("fondo-{usuario}")).is_none() {
            return Err(error(StatusCode::BAD_REQUEST, "Primero sube tu imagen"));
        }
    }
    if idioma.is_some_and(|i| !IDIOMAS.contains(&i)) {
        return Err(error(StatusCode::BAD_REQUEST, "Idioma no válido"));
    }
    if let Some(f) = fondo {
        crate::accesos::poner_preferencia(e, usuario, "fondo", &json!(f))?;
    }
    if let Some(i) = idioma {
        crate::accesos::poner_preferencia(e, usuario, "idioma", &json!(i))?;
    }
    Ok(())
}

// ---------- API ----------

/// `GET /api/yo/fondo`
pub async fn fondo_ver(State(e): State<Estado>, h: HeaderMap) -> R<Response> {
    let u = usuario_actual(&e, &h)?;
    servir(buscar(&e.0.config.datos, &format!("fondo-{}", u.id)))
}

/// `PUT /api/yo/fondo` (la imagen en bruto): la guarda y la deja elegida.
pub async fn fondo_subir(State(e): State<Estado>, h: HeaderMap, b: Bytes) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    guardar(&e.0.config.datos, &format!("fondo-{}", u.id), &b, MAX_FONDO).map_err(error_400)?;
    crate::accesos::poner_preferencia(&e, u.id, "fondo", &json!("propio"))?;
    Ok(Json(extra_yo(&e, u.id)))
}

/// `DELETE /api/yo/fondo`: quita la imagen propia (y el fondo vuelve a «ninguno» si era ella).
pub async fn fondo_quitar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    quitar(&e.0.config.datos, &format!("fondo-{}", u.id));
    if crate::accesos::preferencia(&e, u.id, "fondo").and_then(|v| v.as_str().map(String::from)).as_deref() == Some("propio") {
        crate::accesos::poner_preferencia(&e, u.id, "fondo", &json!("ninguno"))?;
    }
    Ok(Json(extra_yo(&e, u.id)))
}

/// `GET /api/personalizacion/equipo`
pub async fn equipo_ver(State(e): State<Estado>, h: HeaderMap) -> R<Response> {
    usuario_actual(&e, &h)?;
    servir(buscar(&e.0.config.datos, "equipo"))
}

/// `PUT /api/personalizacion/equipo` (solo administradores)
pub async fn equipo_subir(State(e): State<Estado>, h: HeaderMap, b: Bytes) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    guardar(&e.0.config.datos, "equipo", &b, MAX_EQUIPO).map_err(error_400)?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} cambió la imagen del equipo", yo.usuario), json!({}));
    Ok(Json(extra_yo(&e, yo.id)))
}

/// `DELETE /api/personalizacion/equipo` (solo administradores)
pub async fn equipo_quitar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    quitar(&e.0.config.datos, "equipo");
    Ok(Json(extra_yo(&e, yo.id)))
}

// ---------- Respaldo cifrado ----------

fn nombre_valido(n: &str) -> bool {
    let Some((base, ext)) = n.rsplit_once('.') else { return false };
    EXTS.contains(&ext) && (base == "equipo" || base.strip_prefix("fondo-").is_some_and(|x| !x.is_empty() && x.len() < 12 && x.chars().all(|c| c.is_ascii_digit())))
}

/// Las imágenes en base64, para el respaldo cifrado.
pub fn para_respaldo(datos: &Path) -> Value {
    use base64::Engine;
    let mut m = serde_json::Map::new();
    for x in std::fs::read_dir(carpeta(datos)).into_iter().flatten().flatten() {
        let n = x.file_name().to_string_lossy().to_string();
        if nombre_valido(&n) {
            if let Ok(b) = std::fs::read(x.path()) {
                m.insert(n, json!(base64::engine::general_purpose::STANDARD.encode(b)));
            }
        }
    }
    Value::Object(m)
}

/// Al restaurar: escribe las que no existan, comprobando nombre, tamaño y firma.
pub fn restaurar(datos: &Path, v: &Value) {
    use base64::Engine;
    let Some(m) = v.as_object() else { return };
    for (n, b) in m {
        if !nombre_valido(n) {
            continue;
        }
        let base = n.rsplit_once('.').map(|x| x.0).unwrap_or("");
        if buscar(datos, base).is_some() {
            continue;
        }
        if let Some(b) = b.as_str().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok()) {
            let _ = guardar(datos, base, &b, MAX_FONDO);
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn firmas() {
        assert_eq!(firma(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]).map(|x| x.0), Some("jpg"));
        assert_eq!(firma(b"\x89PNG\r\n\x1a\n....").map(|x| x.0), Some("png"));
        assert_eq!(firma(b"RIFF\x10\0\0\0WEBPVP8 ").map(|x| x.0), Some("webp"));
        assert!(firma(b"<svg xmlns=\"http://www.w3.org/2000/svg\">").is_none());
        assert!(firma(b"<!DOCTYPE html><script>").is_none());
        assert!(firma(b"GIF89a").is_none());
        assert!(validar(b"", 10).is_err());
        assert!(validar(&[0xFF, 0xD8, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0], 10).is_err(), "demasiado grande");
    }

    #[test]
    fn nombres_del_respaldo() {
        assert!(nombre_valido("equipo.png") && nombre_valido("fondo-12.webp"));
        assert!(!nombre_valido("fondo-.png") && !nombre_valido("../equipo.png") && !nombre_valido("equipo.svg") && !nombre_valido("fondo-1a.jpg"));
    }

    #[test]
    fn guardar_y_restaurar() {
        let d = std::env::temp_dir().join(format!("crewdeck-perso-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let png = b"\x89PNG\r\n\x1a\nresto".to_vec();
        guardar(&d, "equipo", &png, MAX_EQUIPO).unwrap();
        let jpg = vec![0xFF, 0xD8, 0xFF, 1, 2, 3];
        guardar(&d, "equipo", &jpg, MAX_EQUIPO).unwrap();
        assert!(buscar(&d, "equipo").unwrap().ends_with("equipo.jpg"), "la nueva reemplaza a la otra extensión");
        assert!(!carpeta(&d).join("equipo.png").exists());
        let r = para_respaldo(&d);
        let d2 = d.join("otro");
        restaurar(&d2, &r);
        assert_eq!(std::fs::read(buscar(&d2, "equipo").unwrap()).unwrap(), jpg);
        restaurar(&d2, &json!({ "fondo-3.png": "PHN2Zz4=" }));
        assert!(buscar(&d2, "fondo-3").is_none(), "un SVG en base64 no se restaura");
        let _ = std::fs::remove_dir_all(&d);
    }
}
