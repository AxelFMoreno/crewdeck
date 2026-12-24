//! NFS para equipos Linux (DISENO §5.31, encargo 55b). Apagado por defecto: se enciende con la primera carpeta.
//! Las carpetas son las mismas que puede compartir Samba (de un disco montado desde el panel). Todo se escribe
//! como el usuario crewdeck (`all_squash`), igual que con Samba, y root nunca entra desde fuera.
//! El ayudante vuelve a validar cada carpeta (la regla de SMB), la red (solo privadas) y el modo.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path as Ruta;
use std::time::Duration;

const EXPORTS: &str = "/etc/exports.d/crewdeck.exports";
const ESPERA: Duration = Duration::from_secs(60);
const MAX: usize = 50;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS nfs_exportaciones (
           id INTEGER PRIMARY KEY, fuente TEXT NOT NULL, ruta TEXT NOT NULL, red TEXT NOT NULL,
           solo_lectura INTEGER NOT NULL DEFAULT 1, creado INTEGER NOT NULL);",
    )
}

/// Una IP o una red privada (10/8, 172.16/12, 192.168/16), con prefijo de /8 a /32. Devuelve la forma normalizada.
pub(crate) fn red_valida(s: &str) -> Option<String> {
    let s = s.trim();
    let (ip, pre) = match s.split_once('/') {
        Some((i, p)) => (i, p.parse::<u32>().ok()?),
        None => (s, 32),
    };
    let ip: Ipv4Addr = ip.parse().ok()?;
    if !(8..=32).contains(&pre) || !ip.is_private() {
        return None;
    }
    let mascara = if pre == 32 { u32::MAX } else { !(u32::MAX >> pre) };
    let red = Ipv4Addr::from(u32::from(ip) & mascara);
    // La red entera debe quedar dentro de un rango privado (p. ej. 10.0.0.0/7 no).
    let dentro = match ip.octets() {
        [10, ..] => pre >= 8,
        [172, ..] => pre >= 12,
        [192, 168, ..] => pre >= 16,
        _ => false,
    };
    dentro.then(|| if pre == 32 { ip.to_string() } else { format!("{red}/{pre}") })
}

// ---------- Lado root (lo llama el ayudante) ----------

/// El texto de `/etc/exports.d/crewdeck.exports`. Cada carpeta ya viene validada (ruta real, red, modo).
pub(crate) fn texto_exports(l: &[(String, String, bool)], uid: u32, gid: u32) -> String {
    let mut s = String::from("# Lo escribe Crewdeck (panel > Carpetas y SMB > NFS). No editar a mano: se reescribe en cada cambio.\n");
    for (ruta, red, lectura) in l {
        // La ruta va entre comillas: puede tener espacios (no comillas: las rechaza ruta_compartible).
        // Las de solo lectura con subtree_check: el servidor comprueba que cada archivo pedido esté dentro de la carpeta
        // exportada (no solo en el mismo disco). En las rw da problemas al renombrar, por eso solo en ro.
        s.push_str(&format!("\"{ruta}\" {red}({},sync,{},all_squash,anonuid={uid},anongid={gid})\n", if *lectura { "ro" } else { "rw" }, if *lectura { "subtree_check" } else { "no_subtree_check" }));
    }
    s
}

/// ¿La carpeta está en el mismo sistema de archivos que los datos de Crewdeck sin ser su raíz? (NFS con
/// no_subtree_check deja pedir cualquier archivo de ese sistema de archivos con un identificador fabricado.)
fn mismo_disco_que_datos(ruta: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(r), Ok(d)) = (std::fs::metadata(ruta), std::fs::metadata(crate::boveda::datos())) else { return true };
    if r.dev() != d.dev() {
        return false;
    }
    // La raíz de su propio montaje (un disco o subvolumen aparte) se puede exportar entera.
    let padre = std::path::Path::new(ruta).parent().and_then(|p| std::fs::metadata(p).ok());
    !padre.is_some_and(|p| p.dev() != r.dev())
}

