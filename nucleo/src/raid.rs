//! RAID por software con mdadm (DISENO §5.20). Crear (0, 1, 5, 6, 10), ver el estado (sincronizando, degradado),
//! añadir un disco para reparar y quitar. Lo destructivo pide el nombre escrito a mano y la contraseña.
//! Después se formatea y se monta como cualquier disco (el RAID es /dev/mdN).

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::time::Duration;

const MDADM_CONF: &str = "/etc/mdadm/mdadm.conf";

pub fn nivel_valido(n: u8) -> Option<usize> {
    // Nivel → discos mínimos.
    match n {
        0 | 1 => Some(2),
        5 => Some(3),
        6 | 10 => Some(4),
        _ => None,
    }
}

fn md_valido(d: &str) -> bool {
    d.strip_prefix("/dev/md").is_some_and(|n| !n.is_empty() && n.len() <= 3 && n.chars().all(|c| c.is_ascii_digit()))
}

// ---------- Lado root (ayudante) ----------

fn orden(prog: &str, args: &[&str]) -> Result<String, String> {
    crate::ayudante::orden(prog, args, None)
}

/// Lee `mdadm --detail` de un RAID.
fn detalle(dev: &str) -> Value {
    let t = orden("mdadm", &["--detail", dev]).unwrap_or_default();
    let campo = |k: &str| t.lines().find_map(|l| l.trim().strip_prefix(k).and_then(|r| r.trim_start().strip_prefix(':')).map(|v| v.trim().to_string()));
    let mut miembros = vec![];
    let mut en_tabla = false;
    for l in t.lines() {
        if l.trim_start().starts_with("Number") {
            en_tabla = true;
            continue;
        }
        if en_tabla {
            let c: Vec<&str> = l.split_whitespace().collect();
            if let Some(r) = c.last().filter(|r| r.starts_with("/dev/")) {
                let estado = c.iter().skip(4).take(c.len().saturating_sub(5)).cloned().collect::<Vec<_>>().join(" ");
                miembros.push(json!({ "ruta": r, "estado": estado }));
            }
        }
    }
    let progreso = ["Resync Status", "Rebuild Status", "Reshape Status", "Check Status"]
        .iter()
        .find_map(|k| campo(k).map(|v| (k.split_whitespace().next().unwrap_or("").to_lowercase(), v)))
        .map(|(que, v)| json!({ "tipo": que, "porcentaje": v.split('%').next().and_then(|x| x.trim().parse::<f64>().ok()) }));
    let num = |k: &str| campo(k).and_then(|v| v.parse::<u64>().ok());
    json!({
        "dispositivo": dev,
        "nombre": campo("Name").map(|n| n.split_whitespace().next().unwrap_or("").split(':').next_back().unwrap_or("").to_string()),
        "nivel": campo("Raid Level"),
        "estado": campo("State"),
        "discos": num("Raid Devices"),
        "activos": num("Active Devices"),
        "fallidos": num("Failed Devices"),
        "repuesto": num("Spare Devices"),
        "uuid": campo("UUID"),
        "progreso": progreso,
        "miembros": miembros,
    })
}

fn raids() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir("/sys/block").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with("md")).map(|n| format!("/dev/{n}")).filter(|d| md_valido(d)).collect();
    v.sort();
    v
}

fn md_libre() -> Option<String> {
    (0..128).map(|n| format!("/dev/md{n}")).find(|d| !std::path::Path::new(&format!("/sys/block/{}", &d[5..])).exists())
}

fn conf_quitar(uuid: &str) {
    if uuid.is_empty() {
        return;
    }
    if let Ok(t) = std::fs::read_to_string(MDADM_CONF) {
        let n: Vec<&str> = t.lines().filter(|l| !(l.starts_with("ARRAY") && l.contains(uuid))).collect();
        let _ = std::fs::write(MDADM_CONF, n.join("\n") + "\n");
    }
}

