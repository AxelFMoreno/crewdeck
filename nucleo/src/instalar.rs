//! «Cero terminal» (encargo 61): lo que antes pedía una orden con sudo lo instala un botón.
//! El ayudante (root) no tiene red, así que lanza cada instalación como unidad aparte con `systemd-run`.
//! La lista de componentes es cerrada: el núcleo solo manda el nombre, nunca una orden ni un paquete.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::time::Duration;

/// (id, nombre para la persona)
const COMPONENTES: &[(&str, &str)] = &[
    ("cloudflared", "el conector de Cloudflare"),
    ("vms", "QEMU y libvirt"),
    ("ups", "el lector de UPS (nut-client)"),
    ("ssh", "el servidor SSH"),
    ("rclone", "rclone y FUSE (para las nubes)"),
    ("nfs", "el servidor NFS (nfs-kernel-server)"),
    ("red", "el cliente de carpetas de red (cifs-utils y nfs-common)"),
    ("syncthing", "Syncthing (para sincronizar con tus computadoras)"),
    ("tailscale", "Tailscale (para entrar desde fuera con tu cuenta de Tailscale)"),
];
const DIR: &str = "/run/crewdeck-instalar";

fn nombre(que: &str) -> Option<&'static str> {
    COMPONENTES.iter().find(|c| c.0 == que).map(|c| c.1)
}

fn unidad(que: &str) -> String {
    format!("crewdeck-instalar-{que}")
}

// ---------- Lado root ----------

