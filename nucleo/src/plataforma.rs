//! Dónde corre el núcleo: una computadora (lo normal) o un teléfono (Crewdeck Lite, `CREWDECK_MODO=android`).
//! En el teléfono no hay root, systemd ni Docker: lo que no aplica contesta 501 con `motivo: "android"`.

use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr};

pub fn es_android() -> bool {
    static SI: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SI.get_or_init(|| std::env::var("CREWDECK_MODO").is_ok_and(|m| m == "android"))
}

/// En qué dirección escucha. En el teléfono, solo en él mientras nadie lo abra a la red (y nunca antes del primer arranque).
/// Un valor mal escrito no abre nada: devuelve error.
pub fn escucha(pedida: Option<&str>, android: bool, hay_usuarios: bool) -> Result<IpAddr, String> {
    let ip = match pedida.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.parse().map_err(|_| format!("CREWDECK_ESCUCHA no es una dirección IP: {s}"))?,
        None if android => IpAddr::V4(Ipv4Addr::LOCALHOST),
        None => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
    };
    Ok(if android && !hay_usuarios { IpAddr::V4(Ipv4Addr::LOCALHOST) } else { ip })
}

pub fn capacidades(android: bool) -> Value {
    let pc = !android;
    json!({
        "docker": pc, "discos": pc, "raid": pc, "cortafuegos": pc, "red": pc, "vpn": pc, "smb": pc,
        "vms": pc, "energia": pc, "sedes": pc, "tunel": pc, "agentes": pc, "apps_android": true,
        // Las nubes necesitan rclone y el ayudante del sistema (root, systemd): en el teléfono no hay.
        "nubes": pc,
    })
}

const SIN_ANDROID: &[&str] = &[
    "/api/docker", "/api/tienda", "/api/smb", "/api/vms", "/api/vpn", "/api/tailscale", "/api/sedes", "/api/tunel",
    "/api/sistema/cortafuegos", "/api/sistema/discos", "/api/sistema/raid", "/api/sistema/red", "/api/nfs", "/api/sistema/ssh", "/api/complementos", "/api/sincronizar", "/api/forgejo",
    "/api/monitoreo/smart", "/api/monitoreo/ups", "/api/nubes",
];

fn falta_en_android(metodo: &Method, ruta: &str) -> bool {
    let bajo = |p: &str| ruta.strip_prefix(p).is_some_and(|r| r.is_empty() || r.starts_with('/'));
    // La lista de agentes se deja leer (vacía): la usan otras pantallas. Crearlos o usarlos, no.
    SIN_ANDROID.iter().any(|p| bajo(p)) || (bajo("/api/agentes") && *metodo != Method::GET)
}

pub async fn capa(p: Request, sigue: Next) -> Response {
    if es_android() && falta_en_android(p.method(), p.uri().path()) {
        return (StatusCode::NOT_IMPLEMENTED, Json(json!({ "error": "Esto no está disponible cuando el servidor es un teléfono", "motivo": "android" }))).into_response();
    }
    sigue.run(p).await
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn donde_escucha() {
        let ver = |p, a, u| escucha(p, a, u).map(|i| i.to_string());
        assert_eq!(ver(None, false, false).unwrap(), "0.0.0.0");
        assert_eq!(ver(None, true, true).unwrap(), "127.0.0.1");
        assert_eq!(ver(Some("0.0.0.0"), true, true).unwrap(), "0.0.0.0");
        assert_eq!(ver(Some("0.0.0.0"), true, false).unwrap(), "127.0.0.1", "sin cuenta no se abre a la red");
        assert!(ver(Some("todas"), true, true).is_err());
    }

    #[test]
    fn lo_que_no_hay_en_el_telefono() {
        for r in ["/api/docker/contenedores", "/api/vms", "/api/sistema/red/dns", "/api/vpn/activar"] {
            assert!(falta_en_android(&Method::GET, r), "{r}");
        }
        for r in ["/api/sistema", "/api/notas", "/api/agentes", "/api/monitoreo", "/api/accesos/desde-docker", "/api/vmsx", "/"] {
            assert!(!falta_en_android(&Method::GET, r), "{r}");
        }
        assert!(falta_en_android(&Method::POST, "/api/agentes"));
        assert_eq!(capacidades(true)["docker"], false);
        assert_eq!(capacidades(false)["docker"], true);
    }
}