pub fn atender_root(accion: &str, a: &Value, comprobar_disco: &dyn Fn(&str) -> Result<(), String>, montado: &dyn Fn(&str) -> bool) -> Result<Value, String> {
    let hay_mdadm = std::path::Path::new("/usr/sbin/mdadm").exists() || std::path::Path::new("/sbin/mdadm").exists();
    match accion {
        "raid_estado" => Ok(json!({ "mdadm": hay_mdadm, "raids": raids().iter().map(|d| detalle(d)).collect::<Vec<_>>() })),
        "raid_crear" => {
            if !hay_mdadm {
                return Err("Falta mdadm en este equipo (paquete mdadm)".into());
            }
            let nivel = a["nivel"].as_u64().unwrap_or(99) as u8;
            let Some(minimo) = nivel_valido(nivel) else { return Err("Nivel de RAID no válido (0, 1, 5, 6 o 10)".into()) };
            let nombre = a["nombre"].as_str().unwrap_or("");
            if !crate::ayudante::nombre_montaje_valido(nombre) || nombre.len() > 32 {
                return Err("Nombre no válido (letras, números, - y _; hasta 32)".into());
            }
            let mut discos: Vec<String> = a["discos"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
            discos.sort();
            discos.dedup();
            if discos.len() < minimo || discos.len() > 8 {
                return Err(format!("RAID {nivel} necesita al menos {minimo} discos (y como mucho 8)"));
            }
            for d in &discos {
                comprobar_disco(d)?;
            }
            let dev = md_libre().ok_or("No quedan nombres libres para el RAID")?;
            for d in &discos {
                orden("wipefs", &["--all", "--quiet", d])?;
            }
            let nivel_s = format!("--level={nivel}");
            let n_s = format!("--raid-devices={}", discos.len());
            let nombre_s = format!("--name={nombre}");
            let mut args = vec!["--create", dev.as_str(), "--run", "--metadata=1.2", nivel_s.as_str(), n_s.as_str(), nombre_s.as_str()];
            args.extend(discos.iter().map(|s| s.as_str()));
            orden("mdadm", &args)?;
            let _ = orden("udevadm", &["settle", "--timeout=10"]);
            // Que vuelva a montarse igual tras reiniciar (mdadm lo ensambla también sin esto, pero con otro número).
            if let Ok(linea) = orden("mdadm", &["--detail", "--brief", &dev]) {
                if std::path::Path::new(MDADM_CONF).exists() {
                    let mut t = std::fs::read_to_string(MDADM_CONF).unwrap_or_default();
                    if !t.ends_with('\n') && !t.is_empty() {
                        t.push('\n');
                    }
                    t.push_str(linea.trim());
                    t.push('\n');
                    let _ = std::fs::write(MDADM_CONF, t);
                }
            }
            Ok(detalle(&dev))
        }
        "raid_anadir" => {
            let dev = a["dispositivo"].as_str().unwrap_or("");
            let disco = a["disco"].as_str().unwrap_or("");
            if !md_valido(dev) || !raids().iter().any(|x| x == dev) {
                return Err("Ese RAID no existe".into());
            }
            comprobar_disco(disco)?;
            orden("wipefs", &["--all", "--quiet", disco])?;
            orden("mdadm", &["--manage", dev, "--add", disco])?;
            Ok(detalle(dev))
        }
        "raid_quitar" => {
            let dev = a["dispositivo"].as_str().unwrap_or("");
            if !md_valido(dev) || !raids().iter().any(|x| x == dev) {
                return Err("Ese RAID no existe".into());
            }
            if montado(dev) {
                return Err("El RAID está montado: desmóntalo primero".into());
            }
            let d = detalle(dev);
            let miembros: Vec<String> = d["miembros"].as_array().into_iter().flatten().filter_map(|m| m["ruta"].as_str().map(String::from)).collect();
            orden("mdadm", &["--stop", dev]).map_err(|m| if m.contains("busy") { "El RAID está en uso: ciérralo y vuelve a intentarlo".into() } else { m })?;
            for m in &miembros {
                let _ = orden("mdadm", &["--zero-superblock", m]);
            }
            conf_quitar(d["uuid"].as_str().unwrap_or(""));
            let _ = orden("udevadm", &["settle", "--timeout=10"]);
            Ok(json!({ "dispositivo": dev, "liberados": miembros }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

// ---------- Lado del núcleo (API) ----------

fn de_ayudante(m: String) -> crate::api::Error {
    error(if m.contains("no está en marcha") || m.contains("tardó") { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::CONFLICT }, &m)
}

pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    crate::ayudante::pedir("raid_estado", json!({}), Duration::from_secs(20)).await.map(Json).map_err(de_ayudante)
}

#[derive(Deserialize)]
pub struct Crear {
    nivel: u8,
    discos: Vec<String>,
    nombre: String,
    /// El nombre del RAID, escrito a mano.
    confirmar: String,
    contrasena: String,
}

pub async fn crear(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Crear>) -> R<(StatusCode, Json<Value>)> {
    let u = admin(&e, &h)?;
    if nivel_valido(p.nivel).is_none() {
        return Err(error(StatusCode::BAD_REQUEST, "Nivel de RAID no válido (0, 1, 5, 6 o 10)"));
    }
    if p.confirmar.trim() != p.nombre {
        return Err(error(StatusCode::BAD_REQUEST, &format!("Para confirmar escribe exactamente «{}»", p.nombre)));
    }
    crate::api::exigir_contrasena(&e, dir.ip(), u.id, &p.contrasena)?;
    eprintln!("{} crea RAID {} «{}» con {:?}", u.usuario, p.nivel, p.nombre, p.discos);
    crate::ayudante::pedir("raid_crear", json!({ "nivel": p.nivel, "discos": p.discos, "nombre": p.nombre }), Duration::from_secs(300))
        .await
        .map(|v| (StatusCode::CREATED, Json(v)))
        .map_err(de_ayudante)
}

#[derive(Deserialize)]
pub struct Anadir {
    disco: String,
    contrasena: String,
}

pub async fn anadir(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(md): Path<String>, Json(p): Json<Anadir>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), u.id, &p.contrasena)?;
    crate::ayudante::pedir("raid_anadir", json!({ "dispositivo": format!("/dev/{md}"), "disco": p.disco }), Duration::from_secs(120)).await.map(Json).map_err(de_ayudante)
}

#[derive(Deserialize)]
pub struct Quitar {
    /// El nombre del dispositivo (md0), escrito a mano.
    confirmar: String,
    contrasena: String,
}

pub async fn quitar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(md): Path<String>, Json(p): Json<Quitar>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    if p.confirmar.trim() != md {
        return Err(error(StatusCode::BAD_REQUEST, &format!("Para confirmar escribe exactamente «{md}»")));
    }
    crate::api::exigir_contrasena(&e, dir.ip(), u.id, &p.contrasena)?;
    eprintln!("{} quita el RAID {md}", u.usuario);
    crate::ayudante::pedir("raid_quitar", json!({ "dispositivo": format!("/dev/{md}") }), Duration::from_secs(120)).await.map(Json).map_err(de_ayudante)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn validaciones() {
        assert_eq!(nivel_valido(1), Some(2));
        assert_eq!(nivel_valido(5), Some(3));
        assert!(nivel_valido(4).is_none());
        assert!(md_valido("/dev/md0") && md_valido("/dev/md127") && !md_valido("/dev/md") && !md_valido("/dev/sda") && !md_valido("/dev/md0/../sda"));
    }
}