fn leer(que: &str) -> Value {
    std::fs::read_to_string(format!("{DIR}/{que}.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
}

fn escribir(que: &str, v: &Value) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(DIR).map_err(|e| e.to_string())?;
    std::fs::set_permissions(DIR, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let tmp = format!("{DIR}/{que}.nuevo");
    std::fs::write(&tmp, v.to_string()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, format!("{DIR}/{que}.json")).map_err(|e| e.to_string())
}

fn en_marcha(que: &str) -> bool {
    std::process::Command::new("systemctl")
        .args(["show", "-p", "ActiveState", "--value", &unidad(que)])
        .output()
        .is_ok_and(|o| ["active", "activating"].contains(&String::from_utf8_lossy(&o.stdout).trim()))
}

fn estado_root(que: &str) -> Value {
    // Primero la unidad y luego el archivo: si termina entre medias, el archivo ya trae el resultado.
    if en_marcha(que) {
        return json!({ "fase": "instalando" });
    }
    let v = leer(que);
    match v["fase"].as_str() {
        // La unidad ya no está y no dejó resultado: se cortó.
        Some("instalando") => json!({ "fase": "error", "error": "La instalación se interrumpió. Vuelve a intentarlo." }),
        Some(f) => json!({ "fase": f, "error": v["error"] }),
        None => json!({ "fase": "nada" }),
    }
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    let que = a["que"].as_str().unwrap_or("");
    if nombre(que).is_none() {
        return Err("Componente desconocido".into());
    }
    match accion {
        "instalar_estado" => Ok(estado_root(que)),
        // Al arrancar, con Syncthing instalado: si el archivo fijo es de antes del socket se vuelve a escribir y el servicio
        // se reinicia; y las reglas de sus puertos se ponen al día con la red local.
        // Sin argumentos ni rutas del núcleo: solo vale para «syncthing» y solo escribe lo de `TEXTO_DROPIN`.
        "instalar_syncthing_actualizar" if que == "syncthing" => {
            if !std::path::Path::new(crate::sincronizar::DROPIN).exists() {
                return Ok(json!({ "cambiado": false }));
            }
            let cambiado = dropin_syncthing()?;
            if cambiado {
                crate::ayudante::orden("systemctl", &["daemon-reload"], None)?;
                crate::ayudante::orden("systemctl", &["try-restart", "syncthing@crewdeck"], None)?;
            }
            // Y sus puertos en el cortafuegos, solo desde la red local (los de antes iban «from any»).
            crate::cortafuegos::abrir_syncthing_si_activo();
            Ok(json!({ "cambiado": cambiado }))
        }
        "instalar_lanzar" => {
            if en_marcha(que) {
                return Ok(estado_root(que));
            }
            let yo = crate::ejecutable().map_err(|e| e.to_string())?;
            escribir(que, &json!({ "fase": "instalando" }))?;
            crate::guardia::registrar_unidad(&unidad(que));
            let r = crate::ayudante::orden(
                "systemd-run",
                &[&format!("--unit={}", unidad(que)), "--collect", "--quiet", "--description=Crewdeck: instalar un componente", "-p", "RuntimeMaxSec=1800", "-p", "LimitCORE=0", &yo.to_string_lossy(), "instalar-componente", que],
                None,
            );
            if let Err(m) = r {
                let _ = std::fs::remove_file(format!("{DIR}/{que}.json"));
                return Err(format!("No se pudo empezar la instalación: {m}"));
            }
            Ok(json!({ "fase": "instalando" }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

pub(crate) fn apt(paquete: &str) -> Result<(), String> {
    let base = ["DEBIAN_FRONTEND=noninteractive", "apt-get", "-y", "-q", "-o", "DPkg::Lock::Timeout=300"];
    let correr = |args: &[&str]| crate::ayudante::orden("env", &[&base[..], args].concat(), None);
    correr(&["update"]).map_err(|m| format!("No se pudo leer la lista de paquetes: {m}"))?;
    correr(&["install", "--no-install-recommends", paquete]).map_err(|m| format!("No se pudo instalar {paquete}: {m}"))?;
    Ok(())
}

/// Escribe el archivo fijo del servicio de Syncthing si no está igual. `true` si lo cambió (hay que reiniciarlo).
fn dropin_syncthing() -> Result<bool, String> {
    use std::os::unix::fs::PermissionsExt;
    let ruta = std::path::Path::new(crate::sincronizar::DROPIN);
    if std::fs::read_to_string(ruta).is_ok_and(|t| t == crate::sincronizar::TEXTO_DROPIN) {
        return Ok(false);
    }
    let d = ruta.parent().ok_or("ruta")?;
    std::fs::create_dir_all(d).map_err(|x| format!("No se pudo crear {}: {x}", d.display()))?;
    let tmp = d.join(".crewdeck.conf.nuevo");
    std::fs::write(&tmp, crate::sincronizar::TEXTO_DROPIN).map_err(|x| format!("No se pudo escribir la configuración del servicio: {x}"))?;
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644));
    std::fs::rename(&tmp, ruta).map_err(|x| format!("No se pudo escribir la configuración del servicio: {x}"))?;
    Ok(true)
}

fn hacer(que: &str) -> Result<(), String> {
    match que {
        "cloudflared" => crate::tunel::atender_root("tunel_instalar", &json!({})).map(|_| ()),
        "vms" => crate::vms::atender_root("vm_instalar", &json!({})).map(|_| ()),
        "ups" => apt("nut-client"),
        // Encargo 68a: repositorio oficial firmado, el paquete, el reenvío y crewdeck como operador.
        "tailscale" => crate::tailscale::instalar_root(),
        "rclone" => {
            apt("rclone")?;
            apt("fuse3")
        }
        "ssh" => {
            // Root sin contraseña desde el primer arranque (encargo 55b). Debian arranca sshd al instalarlo:
            // el archivo va antes para que nunca esté abierto.
            crate::sshd::por_defecto()?;
            apt("openssh-server")?;
            crate::ayudante::orden("systemctl", &["enable", "--now", "ssh"], None).map(|_| ())
        }
        "red" => {
            apt("cifs-utils")?;
            apt("nfs-common")
        }
        "nfs" => {
            apt("nfs-kernel-server")?;
            // Apagado por defecto: se enciende con la primera carpeta (nfs::atender_root).
            crate::ayudante::orden("systemctl", &["disable", "--now", "nfs-server"], None).map(|_| ())
        }
        "syncthing" => {
            // Encargo 57b: el servicio del paquete para el usuario crewdeck, con un archivo fijo (interfaz solo en un
            // socket Unix de crewdeck, sin carpeta por defecto ni autoactualización). El núcleo lo maneja por su API.
            // El archivo va antes que el paquete para que la interfaz nunca escuche en un puerto.
            let cambiado = dropin_syncthing()?;
            apt("syncthing")?;
            crate::ayudante::orden("systemctl", &["daemon-reload"], None)?;
            crate::ayudante::orden("systemctl", &["enable", "--now", "syncthing@crewdeck"], None)?;
            if cambiado {
                // Reinstalar sobre una instalación vieja: que tome el archivo nuevo aunque ya estuviera encendido.
                crate::ayudante::orden("systemctl", &["restart", "syncthing@crewdeck"], None)?;
            }
            crate::cortafuegos::abrir_syncthing_si_activo();
            Ok(())
        }
        _ => Err("Componente desconocido".into()),
    }
}

/// `crewdeck instalar-componente <id>`: lo lanza el ayudante con systemd-run.
pub fn trabajo_main(resto: &[String]) {
    let que = resto.first().map(String::as_str).unwrap_or("");
    if nombre(que).is_none() {
        eprintln!("Componente desconocido");
        std::process::exit(1)
    }
    let r = hacer(que);
    let v = match &r {
        Ok(()) => json!({ "fase": "hecho" }),
        Err(m) => json!({ "fase": "error", "error": m }),
    };
    if let Err(m) = escribir(que, &v) {
        eprintln!("{m}");
    }
    if let Err(m) = r {
        eprintln!("{m}");
        std::process::exit(1)
    }
}

// ---------- API (administradores) ----------

#[derive(Deserialize)]
pub struct Confirmar {
    mi_contrasena: String,
}

async fn pedir(accion: &str, que: &str) -> R<Json<Value>> {
    crate::ayudante::pedir(accion, json!({ "que": que }), Duration::from_secs(20)).await.map(Json).map_err(|m| error(StatusCode::BAD_GATEWAY, &m))
}

pub async fn lanzar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(que): Path<String>, Json(p): Json<Confirmar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let n = nombre(&que).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese componente no existe"))?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let r = pedir("instalar_lanzar", &que).await?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} mandó instalar {n} desde el panel", yo.usuario), Value::Null);
    Ok(r)
}

pub async fn estado(State(e): State<Estado>, h: HeaderMap, Path(que): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    nombre(&que).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese componente no existe"))?;
    pedir("instalar_estado", &que).await
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn solo_lo_de_la_lista() {
        assert!(nombre("cloudflared").is_some() && nombre("vms").is_some());
        for malo in ["", "curl", "ups; reboot", "../vms", "VMS"] {
            assert!(atender_root("instalar_lanzar", &json!({ "que": malo })).is_err(), "{malo}");
        }
        assert!(atender_root("instalar_otra", &json!({ "que": "ups" })).is_err());
        // Actualizar el archivo de Syncthing solo vale para Syncthing.
        assert!(atender_root("instalar_syncthing_actualizar", &json!({ "que": "ups" })).is_err());
    }
}
