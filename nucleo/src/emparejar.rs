//! Equipos administrados: vincular un equipo de la red sin escribir órdenes (README, «Por hacer: equipos administrados»).
//!
//! Lado del equipo (`crewdeck equipo` sin vincular): se anuncia por mDNS (`_crewdeck._tcp`, `tipo=equipo`), escucha en
//! el puerto 8091 y guarda un código de 6 dígitos que solo se ve en el propio equipo (`sudo crewdeck-equipo equipo codigo`,
//! el registro del servicio o la salida del instalador). Quien sepa el código le manda la dirección de su Crewdeck y un
//! código de un solo uso de ese Crewdeck; el equipo se vincula con el flujo de siempre (M6), deja de anunciarse y cierra
//! el puerto. Cinco códigos equivocados → código nuevo.
//!
//! Lado del servidor: `GET /api/equipos/encontrados` (busca 3 s en la red) y `POST /api/equipos/encontrados/vincular`.

use crate::api::{admin, error, Estado, R};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

pub const SERVICIO: &str = "_crewdeck._tcp.local.";
pub const PUERTO: u16 = 8091;
const CODIGO: &str = "/etc/crewdeck-equipo/emparejar.codigo";
const MAX_FALLOS: u32 = 5;
/// Revisión externa, punto 11: el código caduca y, tras cada 5 fallos, hay que esperar cada vez más.
const CADUCA: Duration = Duration::from_secs(30 * 60);
const ESPERA_MAX: Duration = Duration::from_secs(3600);

// ---------- Lado del equipo ----------

fn codigo_nuevo() -> String {
    use rand::Rng;
    // 8 cifras (antes 6): con la espera creciente, adivinarlo desde la red ya no es viable.
    let c = format!("{:08}", rand::thread_rng().gen_range(0..100_000_000u32));
    escribir_codigo(&c);
    eprintln!("Código para vincular este equipo desde Crewdeck: {c}  (se puede volver a ver con: sudo crewdeck-equipo equipo codigo)");
    c
}

fn escribir_codigo(c: &str) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::create_dir_all("/etc/crewdeck-equipo");
    let _ = std::fs::set_permissions("/etc/crewdeck-equipo", std::fs::Permissions::from_mode(0o700));
    let tmp = format!("{CODIGO}.nuevo");
    if std::fs::write(&tmp, c).is_ok() {
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        let _ = std::fs::rename(&tmp, CODIGO);
    }
}

/// `crewdeck equipo codigo`
pub fn mostrar_codigo() {
    if std::path::Path::new("/etc/crewdeck-equipo/config.json").exists() {
        println!("Este equipo ya está vinculado. Para desvincularlo: sudo crewdeck-equipo equipo desconectar");
        return;
    }
    match std::fs::read_to_string(CODIGO) {
        Ok(c) => println!("Código para vincular este equipo: {}", c.trim()),
        Err(_) => {
            eprintln!("Aún no hay código: ¿está en marcha el servicio crewdeck-equipo? (y ejecútalo con sudo)");
            std::process::exit(1)
        }
    }
}

fn nombre_equipo() -> String {
    let n = sysinfo::System::host_name().unwrap_or_else(|| "equipo".into());
    let n: String = n.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(50).collect();
    if n.is_empty() { "equipo".into() } else { n }
}

fn sistema() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string())))
        .unwrap_or_default()
        .chars()
        .take(60)
        .collect()
}

fn info() -> Value {
    json!({ "crewdeck_equipo": true, "vinculado": false, "nombre": nombre_equipo(), "version": crate::VERSION,
            "arquitectura": std::env::consts::ARCH, "sistema": sistema() })
}

fn ufw(abrir: bool) {
    let activo = std::process::Command::new("ufw").arg("status").output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("Status: active"));
    if !activo {
        return;
    }
    for regla in [format!("{PUERTO}/tcp"), "5353/udp".to_string()] {
        let mut a: Vec<&str> = vec![];
        if !abrir {
            a.push("delete");
        }
        a.extend(["allow", regla.as_str()]);
        if abrir {
            a.extend(["comment", "Crewdeck: equipo sin vincular"]);
        }
        let _ = std::process::Command::new("ufw").args(&a).output();
    }
}

