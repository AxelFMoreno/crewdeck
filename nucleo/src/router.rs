//! Encargo 60: acceso «Mi router» (decisión del proyecto, 2026-12-21). Crewdeck detecta la puerta de enlace de la red de
//! casa y la ofrece en Inicio como un acceso de «Mis apps» (tipo red de casa), que se abre por el intermediario como
//! cualquier otro: también desde fuera, con el túnel o la VPN. No guarda claves del router ni entra en él.
//!
//! - `GET /api/accesos/router` → {puerta, url, responde, ya, descartado} (administradores).
//! - `POST /api/accesos/router {compartido}` → crea «Mi router» y enciende «Mis apps» para quien lo añade.
//! - `POST /api/accesos/router/descartar` → «No, gracias» (por puerta: un router nuevo se vuelve a ofrecer).
//!
//! Para las pruebas, `CREWDECK_PUERTA=host:puerto` sustituye a la puerta de enlace detectada.

use crate::api::{admin, error, Estado, R};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::Ipv4Addr;
use std::time::Duration;

/// La primera ruta por defecto IPv4 con puerta de enlace privada (salida de `ip -j route`).
pub(crate) fn puerta_de(rutas_json: &str) -> Option<Ipv4Addr> {
    let rutas: Vec<Value> = serde_json::from_str(rutas_json).ok()?;
    rutas
        .iter()
        .filter(|r| r["dst"] == "default")
        .filter_map(|r| r["gateway"].as_str()?.parse::<Ipv4Addr>().ok())
        .find(|ip| ip.is_private())
}

/// (host, puertos a probar): la de las pruebas, o la detectada con los puertos 80 y 443.
async fn destino() -> Option<(String, Vec<u16>)> {
    if let Ok(p) = std::env::var("CREWDECK_PUERTA") {
        let (h, pu) = p.rsplit_once(':')?;
        return Some((h.to_string(), vec![pu.parse().ok()?]));
    }
    let o = tokio::process::Command::new("ip").args(["-j", "route", "show", "default"]).output().await.ok()?;
    let ip = puerta_de(&String::from_utf8_lossy(&o.stdout))?;
    Some((ip.to_string(), vec![80, 443]))
}

/// La dirección que abre su página: http en el 80, https en el 443, o el puerto que respondió.
fn url_de(host: &str, puerto: u16) -> String {
    match puerto {
        80 => format!("http://{host}"),
        443 => format!("https://{host}"),
        p => format!("http://{host}:{p}"),
    }
}

/// Prueba los puertos (1,5 s cada uno) y devuelve la dirección del primero que acepta la conexión.
async fn probar(host: &str, puertos: &[u16]) -> Option<String> {
    for p in puertos {
        if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_millis(1500), tokio::net::TcpStream::connect((host, *p))).await {
            return Some(url_de(host, *p));
        }
    }
    None
}

/// GET /api/accesos/router
pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    let Some((host, puertos)) = destino().await else {
        return Ok(Json(json!({ "puerta": null })));
    };
    let url = probar(&host, &puertos).await;
    let ya = crate::accesos::hay_local_en(&e, u.id, &host);
    let descartado = crate::accesos::preferencia(&e, u.id, "router_descartado").and_then(|v| v.as_str().map(String::from)).as_deref() == Some(host.as_str());
    Ok(Json(json!({ "puerta": host, "url": url.clone().unwrap_or_else(|| url_de(&host, puertos[0])), "responde": url.is_some(), "ya": ya, "descartado": descartado })))
}

#[derive(Deserialize)]
pub struct Nuevo {
    #[serde(default)]
    compartido: bool,
}

/// POST /api/accesos/router {compartido} → 201 con el acceso.
pub async fn anadir(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Nuevo>) -> R<(StatusCode, Json<Value>)> {
    let u = admin(&e, &h)?;
    let (host, puertos) = destino().await.ok_or_else(|| error(StatusCode::NOT_FOUND, "No se encontró la puerta de enlace de la red"))?;
    if crate::accesos::hay_local_en(&e, u.id, &host) {
        return Err(error(StatusCode::CONFLICT, "Tu router ya está en Mis apps"));
    }
    let url = probar(&host, &puertos).await.ok_or_else(|| error(StatusCode::BAD_GATEWAY, &format!("El router ({host}) no responde por la web: quizá su página está apagada o usa otro puerto. Añádelo a mano en Ajustes → Mis apps.")))?;
    let acceso = crate::accesos::crear_local(&e, &u, "Mi router", &url, p.compartido, &h)?;
    crate::accesos::poner_preferencia(&e, u.id, "mis_apps", &json!(true))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} añadió «Mi router» ({url}) a Mis apps{}", u.usuario, if p.compartido { " de toda la casa" } else { "" }), json!({ "ruta": "ajustes" }));
    Ok((StatusCode::CREATED, Json(acceso)))
}

/// POST /api/accesos/router/descartar
pub async fn descartar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    let (host, _) = destino().await.ok_or_else(|| error(StatusCode::NOT_FOUND, "No se encontró la puerta de enlace de la red"))?;
    crate::accesos::poner_preferencia(&e, u.id, "router_descartado", &json!(host))?;
    Ok(Json(json!({ "descartado": host })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn puerta_de_enlace() {
        let r = r#"[{"dst":"default","gateway":"192.168.0.1","dev":"enp1s0","protocol":"dhcp","prefsrc":"192.168.0.10","metric":100},
                    {"dst":"192.168.0.0/24","dev":"enp1s0","protocol":"kernel","scope":"link","prefsrc":"192.168.0.10"}]"#;
        assert_eq!(puerta_de(r), Some(Ipv4Addr::new(192, 168, 0, 1)));
        // Una VPN con puerta pública por delante: se salta y se queda con la de casa.
        let r = r#"[{"dst":"default","gateway":"8.8.8.8","dev":"tun0"},{"dst":"default","gateway":"10.0.0.1","dev":"wlan0"}]"#;
        assert_eq!(puerta_de(r), Some(Ipv4Addr::new(10, 0, 0, 1)));
        assert_eq!(puerta_de(r#"[{"dst":"default","dev":"wg0"}]"#), None);
        assert_eq!(puerta_de("[]"), None);
        assert_eq!(puerta_de("basura"), None);
        assert_eq!(url_de("192.168.0.1", 80), "http://192.168.0.1");
        assert_eq!(url_de("192.168.0.1", 443), "https://192.168.0.1");
        assert_eq!(url_de("127.0.0.1", 18500), "http://127.0.0.1:18500");
    }
}
