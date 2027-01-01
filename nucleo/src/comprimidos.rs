//! Vista previa de comprimidos en Archivos (ideas de Arke, ene-2027): lista lo que hay dentro de un `.zip`, `.tar`,
//! `.tar.gz`/`.tgz` sin extraer nada. Solo lee el índice (zip) o recorre las cabeceras (tar), con tope de entradas
//! y de tiempo, y con los mismos permisos que ver el archivo.

use crate::api::{error, Estado, R};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

const MAX_ENTRADAS: usize = 5000;

#[derive(Debug, PartialEq)]
pub(crate) struct Entrada {
    pub nombre: String,
    pub tam: Option<u64>,
    pub carpeta: bool,
}

fn u16le(b: &[u8], i: usize) -> u64 {
    b.get(i..i + 2).map(|x| u16::from_le_bytes([x[0], x[1]]) as u64).unwrap_or(0)
}
fn u32le(b: &[u8], i: usize) -> u64 {
    b.get(i..i + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]) as u64).unwrap_or(0)
}
fn u64le(b: &[u8], i: usize) -> u64 {
    b.get(i..i + 8).map(|x| u64::from_le_bytes(x.try_into().unwrap_or([0; 8]))).unwrap_or(0)
}

/// Índice de un zip (directorio central), también zip64. Devuelve (entradas, total según el índice).
pub(crate) fn listar_zip<F: Read + Seek>(f: &mut F) -> Result<(Vec<Entrada>, u64), String> {
    let largo = f.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    let cola = largo.min(65_557);
    f.seek(SeekFrom::Start(largo - cola)).map_err(|e| e.to_string())?;
    let mut b = vec![0; cola as usize];
    f.read_exact(&mut b).map_err(|e| e.to_string())?;
    let fin = (0..b.len().saturating_sub(21)).rev().find(|&i| b[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]).ok_or("No es un zip (o está dañado)")?;
    let (mut total, mut tam_cd, mut inicio) = (u16le(&b, fin + 10), u32le(&b, fin + 12), u32le(&b, fin + 16));
    if inicio == 0xFFFF_FFFF || total == 0xFFFF {
        // zip64: el localizador va justo antes.
        let loc = fin.checked_sub(20).filter(|&l| b[l..l + 4] == [0x50, 0x4b, 0x06, 0x07]).ok_or("Zip64 sin localizador")?;
        let pos = u64le(&b, loc + 8);
        f.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        let mut z = [0u8; 56];
        f.read_exact(&mut z).map_err(|e| e.to_string())?;
        if z[..4] != [0x50, 0x4b, 0x06, 0x06] {
            return Err("Zip64 dañado".into());
        }
        (total, tam_cd, inicio) = (u64le(&z, 32), u64le(&z, 40), u64le(&z, 48));
    }
    if tam_cd > 32 * 1024 * 1024 || inicio.saturating_add(tam_cd) > largo {
        return Err("El índice del zip es demasiado grande o está dañado".into());
    }
    f.seek(SeekFrom::Start(inicio)).map_err(|e| e.to_string())?;
    let mut cd = vec![0; tam_cd as usize];
    f.read_exact(&mut cd).map_err(|e| e.to_string())?;
    let (mut v, mut i) = (vec![], 0usize);
    while i + 46 <= cd.len() && v.len() < MAX_ENTRADAS {
        if cd[i..i + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let (mut tam, ln, le, lc) = (u32le(&cd, i + 24), u16le(&cd, i + 28) as usize, u16le(&cd, i + 30) as usize, u16le(&cd, i + 32) as usize);
        let nombre = String::from_utf8_lossy(cd.get(i + 46..i + 46 + ln).unwrap_or_default()).to_string();
        if tam == 0xFFFF_FFFF {
            // Campo extra zip64 (id 1): el primer u64 es el tamaño sin comprimir.
            let extra = cd.get(i + 46 + ln..i + 46 + ln + le).unwrap_or_default();
            let mut j = 0;
            tam = u64::MAX;
            while j + 4 <= extra.len() {
                let (id, l) = (u16le(extra, j), u16le(extra, j + 2) as usize);
                if id == 1 && l >= 8 {
                    tam = u64le(extra, j + 4);
                    break;
                }
                j += 4 + l;
            }
        }
        let carpeta = nombre.ends_with('/');
        v.push(Entrada { nombre: nombre.trim_end_matches('/').to_string(), tam: (!carpeta && tam != u64::MAX).then_some(tam), carpeta });
        i += 46 + ln + le + lc;
    }
    Ok((v, total))
}

/// Cabeceras de un tar (o tar.gz): hay que recorrerlo entero, así que con tope de entradas.
pub(crate) fn listar_tar<L: Read>(r: L) -> Result<(Vec<Entrada>, u64), String> {
    let mut a = tar::Archive::new(r);
    let mut v = vec![];
    let mut total = 0u64;
    for x in a.entries().map_err(|_| "No es un tar (o está dañado)".to_string())? {
        let x = x.map_err(|_| "El tar está dañado o cortado".to_string())?;
        total += 1;
        if v.len() >= MAX_ENTRADAS {
            continue;
        }
        let carpeta = x.header().entry_type().is_dir();
        let nombre = x.path().map(|p| p.to_string_lossy().trim_end_matches('/').to_string()).unwrap_or_default();
        v.push(Entrada { nombre, tam: (!carpeta).then(|| x.header().size().unwrap_or(0)), carpeta });
    }
    Ok((v, total))
}

fn formato(nombre: &str) -> Option<&'static str> {
    let n = nombre.to_lowercase();
    if n.ends_with(".zip") || n.ends_with(".jar") || n.ends_with(".apk") || n.ends_with(".docx") || n.ends_with(".xlsx") || n.ends_with(".odt") || n.ends_with(".3mf") {
        Some("zip")
    } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
        Some("tar.gz")
    } else if n.ends_with(".tar") {
        Some("tar")
    } else {
        None
    }
}