struct Espera {
    codigo: String,
    fallos: u32,
    /// Cuántas veces se llegó a 5 fallos (la espera se dobla cada vez).
    bloques: u32,
    hasta: Option<std::time::Instant>,
    creado: std::time::Instant,
}

#[derive(Deserialize)]
struct Pedido {
    codigo: String,
    servidor: String,
    codigo_servidor: String,
    /// La huella de la llave de Crewdeck (HTTPS), para fijarla desde el primer momento.
    #[serde(default)]
    huella: Option<String>,
}

fn iguales(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |x, (p, q)| x | (p ^ q)) == 0
}

fn url_valida(u: &str) -> bool {
    let resto = u.strip_prefix("http://").or_else(|| u.strip_prefix("https://"));
    resto.is_some_and(|r| !r.is_empty() && u.len() <= 200 && r.chars().all(|c| c.is_ascii_alphanumeric() || ".:-[]/".contains(c)))
}

/// Espera a que lo vinculen desde un Crewdeck de la red. Vuelve cuando ya hay configuración.
pub async fn esperar() {
    use axum::routing::{get, post};
    let estado = Arc::new(tokio::sync::Mutex::new(Espera { codigo: codigo_nuevo(), fallos: 0, bloques: 0, hasta: None, creado: std::time::Instant::now() }));
    let (listo_tx, listo_rx) = tokio::sync::watch::channel(false);
    let listo_tx = Arc::new(listo_tx);
    let app = axum::Router::new().route("/crewdeck-equipo", get(|| async { Json(info()) })).route(
        "/crewdeck-equipo/emparejar",
        post({
            let (estado, listo_tx) = (estado.clone(), listo_tx.clone());
            move |Json(p): Json<Pedido>| async move {
                // Un intento a la vez (y el candado se mantiene mientras se vincula).
                let mut g = estado.lock().await;
                let ahora = std::time::Instant::now();
                if let Some(h) = g.hasta.filter(|h| *h > ahora) {
                    let min = (h - ahora).as_secs().div_ceil(60);
                    return (StatusCode::TOO_MANY_REQUESTS, Json(json!({ "error": format!("Demasiados códigos equivocados: espera {min} min y mira el código nuevo en el equipo") })));
                }
                if ahora.duration_since(g.creado) > CADUCA {
                    g.codigo = codigo_nuevo();
                    g.creado = ahora;
                    g.fallos = 0;
                    return (StatusCode::FORBIDDEN, Json(json!({ "error": "El código caducó (dura 30 min): mira el nuevo en el equipo" })));
                }
                let codigo_ok = iguales(p.codigo.trim(), &g.codigo);
                if !codigo_ok {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    g.fallos += 1;
                    if g.fallos >= MAX_FALLOS {
                        g.bloques += 1;
                        let espera = Duration::from_secs(60u64.saturating_mul(1 << g.bloques.min(12).saturating_sub(1))).min(ESPERA_MAX);
                        eprintln!("Demasiados códigos equivocados: código nuevo y {} min de espera.", espera.as_secs() / 60);
                        g.codigo = codigo_nuevo();
                        g.creado = ahora;
                        g.fallos = 0;
                        g.hasta = Some(ahora + espera);
                    }
                    return (StatusCode::FORBIDDEN, Json(json!({ "error": "Código equivocado: míralo en el propio equipo" })));
                }
                let servidor = p.servidor.trim().trim_end_matches('/').to_string();
                if !url_valida(&servidor) || p.codigo_servidor.len() != 8 || !p.codigo_servidor.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return (StatusCode::BAD_REQUEST, Json(json!({ "error": "Datos del servidor no válidos" })));
                }
                match crate::modo_equipo::vincular(&servidor, &p.codigo_servidor, p.huella.as_deref()).await {
                    Ok(v) => {
                        let _ = std::fs::remove_file(CODIGO);
                        let _ = listo_tx.send(true);
                        (StatusCode::OK, Json(json!({ "ok": true, "id": v["id"], "nombre": v["nombre"] })))
                    }
                    Err(m) => (StatusCode::BAD_GATEWAY, Json(json!({ "error": m }))),
                }
            }
        }),
    );
    let escucha = loop {
        match tokio::net::TcpListener::bind(("0.0.0.0", PUERTO)).await {
            Ok(l) => break l,
            Err(x) => {
                eprintln!("No se pudo abrir el puerto {PUERTO} para vincular ({x}); reintento en 30 s.");
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        }
    };
    ufw(true);
    // Anuncio por mDNS mientras espera.
    let mdns = anunciar();
    let mut rx = listo_rx.clone();
    let _ = axum::serve(escucha, app)
        .with_graceful_shutdown(async move {
            let _ = rx.wait_for(|v| *v).await;
            // Que la respuesta llegue antes de cerrar.
            tokio::time::sleep(Duration::from_millis(500)).await;
        })
        .await;
    if let Some((d, nombre)) = mdns {
        let _ = d.unregister(&nombre).map(|r| r.recv_timeout(Duration::from_secs(2)));
        let _ = d.shutdown();
    }
    ufw(false);
    println!("Vinculado: deja de anunciarse en la red.");
}