fn validar_root(a: &Value) -> Result<Vec<(String, String, bool)>, String> {
    let l = a["exportaciones"].as_array().ok_or("Falta la lista de carpetas")?;
    if l.len() > MAX {
        return Err(format!("Como mucho {MAX} carpetas por NFS"));
    }
    let mut v = vec![];
    for x in l {
        let (ruta, _) = crate::smb::ruta_compartible(x["ruta"].as_str().unwrap_or(""))?;
        if ruta.contains('"') {
            return Err("La ruta tiene caracteres que NFS no admite".into());
        }
        let red = red_valida(x["red"].as_str().unwrap_or("")).ok_or("Red no válida: solo una IP o una red privada (10.x, 172.16–31.x, 192.168.x)")?;
        let lectura = x["solo_lectura"].as_bool().ok_or("Falta si es de solo lectura")?;
        if !lectura && mismo_disco_que_datos(&ruta) {
            return Err(format!("«{ruta}» está en el mismo disco que los datos de Crewdeck: con escritura por NFS, un cliente podría fabricar accesos a otras carpetas de ese disco. Compártela de solo lectura o usa una carpeta de otro disco"));
        }
        v.push((ruta, red, lectura));
    }
    Ok(v)
}

fn instalado() -> bool {
    Ruta::new("/usr/sbin/exportfs").exists()
}

fn activo() -> bool {
    std::process::Command::new("systemctl").args(["is-active", "--quiet", "nfs-server"]).status().is_ok_and(|s| s.success())
}

