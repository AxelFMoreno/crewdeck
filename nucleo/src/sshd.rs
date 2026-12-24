//! SSH de este servidor: root sin contraseña por defecto (DISENO §5.31, encargo 55b).
//! El ayudante escribe `/etc/ssh/sshd_config.d/01-crewdeck.conf` (sshd se queda con el primer valor que lee, y el
//! `Include` de sshd_config.d va al principio en Debian y Ubuntu) o lo borra; comprueba con `sshd -t` y `sshd -T`.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

const CONF: &str = "/etc/ssh/sshd_config.d/01-crewdeck.conf";
const SSHD: &str = "/usr/sbin/sshd";
pub(crate) const TEXTO: &str = "# Lo escribe Crewdeck (Ajustes > Seguridad del servidor). Root no entra por SSH con contraseña.\nPermitRootLogin prohibit-password\n";

// ---------- Lado root (lo llama el ayudante) ----------

/// De la salida de `sshd -T`: (permitrootlogin, passwordauthentication).
pub(crate) fn leer_efectivo(t: &str) -> (String, String) {
    let valor = |k: &str| t.lines().find_map(|l| l.split_once(' ').filter(|(a, _)| a.eq_ignore_ascii_case(k)).map(|(_, v)| v.trim().to_lowercase())).unwrap_or_default();
    (valor("permitrootlogin"), valor("passwordauthentication"))
}

fn efectivo() -> Result<(String, String), String> {
    crate::ayudante::orden(SSHD, &["-T"], None).map(|t| leer_efectivo(&t))
}

fn recargar() {
    if crate::ayudante::orden("systemctl", &["reload", "ssh"], None).is_err() {
        let _ = crate::ayudante::orden("systemctl", &["reload", "sshd"], None);
    }
}

fn escribir() -> Result<(), String> {
    std::fs::create_dir_all("/etc/ssh/sshd_config.d").map_err(|e| e.to_string())?;
    let tmp = format!("{CONF}.nuevo");
    std::fs::write(&tmp, TEXTO).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, CONF).map_err(|e| e.to_string())
}

/// Al instalar el servidor SSH con el botón (encargo 61): antes de arrancarlo, root ya no entra con contraseña.
pub(crate) fn por_defecto() -> Result<(), String> {
    if Path::new(CONF).exists() {
        return Ok(());
    }
    escribir()
}

fn estado_root() -> Value {
    if !Path::new(SSHD).exists() {
        return json!({ "instalado": false });
    }
    let (root, contrasena) = efectivo().unwrap_or_default();
    json!({ "instalado": true, "permitrootlogin": root, "passwordauthentication": contrasena, "nuestro": Path::new(CONF).exists() })
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    match accion {
        "ssh_estado" => Ok(estado_root()),
        "ssh_root" => {
            let permitir = a["permitir_contrasena"].as_bool().ok_or("Falta si root puede entrar con contraseña")?;
            if !Path::new(SSHD).exists() {
                return Err("El servidor SSH no está instalado".into());
            }
            let anterior = std::fs::read_to_string(CONF).ok();
            let volver = || {
                let _ = match &anterior {
                    Some(t) => std::fs::write(CONF, t),
                    None => std::fs::remove_file(CONF),
                };
            };
            if permitir {
                match std::fs::remove_file(CONF) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                    _ => {}
                }
            } else {
                escribir()?;
            }
            if let Err(m) = crate::ayudante::orden(SSHD, &["-t"], None) {
                volver();
                return Err(format!("sshd no aceptó el cambio: {m}"));
            }
            // Si otro archivo manda antes que el nuestro (o no hay Include), el cambio no sirve: se dice.
            let (root, _) = efectivo()?;
            if !permitir && root == "yes" {
                volver();
                return Err("Otro archivo de configuración de sshd permite entrar a root y manda sobre el de Crewdeck. Revisa /etc/ssh/sshd_config".into());
            }
            recargar();
            Ok(estado_root())
        }
        _ => Err("Acción desconocida".into()),
    }
}

// ---------- API (administradores) ----------

const ESPERA: Duration = Duration::from_secs(20);

pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    if !crate::ayudante::disponible() {
        return Ok(Json(json!({ "ayudante": false })));
    }
    let mut v = crate::ayudante::pedir("ssh_estado", json!({}), ESPERA).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    v["ayudante"] = json!(true);
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct Cambio {
    permitir_contrasena: bool,
    #[serde(default)]
    confirmar: String,
    #[serde(default)]
    mi_contrasena: String,
}

pub async fn cambiar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if p.permitir_contrasena && p.confirmar.trim().to_lowercase() != "permitir" {
        return Err(error(StatusCode::PRECONDITION_REQUIRED, "Para dejar entrar a root con contraseña, escribe «permitir»"));
    }
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    if !crate::ayudante::disponible() {
        return Err(error(StatusCode::SERVICE_UNAVAILABLE, "El ayudante del sistema no está en marcha"));
    }
    let mut v = crate::ayudante::pedir("ssh_root", json!({ "permitir_contrasena": p.permitir_contrasena }), ESPERA).await.map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    v["ayudante"] = json!(true);
    let texto = if p.permitir_contrasena { "permitió que root entre por SSH con contraseña" } else { "quitó la entrada de root por SSH con contraseña" };
    crate::bitacora::anotar(&e, "sistema", &format!("{} {texto}", yo.usuario), Value::Null);
    Ok(Json(v))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn salida_de_sshd() {
        let t = "port 22\naddressfamily any\npermitrootlogin without-password\npasswordauthentication yes\nkbdinteractiveauthentication no\n";
        assert_eq!(leer_efectivo(t), ("without-password".into(), "yes".into()));
        assert_eq!(leer_efectivo(""), (String::new(), String::new()));
        assert!(TEXTO.lines().any(|l| l == "PermitRootLogin prohibit-password"));
        assert!(TEXTO.lines().filter(|l| !l.starts_with('#')).count() == 1);
    }

    #[test]
    fn root_valida_lo_que_llega() {
        assert!(atender_root("ssh_root", &json!({})).is_err());
        assert!(atender_root("ssh_root", &json!({ "permitir_contrasena": "si" })).is_err());
        assert!(atender_root("ssh_otra", &json!({})).is_err());
    }
}