fn anunciar() -> Option<(mdns_sd::ServiceDaemon, String)> {
    let d = mdns_sd::ServiceDaemon::new().map_err(|x| eprintln!("mDNS: {x}")).ok()?;
    let nombre = nombre_equipo();
    let props = [("tipo", "equipo"), ("version", crate::VERSION), ("arq", std::env::consts::ARCH)];
    let s = mdns_sd::ServiceInfo::new(SERVICIO, &nombre, &format!("{nombre}.local."), "", PUERTO, &props[..])
        .map_err(|x| eprintln!("mDNS: {x}"))
        .ok()?
        .enable_addr_auto();
    let completo = s.get_fullname().to_string();
    d.register(s).map_err(|x| eprintln!("mDNS: {x}")).ok()?;
    println!("Anunciándose en la red como «{nombre}» (esperando a que lo vinculen).");
    Some((d, completo))
}

// ---------- Lado del servidor ----------

/// Busca equipos sin vincular durante `segundos`: (nombre, ip, puerto).
fn buscar(segundos: u64) -> Vec<(String, std::net::Ipv4Addr, u16)> {
    let Ok(d) = mdns_sd::ServiceDaemon::new() else { return vec![] };
    let Ok(rx) = d.browse(SERVICIO) else { return vec![] };
    let hasta = std::time::Instant::now() + Duration::from_secs(segundos);
    let mut v: Vec<(String, std::net::Ipv4Addr, u16)> = vec![];
    while let Some(queda) = hasta.checked_duration_since(std::time::Instant::now()) {
        let Ok(ev) = rx.recv_timeout(queda) else { break };
        if let mdns_sd::ServiceEvent::ServiceResolved(s) = ev {
            if s.get_property_val_str("tipo") != Some("equipo") {
                continue;
            }
            let nombre = s.get_fullname().split("._crewdeck").next().unwrap_or("").to_string();
            for ip in s.get_addresses_v4() {
                if ip.is_private() && !v.iter().any(|x| x.1 == *ip) {
                    v.push((nombre.clone(), *ip, s.get_port()));
                }
            }
        }
    }
    let _ = d.stop_browse(SERVICIO);
    let _ = d.shutdown();
    v
}

fn mis_ips() -> Vec<std::net::Ipv4Addr> {
    let o = std::process::Command::new("ip").args(["-4", "-o", "addr", "show"]).output();
    let s = o.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    s.lines().filter_map(|l| l.split_whitespace().skip_while(|w| *w != "inet").nth(1)?.split('/').next()?.parse().ok()).collect()
}

async fn curl_json(url: &str, cuerpo: Option<&Value>, segundos: u64) -> Result<Value, String> {
    crate::modo_equipo::http(url, None, cuerpo, segundos).await
}