fn orden(prog: &str, args: &[&str]) -> Result<String, String> {
    crate::ayudante::orden(prog, args, None)
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    match accion {
        "nfs_estado" => Ok(json!({
            "instalado": instalado(),
            "activo": activo(),
            "exporta": std::fs::read_to_string(EXPORTS).map(|t| t.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).count()).unwrap_or(0),
        })),
        "nfs_aplicar" => {
            let l = validar_root(a)?;
            if !instalado() {
                return Err("El servidor NFS no está instalado".into());
            }
            let (Some(uid), Some(gid)) = (crate::ayudante::id_de("/etc/passwd", "crewdeck"), crate::ayudante::id_de("/etc/group", "crewdeck")) else {
                return Err("Falta el usuario crewdeck".into());
            };
            std::fs::create_dir_all("/etc/exports.d").map_err(|e| e.to_string())?;
            let anterior = std::fs::read_to_string(EXPORTS).ok();
            let tmp = format!("{EXPORTS}.nuevo");
            std::fs::write(&tmp, texto_exports(&l, uid, gid)).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, EXPORTS).map_err(|e| e.to_string())?;
            if !l.is_empty() && !activo() {
                orden("systemctl", &["enable", "--now", "nfs-server"])?;
            }
            if let Err(m) = orden("exportfs", &["-ra"]) {
                match anterior {
                    Some(t) => std::fs::write(EXPORTS, t).map_err(|e| e.to_string())?,
                    None => std::fs::remove_file(EXPORTS).map_err(|e| e.to_string())?,
                }
                let _ = orden("exportfs", &["-ra"]);
                return Err(format!("NFS no aceptó las carpetas: {m}"));
            }
            if l.is_empty() && activo() {
                let _ = orden("systemctl", &["disable", "--now", "nfs-server"]);
            }
            if activo() {
                crate::cortafuegos::abrir_nfs_si_activo();
            }
            Ok(json!({ "exportaciones": l.len(), "activo": activo() }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

// ---------- API (administradores) ----------

fn todas(e: &Estado) -> Vec<Value> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT id,fuente,ruta,red,solo_lectura,creado FROM nfs_exportaciones ORDER BY id") else { return vec![] };
    q.query_map([], |r| {
        Ok(json!({ "id": r.get::<_, i64>(0)?, "fuente": r.get::<_, String>(1)?, "ruta": r.get::<_, String>(2)?, "red": r.get::<_, String>(3)?, "solo_lectura": r.get::<_, i64>(4)? != 0, "creado": r.get::<_, i64>(5)? }))
    })
    .map(|f| f.flatten().collect())
    .unwrap_or_default()
}

fn ayudante_err(m: String) -> crate::api::Error {
    let st = if m.contains("no está en marcha") || m.contains("tardó") { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::BAD_REQUEST };
    error(st, &m)
}

/// Manda al ayudante la lista entera con la ruta real. Las de un disco que no está (o que se va a desmontar) se omiten.
async fn aplicar_sin(e: &Estado, sin_disco: Option<&str>) -> R<Value> {
    let mut l = vec![];
    for c in todas(e) {
        if sin_disco.is_some_and(|d| c["fuente"].as_str() == Some(&format!("disco:{d}"))) {
            continue;
        }
        if let Ok(p) = crate::archivos::ruta_real(e, c["fuente"].as_str().unwrap_or(""), c["ruta"].as_str().unwrap_or("")) {
            l.push(json!({ "ruta": p.to_string_lossy(), "red": c["red"], "solo_lectura": c["solo_lectura"] }));
        }
    }
    crate::ayudante::pedir("nfs_aplicar", json!({ "exportaciones": l }), ESPERA).await.map_err(ayudante_err)
}

/// Al arrancar, al montar y al desmontar (lo llama `smb::reaplicar`). Sin carpetas no hace nada.
pub async fn reaplicar(e: &Estado, sin_disco: Option<&str>) -> Result<(), String> {
    if todas(e).is_empty() || !crate::ayudante::disponible() {
        return Ok(());
    }
    aplicar_sin(e, sin_disco).await.map(|_| ()).map_err(|x| x.1)
}

pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let disponible = crate::ayudante::disponible();
    let st = if disponible { crate::ayudante::pedir("nfs_estado", json!({}), ESPERA).await.ok() } else { None };
    let l: Vec<Value> = todas(&e)
        .into_iter()
        .map(|mut c| {
            c["disponible"] = json!(crate::archivos::ruta_real(&e, c["fuente"].as_str().unwrap_or(""), c["ruta"].as_str().unwrap_or("")).is_ok());
            c
        })
        .collect();
    Ok(Json(json!({
        "ayudante": disponible,
        "instalado": st.as_ref().map(|s| s["instalado"].clone()).unwrap_or(json!(false)),
        "activo": st.as_ref().map(|s| s["activo"].clone()).unwrap_or(json!(false)),
        "exportaciones": l,
        "servidor": crate::sistema::nombre_equipo(),
    })))
}

#[derive(Deserialize)]
pub struct Nueva {
    fuente: String,
    ruta: String,
    red: String,
    #[serde(default = "si")]
    solo_lectura: bool,
    #[serde(default)]
    mi_contrasena: String,
}
fn si() -> bool {
    true
}

pub async fn crear(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Nueva>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let red = red_valida(&p.red).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Red no válida: escribe una IP o una red privada, como 192.168.0.0/24"))?;
    if !p.fuente.starts_with("disco:") {
        return Err(error(StatusCode::BAD_REQUEST, "Solo se comparten carpetas de discos montados desde el panel"));
    }
    if todas(&e).len() >= MAX {
        return Err(error(StatusCode::BAD_REQUEST, &format!("Como mucho {MAX} carpetas por NFS")));
    }
    let real = crate::archivos::ruta_real(&e, &p.fuente, &p.ruta)?;
    if !real.is_dir() {
        return Err(error(StatusCode::BAD_REQUEST, "Solo se comparten carpetas"));
    }
    let base = crate::archivos::ruta_real(&e, &p.fuente, "/")?;
    let ruta = format!("/{}", real.strip_prefix(&base).unwrap_or(Ruta::new("")).to_string_lossy());
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let id = {
        let c = e.0.datos.c();
        c.execute(
            "INSERT INTO nfs_exportaciones (fuente,ruta,red,solo_lectura,creado) VALUES (?1,?2,?3,?4,?5)",
            params![p.fuente, ruta, red, p.solo_lectura as i64, crate::datos::ahora()],
        )
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
        c.last_insert_rowid()
    };
    if let Err(x) = aplicar_sin(&e, None).await {
        let _ = e.0.datos.c().execute("DELETE FROM nfs_exportaciones WHERE id=?1", [id]);
        return Err(x);
    }
    crate::bitacora::anotar(&e, "sistema", &format!("{} compartió por NFS {}{} con {red}{}", yo.usuario, p.fuente.trim_start_matches("disco:"), ruta, if p.solo_lectura { " (solo lectura)" } else { "" }), Value::Null);
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "ruta": ruta, "red": red }))))
}

pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let antes = todas(&e).into_iter().find(|c| c["id"] == id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa carpeta no se comparte por NFS"))?;
    e.0.datos.c().execute("DELETE FROM nfs_exportaciones WHERE id=?1", [id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo quitar"))?;
    if crate::ayudante::disponible() {
        if let Err(x) = aplicar_sin(&e, None).await {
            // Vuelve a estar en la lista: lo que hay en el sistema no cambió.
            let _ = e.0.datos.c().execute(
                "INSERT INTO nfs_exportaciones (id,fuente,ruta,red,solo_lectura,creado) VALUES (?1,?2,?3,?4,?5,?6)",
                params![id, antes["fuente"].as_str(), antes["ruta"].as_str(), antes["red"].as_str(), antes["solo_lectura"].as_bool().unwrap_or(true) as i64, antes["creado"].as_i64()],
            );
            return Err(x);
        }
    }
    crate::bitacora::anotar(&e, "sistema", &format!("{} dejó de compartir por NFS {}{}", yo.usuario, antes["fuente"].as_str().unwrap_or("").trim_start_matches("disco:"), antes["ruta"].as_str().unwrap_or("")), Value::Null);
    Ok(Json(json!({ "id": id, "quitada": true })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn redes() {
        assert_eq!(red_valida("192.168.0.0/24").as_deref(), Some("192.168.0.0/24"));
        assert_eq!(red_valida("192.168.0.77/24").as_deref(), Some("192.168.0.0/24"));
        assert_eq!(red_valida(" 192.168.0.20 ").as_deref(), Some("192.168.0.20"));
        assert_eq!(red_valida("10.0.0.0/8").as_deref(), Some("10.0.0.0/8"));
        assert_eq!(red_valida("172.20.0.0/16").as_deref(), Some("172.20.0.0/16"));
        for malo in ["*", "0.0.0.0/0", "8.8.8.8", "10.0.0.0/7", "172.16.0.0/11", "192.168.0.0/15", "192.168.0.0/33", "192.168.0.0/", "fe80::1", "192.168.0.0/24 rw", "192.168.0.0/24(rw)", "", "*.local"] {
            assert_eq!(red_valida(malo), None, "{malo}");
        }
    }

    #[test]
    fn archivo_de_exports() {
        let t = texto_exports(&[("/mnt/crewdeck/datos/Fotos de casa".into(), "192.168.0.0/24".into(), true), ("/mnt/crewdeck/datos/obra".into(), "192.168.0.20".into(), false)], 998, 997);
        assert!(t.starts_with("# Lo escribe Crewdeck"));
        assert!(t.contains("\"/mnt/crewdeck/datos/Fotos de casa\" 192.168.0.0/24(ro,sync,subtree_check,all_squash,anonuid=998,anongid=997)\n"));
        assert!(t.contains("\"/mnt/crewdeck/datos/obra\" 192.168.0.20(rw,sync,no_subtree_check,all_squash,anonuid=998,anongid=997)\n"));
        assert!(!t.contains("no_root_squash") && !t.contains('*'));
        assert_eq!(texto_exports(&[], 1, 1).lines().count(), 1);
    }

    #[test]
    fn root_valida_lo_que_llega() {
        for malo in [
            json!({}),
            json!({ "exportaciones": [{ "ruta": "/etc", "red": "192.168.0.0/24", "solo_lectura": true }] }),
            json!({ "exportaciones": [{ "ruta": "/mnt/crewdeck/../../etc", "red": "192.168.0.0/24", "solo_lectura": true }] }),
            json!({ "exportaciones": [{ "ruta": "/tmp", "red": "*", "solo_lectura": true }] }),
        ] {
            assert!(atender_root("nfs_aplicar", &malo).is_err(), "{malo}");
        }
        assert!(validar_root(&json!({ "exportaciones": [] })).is_ok_and(|v| v.is_empty()));
        assert!(atender_root("nfs_otra", &json!({})).is_err());
    }
}