#[derive(Deserialize)]
pub struct Donde {
    fuente: String,
    ruta: String,
}

pub async fn contenido(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Donde>) -> R<Json<Value>> {
    let p = crate::archivos::ruta_para_ver(&e, &h, &q.fuente, &q.ruta)?;
    let nombre = p.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    let fmt = formato(&nombre).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Solo se ve por dentro un zip, tar o tar.gz (los 7z y rar, descárgalos)"))?;
    let tarea = tokio::task::spawn_blocking(move || {
        let f = std::fs::File::open(&p).map_err(|_| "Crewdeck no tiene permiso para leer este archivo".to_string())?;
        match fmt {
            "zip" => listar_zip(&mut std::io::BufReader::new(f)),
            "tar.gz" => listar_tar(flate2::read::GzDecoder::new(std::io::BufReader::new(f))),
            _ => listar_tar(std::io::BufReader::new(f)),
        }
    });
    let (v, total) = tokio::time::timeout(Duration::from_secs(30), tarea)
        .await
        .map_err(|_| error(StatusCode::REQUEST_TIMEOUT, "Es muy grande para verlo por dentro: descárgalo"))?
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer"))?
        .map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    let suma: u64 = v.iter().filter_map(|x| x.tam).sum();
    let entradas: Vec<Value> = v.iter().map(|x| json!({ "nombre": x.nombre, "tam": x.tam, "carpeta": x.carpeta })).collect();
    Ok(Json(json!({ "formato": fmt, "entradas": entradas, "total": total.max(v.len() as u64), "cortado": (total as usize) > v.len(), "tam_total": suma })))
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::io::Cursor;

    /// Zip mínimo hecho a mano: dos archivos guardados sin comprimir y una carpeta.
    fn zip_de_prueba() -> Vec<u8> {
        let mut z = vec![];
        let mut cd = vec![];
        let mut n = 0u16;
        for (nombre, datos) in [("docs/", &b""[..]), ("docs/hola.txt", &b"hola"[..]), ("año.md", &b"# t\n"[..])] {
            let off = z.len() as u32;
            let nb = nombre.as_bytes();
            z.extend([0x50, 0x4b, 0x03, 0x04, 20, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            z.extend((datos.len() as u32).to_le_bytes());
            z.extend((datos.len() as u32).to_le_bytes());
            z.extend((nb.len() as u16).to_le_bytes());
            z.extend(0u16.to_le_bytes());
            z.extend(nb);
            z.extend(datos);
            cd.extend([0x50, 0x4b, 0x01, 0x02, 20, 0, 20, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            cd.extend((datos.len() as u32).to_le_bytes());
            cd.extend((datos.len() as u32).to_le_bytes());
            cd.extend((nb.len() as u16).to_le_bytes());
            cd.extend([0u8; 12]);
            cd.extend(off.to_le_bytes());
            cd.extend(nb);
            n += 1;
        }
        let inicio = z.len() as u32;
        z.extend(&cd);
        z.extend([0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
        z.extend(n.to_le_bytes());
        z.extend(n.to_le_bytes());
        z.extend((cd.len() as u32).to_le_bytes());
        z.extend(inicio.to_le_bytes());
        z.extend(0u16.to_le_bytes());
        z
    }

    #[test]
    fn zip() {
        let (v, total) = listar_zip(&mut Cursor::new(zip_de_prueba())).unwrap();
        assert_eq!(total, 3);
        assert_eq!(v[0], Entrada { nombre: "docs".into(), tam: None, carpeta: true });
        assert_eq!(v[1], Entrada { nombre: "docs/hola.txt".into(), tam: Some(4), carpeta: false });
        assert_eq!(v[2].nombre, "año.md");
        assert!(listar_zip(&mut Cursor::new(b"no es un zip".to_vec())).is_err());
    }

    #[test]
    fn tar_y_tar_gz() {
        let mut t = tar::Builder::new(vec![]);
        let mut h = tar::Header::new_gnu();
        h.set_size(5);
        h.set_cksum();
        t.append_data(&mut h, "carpeta/uno.txt", &b"12345"[..]).unwrap();
        let datos = t.into_inner().unwrap();
        let (v, total) = listar_tar(Cursor::new(datos.clone())).unwrap();
        assert_eq!((total, v[0].nombre.as_str(), v[0].tam), (1, "carpeta/uno.txt", Some(5)));
        let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &datos).unwrap();
        let (v2, _) = listar_tar(flate2::read::GzDecoder::new(Cursor::new(gz.finish().unwrap()))).unwrap();
        assert_eq!(v2, v);
    }

    #[test]
    fn formatos() {
        assert_eq!(formato("Copia.ZIP"), Some("zip"));
        assert_eq!(formato("a.tar.gz"), Some("tar.gz"));
        assert_eq!(formato("a.tgz"), Some("tar.gz"));
        assert_eq!(formato("a.tar"), Some("tar"));
        assert_eq!(formato("a.7z"), None);
    }
}