pub async fn encontrados(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let mias = mis_ips();
    let halladas = tokio::task::spawn_blocking(|| buscar(3)).await.unwrap_or_default();
    let mut lista = vec![];
    for (nombre, ip, puerto) in halladas.into_iter().filter(|x| !mias.contains(&x.1)) {
        // Se le pregunta a él: así sale solo lo que de verdad responde.
        if let Ok(i) = curl_json(&format!("http://{ip}:{puerto}/crewdeck-equipo"), None, 3).await {
            if i["crewdeck_equipo"] == true && i["vinculado"] == false {
                lista.push(json!({ "nombre": i["nombre"].as_str().unwrap_or(&nombre), "host": ip.to_string(), "puerto": puerto,
                                   "version": i["version"], "arquitectura": i["arquitectura"], "sistema": i["sistema"] }));
            }
        }
    }
    Ok(Json(json!({ "encontrados": lista })))
}

#[derive(Deserialize)]
pub struct Vincular {
    host: String,
    #[serde(default)]
    puerto: Option<u16>,
    codigo: String,
    #[serde(default)]
    nombre: String,
}

/// Mi IP vista desde `destino` (la de la interfaz por la que se llega a él).
fn mi_ip_hacia(destino: std::net::Ipv4Addr) -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect((destino, 9)).ok()?;
    Some(s.local_addr().ok()?.ip())
}

pub async fn vincular(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Vincular>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let ip: std::net::Ipv4Addr = p.host.trim().parse().map_err(|_| error(StatusCode::BAD_REQUEST, "Dirección del equipo no válida"))?;
    if !ip.is_private() {
        return Err(error(StatusCode::BAD_REQUEST, "Solo equipos de la red de casa"));
    }
    let puerto = p.puerto.unwrap_or(PUERTO);
    let codigo = p.codigo.trim().to_string();
    let codigo: String = codigo.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    // 8 números (6 en equipos con una versión anterior).
    if !matches!(codigo.len(), 6 | 8) || !codigo.chars().all(|c| c.is_ascii_digit()) {
        return Err(error(StatusCode::BAD_REQUEST, "El código son 8 números (sale en el propio equipo)"));
    }
    let mia = mi_ip_hacia(ip).ok_or_else(|| error(StatusCode::BAD_GATEWAY, "No hay camino hacia ese equipo"))?;
    let huella = crate::tls::huella();
    let servidor = format!("{}://{mia}:{}", if huella.is_some() { "https" } else { "http" }, e.0.config.puerto);
    let nombre = p.nombre.trim().chars().take(60).collect::<String>();
    let codigo_servidor = crate::equipo_agente::nuevo_codigo(&nombre);
    let r = curl_json(&format!("http://{ip}:{puerto}/crewdeck-equipo/emparejar"), Some(&json!({ "codigo": codigo, "servidor": servidor, "codigo_servidor": codigo_servidor, "huella": huella })), 45).await;
    crate::equipo_agente::olvidar_codigo(&codigo_servidor);
    match r {
        Ok(v) => {
            let n = v["nombre"].as_str().unwrap_or("?").to_string();
            crate::bitacora::anotar(&e, "equipo", &format!("{} vinculó el equipo {n} ({ip}) desde «Encontrados en tu red»", yo.usuario), json!({ "ruta": "equipos", "equipo": v["id"] }));
            Ok(Json(json!({ "id": v["id"], "nombre": n })))
        }
        Err(m) if m.starts_with("403") => Err(error(StatusCode::FORBIDDEN, "Código equivocado o caducado: míralo en el propio equipo (tras 5 intentos cambia)")),
        Err(m) if m.starts_with("429") => Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados códigos equivocados: el equipo pide esperar unos minutos (y luego muestra un código nuevo)")),
        Err(m) => Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo vincular: {m}"))),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn validaciones() {
        assert!(iguales("123456", "123456"));
        assert!(!iguales("123456", "123457"));
        assert!(!iguales("12345", "123456"));
        assert!(url_valida("http://192.168.0.10:8080"));
        assert!(url_valida("https://crewdeck.casa.org"));
        assert!(!url_valida("file:///etc/passwd"));
        assert!(!url_valida("http://x\" -o /tmp/y"));
        assert!(!url_valida("http://"));
    }
}
