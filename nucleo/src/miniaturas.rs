//! Miniaturas de fotos en Archivos (2027-01-01, pedido del proyecto): la cuadrícula y «Fotos por meses» enseñan la foto
//! en pequeño en vez del icono. Se generan en el servidor (crate `image`, Rust puro) y se guardan en
//! `<datos>/miniaturas/<sha256>.jpg`; la clave incluye la ruta real, el tamaño y la fecha del archivo, así que si la
//! foto cambia se genera otra y la vieja se queda hasta la limpieza (se borran las que llevan 60 días sin usarse).
//!
//! - Mismos permisos que descargar: `resolver` con el usuario (fuentes, carpetas vedadas, archivos ocultos).
//! - Solo JPEG, PNG, WebP, GIF y BMP de hasta 60 MB y 12 000 px por lado (una foto enorme o maliciosa no se come la
//!   RAM); nunca SVG. Como mucho 2 a la vez (semáforo): una carpeta con miles de fotos no tumba el equipo.
//! - La respuesta se puede guardar en caché del navegador (`private`, la URL lleva la fecha del archivo).
use crate::api::{error, Estado, R};
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use tokio::sync::Semaphore;

const LADO: u32 = 320;
const MAX_BYTES: u64 = 60 * 1024 * 1024;
const MAX_PX: u32 = 12_000;
const DIAS_SIN_USO: u64 = 60;
static A_LA_VEZ: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(2));

/// Extensiones con miniatura (en minúsculas).
pub(crate) fn admite(nombre: &str) -> bool {
    let n = nombre.to_ascii_lowercase();
    ["jpg", "jpeg", "png", "webp", "gif", "bmp"].iter().any(|x| n.ends_with(&format!(".{x}")))
}

#[derive(Deserialize)]
pub struct Pedido {
    fuente: String,
    ruta: String,
}

fn dir(e: &Estado) -> PathBuf {
    e.0.config.datos.join("miniaturas")
}

fn clave(p: &Path, m: &std::fs::Metadata) -> String {
    let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let mut h = Sha256::new();
    h.update(p.as_os_str().as_encoded_bytes());
    h.update(format!("|{}|{t}|{LADO}", m.len()));
    hex::encode(h.finalize())
}

/// Decodifica y reduce. Devuelve el JPEG (calidad 80) o un mensaje.
fn generar(p: &Path) -> Result<Vec<u8>, String> {
    use image::ImageReader;
    let mut r = ImageReader::open(p).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    let mut lim = image::Limits::default();
    lim.max_image_width = Some(MAX_PX);
    lim.max_image_height = Some(MAX_PX);
    lim.max_alloc = Some(512 * 1024 * 1024);
    r.limits(lim);
    let img = r.decode().map_err(|e| e.to_string())?;
    let mini = img.thumbnail(LADO, LADO).to_rgb8();
    let mut sal = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut sal, 80).encode_image(&mini).map_err(|e| e.to_string())?;
    Ok(sal.into_inner())
}

fn servir(bytes: Vec<u8>) -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/jpeg".to_string()),
            (header::CACHE_CONTROL, "private, max-age=604800".into()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
        ],
        Body::from(bytes),
    )
        .into_response()
}

/// GET /api/archivos/miniatura?fuente=&ruta=
pub async fn ver(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Pedido>) -> Result<Response, crate::api::Error> {
    let p = crate::archivos::ruta_para_leer(&e, &h, &q.fuente, &q.ruta)?;
    let nombre = p.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    if !admite(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese tipo de archivo no tiene miniatura"));
    }
    let m = std::fs::metadata(&p).map_err(|_| error(StatusCode::NOT_FOUND, "No existe"))?;
    if !m.is_file() || m.len() > MAX_BYTES {
        return Err(error(StatusCode::BAD_REQUEST, "Sin miniatura para este archivo"));
    }
    let d = dir(&e);
    let guardada = d.join(format!("{}.jpg", clave(&p, &m)));
    if let Ok(b) = std::fs::read(&guardada) {
        // Marca de uso para la limpieza (la fecha de modificación de la miniatura).
        let _ = std::fs::File::options().append(true).open(&guardada).and_then(|f| f.set_modified(std::time::SystemTime::now()));
        return Ok(servir(b));
    }
    let _turno = A_LA_VEZ.acquire().await.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "Ocupado"))?;
    let origen = p.clone();
    let b = tokio::task::spawn_blocking(move || generar(&origen))
        .await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo generar"))?
        .map_err(|_| error(StatusCode::UNPROCESSABLE_ENTITY, "No se pudo leer la imagen"))?;
    if std::fs::create_dir_all(&d).is_ok() {
        // Auditoría 2027-01-02: un nombre por generación (antes, el del proceso: dos a la vez se pisaban y la miniatura de
        // una foto podía quedar guardada con la clave de otra, y verla quien solo tiene permiso sobre la segunda).
        let tmp = d.join(format!(".{:016x}.tmp", rand::random::<u64>()));
        if std::fs::write(&tmp, &b).is_ok() {
            let _ = std::fs::rename(&tmp, &guardada);
        }
    }
    Ok(servir(b))
}

/// Borra las miniaturas que llevan más de 60 días sin pedirse (cada día).
pub fn limpieza(e: Estado) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
            let d = dir(&e);
            let _ = tokio::task::spawn_blocking(move || {
                let Ok(l) = std::fs::read_dir(&d) else { return };
                let limite = std::time::SystemTime::now() - std::time::Duration::from_secs(DIAS_SIN_USO * 86_400);
                for x in l.flatten() {
                    if x.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < limite) {
                        let _ = std::fs::remove_file(x.path());
                    }
                }
            })
            .await;
            tokio::time::sleep(std::time::Duration::from_secs(18 * 3600)).await;
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn extensiones() {
        assert!(admite("Foto.JPG") && admite("a.webp") && admite("x.png"));
        assert!(!admite("dibujo.svg") && !admite("video.mp4") && !admite("png"));
    }

    #[test]
    fn genera_jpeg_pequeno() {
        let dir = std::env::temp_dir().join(format!("crewdeck-mini-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("grande.png");
        image::RgbImage::from_fn(1200, 800, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])).save(&p).unwrap();
        let b = generar(&p).unwrap();
        let mini = image::load_from_memory(&b).unwrap();
        assert!(mini.width() == LADO && mini.height() <= LADO);
        // Un archivo que no es imagen no revienta: da error.
        let malo = dir.join("malo.png");
        std::fs::write(&malo, b"no soy una imagen").unwrap();
        assert!(generar(&malo).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
