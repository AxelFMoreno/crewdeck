//! Fase 5, X3: VPN propia con WireGuard (DISENO §5.27). Entrar a Crewdeck y a la red de casa desde fuera sin abrir
//! más que un puerto UDP: una configuración (y un QR) por dispositivo, solo la red de casa por la VPN (*split tunnel*)
//! salvo que se pida todo el tráfico, y quién está conectado.
//!
//! Reparto de confianza:
//! - El núcleo (sin privilegios) guarda los dispositivos (nombre, IP y clave **pública**) y genera las claves de cada
//!   dispositivo con `wg genkey`: la privada va solo en la configuración que se muestra una vez y **no se guarda**.
//! - El ayudante (root) guarda la clave del servidor (`/etc/crewdeck/vpn/servidor.clave`, 600), escribe
//!   `/etc/wireguard/crewdeck0.conf` (600) a partir de datos que **valida por su cuenta**, enciende `wg-quick@crewdeck0`,
//!   el reenvío de paquetes, el NAT hacia la red de casa y, si el cortafuegos está activo, sus reglas.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::Path as Ruta;
use std::time::Duration;

const IFACE: &str = "crewdeck0";
const DIR_ROOT: &str = "/etc/crewdeck/vpn";
const CONF: &str = "/etc/wireguard/crewdeck0.conf";
/// Solo los pares, para `wg syncconf` (sin «.conf» para que wg-quick no lo tome por otra interfaz).
const PARES: &str = "/etc/wireguard/crewdeck0.pares";
const SYSCTL: &str = "/etc/sysctl.d/99-crewdeck-vpn.conf";
/// Reglas de las sedes enlazadas (4b, sedes.rs), en formato de `iptables-restore -n`.
const SEDES: &str = "/etc/wireguard/crewdeck0.sedes";
const PUERTO: u16 = 51820;
const SUBRED: &str = "10.73.0.0/24";
const MAX_DISPOSITIVOS: usize = 200;
/// Sin saludo en este tiempo, el dispositivo se da por desconectado (WireGuard saluda cada 2 min si hay tráfico).
const CONECTADO_SEG: i64 = 180;

// =====================================================================
// Validaciones (las usan el núcleo y el ayudante)
// =====================================================================

/// Clave de WireGuard: 32 bytes en base64 (44 caracteres, termina en «=»).
pub(crate) fn clave_valida(k: &str) -> bool {
    k.len() == 44 && k.ends_with('=') && k[..43].chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/')
}

fn ipv4(s: &str) -> Option<[u8; 4]> {
    let p: Vec<&str> = s.split('.').collect();
    if p.len() != 4 {
        return None;
    }
    let mut o = [0u8; 4];
    for (i, x) in p.iter().enumerate() {
        if x.is_empty() || x.len() > 3 || !x.chars().all(|c| c.is_ascii_digit()) || (x.len() > 1 && x.starts_with('0')) {
            return None;
        }
        o[i] = x.parse().ok()?;
    }
    Some(o)
}

/// Subred privada /24 para la VPN («10.73.0.0/24»): devuelve los tres primeros octetos.
pub(crate) fn subred_valida(s: &str) -> Option<[u8; 3]> {
    let (ip, pref) = s.split_once('/')?;
    let o = ipv4(ip)?;
    let privada = o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168);
    (pref == "24" && o[3] == 0 && privada).then_some([o[0], o[1], o[2]])
}

/// IP de un dispositivo dentro de la subred (de .2 a .254; la .1 es del servidor).
fn ip_en_subred(ip: &str, s: [u8; 3]) -> bool {
    ipv4(ip).is_some_and(|o| o[..3] == s && (2..=254).contains(&o[3]))
}

/// Dirección con la que los dispositivos llegan desde fuera: un nombre (DDNS) o una IPv4.
pub(crate) fn endpoint_valido(s: &str) -> bool {
    if s.is_empty() || s.len() > 253 {
        return false;
    }
    if ipv4(s).is_some() {
        return true;
    }
    let ok_etq = |e: &str| !e.is_empty() && e.len() <= 63 && !e.starts_with('-') && !e.ends_with('-') && e.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    s.contains('.') && s.split('.').all(ok_etq) && !s.chars().all(|c| c.is_ascii_digit() || c == '.')
}

fn nombre_iface_valido(s: &str) -> bool {
    (1..=15).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// ¿Se pisan dos redes IPv4 «a.b.c.d/n»?
fn se_pisan(a: &str, b: &str) -> bool {
    let red = |s: &str| -> Option<(u32, u32)> {
        let (ip, p) = s.split_once('/').unwrap_or((s, "32"));
        let o = ipv4(ip)?;
        let p: u32 = p.parse().ok().filter(|p| *p <= 32)?;
        let m = if p == 0 { 0 } else { u32::MAX << (32 - p) };
        Some((u32::from_be_bytes(o) & m, m))
    };
    match (red(a), red(b)) {
        (Some((x, mx)), Some((y, my))) => {
            let m = mx & my;
            x & m == y & m
        }
        _ => false,
    }
}

/// Redes de casa (las de la interfaz con la ruta por defecto, y las demás interfaces físicas con IPv4).
/// Se lee con `ip -j`, que no necesita root.
pub(crate) fn redes_de_casa() -> (Option<String>, Vec<String>, Option<String>) {
    let ruta: Vec<Value> = crate::ayudante::orden("ip", &["-j", "-4", "route", "show", "default"], None).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let dev = ruta.first().and_then(|r| r["dev"].as_str()).map(String::from);
    let puerta = ruta.first().and_then(|r| r["gateway"].as_str()).map(String::from);
    let mut redes = vec![];
    if let Some(d) = &dev {
        let dir: Vec<Value> = crate::ayudante::orden("ip", &["-j", "-4", "addr", "show", "dev", d], None).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        for a in dir.iter().flat_map(|x| x["addr_info"].as_array().cloned().unwrap_or_default()) {
            if let (Some(ip), Some(p)) = (a["local"].as_str(), a["prefixlen"].as_u64()) {
                if let Some(o) = ipv4(ip) {
                    let m = if p == 0 { 0 } else { u32::MAX << (32 - p as u32) };
                    let base = std::net::Ipv4Addr::from(u32::from_be_bytes(o) & m);
                    redes.push(format!("{base}/{p}"));
                }
            }
        }
    }
    (dev, redes, puerta)
}

// =====================================================================
// Ayudante (root)
// =====================================================================

fn clave_servidor() -> Result<(String, String), String> {
    let f = Ruta::new(DIR_ROOT).join("servidor.clave");
    let privada = match std::fs::read_to_string(&f) {
        Ok(s) if clave_valida(s.trim()) => s.trim().to_string(),
        _ => {
            std::fs::create_dir_all(DIR_ROOT).map_err(|e| e.to_string())?;
            let k = crate::ayudante::orden("wg", &["genkey"], None).map_err(|_| "Falta WireGuard en el equipo: instálalo con «sudo apt install wireguard-tools»".to_string())?.trim().to_string();
            if !clave_valida(&k) {
                return Err("wg genkey devolvió una clave rara".into());
            }
            escribir_600(&f, &format!("{k}\n"))?;
            k
        }
    };
    let publica = crate::ayudante::orden("wg", &["pubkey"], Some(&privada))?.trim().to_string();
    Ok((privada, publica))
}

fn escribir_600(f: &Ruta, texto: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = f.with_extension("tmp");
    let mut a = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
    a.write_all(texto.as_bytes()).map_err(|e| e.to_string())?;
    drop(a);
    std::fs::rename(&tmp, f).map_err(|e| e.to_string())
}

fn activa_root() -> bool {
    crate::ayudante::orden("systemctl", &["is-active", "--quiet", &format!("wg-quick@{IFACE}")], None).is_ok()
}

fn hay(prog: &str) -> bool {
    ["/usr/sbin/", "/usr/bin/", "/sbin/", "/bin/"].iter().any(|d| Ruta::new(&format!("{d}{prog}")).exists())
}

struct Pares {
    puerto: u16,
    subred: [u8; 3],
    pares: Vec<(String, String)>,
    /// Redes que lleva cada par además de su IP (las sedes): (clave, red).
    redes: Vec<(String, String)>,
    sedes: Vec<crate::sedes::SedeCentral>,
    panel: u16,
}

/// Lee y valida lo que manda el núcleo.
fn leer_pares(a: &Value) -> Result<Pares, String> {
    let puerto = a["puerto"].as_u64().filter(|p| (1024..=65535).contains(p)).ok_or("Puerto no válido (de 1024 a 65535)")? as u16;
    let subred = subred_valida(a["subred"].as_str().unwrap_or("")).ok_or("Subred no válida: una red privada /24, como 10.73.0.0/24")?;
    let mut pares = vec![];
    let (mut redes, mut sedes) = (vec![], vec![]);
    let mut vistas = std::collections::HashSet::new();
    for p in a["pares"].as_array().cloned().unwrap_or_default() {
        let (Some(k), Some(ip)) = (p["clave"].as_str(), p["ip"].as_str()) else { return Err("Dispositivo incompleto".into()) };
        if !clave_valida(k) || !ip_en_subred(ip, subred) || !vistas.insert(ip.to_string()) || !vistas.insert(k.to_string()) {
            return Err("Dispositivo no válido".into());
        }
        if !p["sede"].is_null() {
            let s = crate::sedes::leer_sede_central(ip, &p["sede"])?;
            if let Some(r) = crate::sedes::red_de(&s) {
                redes.push((k.to_string(), r));
            }
            sedes.push(s);
        }
        pares.push((k.to_string(), ip.to_string()));
    }
    if pares.len() > MAX_DISPOSITIVOS {
        return Err("Demasiados dispositivos".into());
    }
    let panel = a["panel"].as_u64().filter(|p| (1..=65535).contains(p)).unwrap_or(8080) as u16;
    Ok(Pares { puerto, subred, pares, redes, sedes, panel })
}

fn texto_pares(p: &Pares) -> String {
    p.pares
        .iter()
        .map(|(k, ip)| {
            let extra: String = p.redes.iter().filter(|(c, _)| c == k).map(|(_, r)| format!(", {r}")).collect();
            format!("\n[Peer]\nPublicKey = {k}\nAllowedIPs = {ip}/32{extra}\n")
        })
        .collect()
}

/// Escribe la configuración completa (la que usa wg-quick) y la de solo pares (para `wg syncconf` sin cortar a nadie).
fn escribir_conf(p: &Pares, privada: &str, lan: Option<&str>) -> Result<bool, String> {
    let s = p.subred;
    let red = format!("{}.{}.{}.0/24", s[0], s[1], s[2]);
    let nat = match lan.filter(|_| hay("iptables")) {
        Some(l) => format!(
            "PostUp = iptables -I FORWARD 1 -i %i -j ACCEPT; iptables -I FORWARD 1 -o %i -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT; iptables -t nat -A POSTROUTING -s {red} -o {l} -j MASQUERADE\n\
             PostUp = iptables-restore -n {SEDES}; iptables -I FORWARD 1 -i %i -j CREWDECK-SEDES; iptables -I INPUT 1 -i %i -j CREWDECK-SEDES; iptables -t nat -I PREROUTING 1 -i %i -j CREWDECK-SEDES-PRE\n\
             PostDown = iptables -D FORWARD -i %i -j ACCEPT; iptables -D FORWARD -o %i -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT; iptables -t nat -D POSTROUTING -s {red} -o {l} -j MASQUERADE\n\
             PostDown = iptables -D FORWARD -i %i -j CREWDECK-SEDES; iptables -D INPUT -i %i -j CREWDECK-SEDES; iptables -t nat -D PREROUTING -i %i -j CREWDECK-SEDES-PRE\n"
        ),
        None => String::new(),
    };
    let pares = texto_pares(p);
    escribir_600(Ruta::new(SEDES), &crate::sedes::reglas_central(&p.sedes, &format!("{}.{}.{}.1", s[0], s[1], s[2]), p.panel))?;
    let completa = format!(
        "# Lo escribe Crewdeck (Red > VPN): no lo edites a mano, se reescribe.\n[Interface]\nAddress = {}.{}.{}.1/24\nListenPort = {}\nPrivateKey = {privada}\n{nat}{pares}",
        s[0], s[1], s[2], p.puerto
    );
    std::fs::create_dir_all("/etc/wireguard").map_err(|e| e.to_string())?;
    escribir_600(Ruta::new(CONF), &completa)?;
    let solo = format!("[Interface]\nListenPort = {}\nPrivateKey = {privada}\n{pares}", p.puerto);
    // En /etc/wireguard: el perfil de AppArmor de Ubuntu no deja a `wg` leer en otro sitio.
    escribir_600(Ruta::new(PARES), &solo)?;
    Ok(!nat.is_empty())
}

/// Con la VPN en marcha: reglas de las sedes, sus saltos (por si la VPN arrancó con una versión anterior) y las rutas
/// de sus redes (`wg syncconf` no las pone; wg-quick solo al arrancar).
fn sedes_en_vivo(p: &Pares) -> Result<(), String> {
    if !hay("iptables-restore") {
        return Ok(());
    }
    crate::ayudante::orden("iptables-restore", &["-n", SEDES], None)?;
    for (tabla, cadena, salto) in [("filter", "FORWARD", "CREWDECK-SEDES"), ("filter", "INPUT", "CREWDECK-SEDES"), ("nat", "PREROUTING", "CREWDECK-SEDES-PRE")] {
        if crate::ayudante::orden("iptables", &["-t", tabla, "-C", cadena, "-i", IFACE, "-j", salto], None).is_err() {
            crate::ayudante::orden("iptables", &["-t", tabla, "-I", cadena, "1", "-i", IFACE, "-j", salto], None)?;
        }
    }
    let quiero: Vec<&str> = p.redes.iter().map(|(_, r)| r.as_str()).collect();
    for r in &quiero {
        crate::ayudante::orden("ip", &["-4", "route", "replace", r, "dev", IFACE], None)?;
    }
    let rutas: Vec<Value> = crate::ayudante::orden("ip", &["-j", "-4", "route", "show", "dev", IFACE], None).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let propia = format!("{}.{}.{}.0/24", p.subred[0], p.subred[1], p.subred[2]);
    for d in rutas.iter().filter_map(|r| r["dst"].as_str()) {
        if d != propia && !quiero.contains(&d) && d.contains('/') {
            let _ = crate::ayudante::orden("ip", &["-4", "route", "del", d, "dev", IFACE], None);
        }
    }
    Ok(())
}

fn ufw_activo() -> bool {
    hay("ufw") && crate::ayudante::orden("ufw", &["status"], None).is_ok_and(|s| s.lines().next().is_some_and(|l| l.contains("active") && !l.contains("inactive")))
}

fn ufw_abrir(puerto: u16) -> Result<(), String> {
    crate::ayudante::orden("ufw", &["allow", &format!("{puerto}/udp"), "comment", "Crewdeck: VPN"], None)?;
    crate::ayudante::orden("ufw", &["allow", "in", "on", IFACE, "comment", "Crewdeck: VPN"], None)?;
    crate::ayudante::orden("ufw", &["route", "allow", "in", "on", IFACE, "comment", "Crewdeck: VPN"], None)?;
    Ok(())
}

fn ufw_cerrar(puerto: u16) {
    let _ = crate::ayudante::orden("ufw", &["delete", "allow", &format!("{puerto}/udp")], None);
    let _ = crate::ayudante::orden("ufw", &["delete", "allow", "in", "on", IFACE], None);
    let _ = crate::ayudante::orden("ufw", &["route", "delete", "allow", "in", "on", IFACE], None);
}

/// `wg show crewdeck0 dump`: pares con su último saludo, tráfico y desde dónde llegan.
fn dump_root() -> Vec<Value> {
    let Ok(s) = crate::ayudante::orden("wg", &["show", IFACE, "dump"], None) else { return vec![] };
    s.lines()
        .skip(1)
        .filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            (c.len() >= 8).then(|| {
                json!({ "clave": c[0], "desde": if c[2] == "(none)" { Value::Null } else { json!(c[2]) },
                        "saludo": c[4].parse::<i64>().unwrap_or(0), "recibido": c[5].parse::<u64>().unwrap_or(0), "enviado": c[6].parse::<u64>().unwrap_or(0) })
            })
        })
        .collect()
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    match accion {
        "vpn_estado" => {
            let instalada = hay("wg") && hay("wg-quick");
            let activa = instalada && activa_root();
            let publica = if instalada && Ruta::new(DIR_ROOT).join("servidor.clave").exists() { clave_servidor().ok().map(|x| x.1) } else { None };
            let reenvio = std::fs::read_to_string("/proc/sys/net/ipv4/ip_forward").is_ok_and(|s| s.trim() == "1");
            Ok(json!({ "instalada": instalada, "activa": activa, "publica": publica, "pares": if activa { dump_root() } else { vec![] }, "reenvio": reenvio, "ufw": ufw_activo(), "nat": hay("iptables") }))
        }
        "vpn_activar" => {
            if !(hay("wg") && hay("wg-quick")) {
                return Err("Falta WireGuard en el equipo: instálalo con «sudo apt install wireguard-tools»".into());
            }
            let p = leer_pares(a)?;
            let red = format!("{}.{}.{}.0/24", p.subred[0], p.subred[1], p.subred[2]);
            // La subred no puede pisar otra red del equipo (casa, Docker, otras VPN).
            let rutas: Vec<Value> = crate::ayudante::orden("ip", &["-j", "-4", "route", "show"], None).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
            if let Some(r) = rutas.iter().filter(|r| r["dev"].as_str() != Some(IFACE)).filter_map(|r| r["dst"].as_str()).find(|d| *d != "default" && se_pisan(d, &red)) {
                return Err(format!("La subred {red} choca con una red que ya usa este equipo ({r}): elige otra"));
            }
            let (lan, _, _) = redes_de_casa();
            let lan = lan.filter(|l| nombre_iface_valido(l));
            let (privada, publica) = clave_servidor()?;
            let nat = escribir_conf(&p, &privada, lan.as_deref())?;
            escribir_600(Ruta::new(SYSCTL), "net.ipv4.ip_forward = 1\n")?;
            crate::ayudante::orden("sysctl", &["-q", "-w", "net.ipv4.ip_forward=1"], None)?;
            let ufw = ufw_activo();
            if ufw {
                if let Some(viejo) = a["puerto_anterior"].as_u64().filter(|x| *x != p.puerto as u64 && (1024..=65535).contains(x)) {
                    ufw_cerrar(viejo as u16);
                }
                ufw_abrir(p.puerto)?;
            }
            let u = format!("wg-quick@{IFACE}");
            crate::ayudante::orden("systemctl", &["enable", "--quiet", &u], None)?;
            crate::ayudante::orden("systemctl", &["restart", &u], None)?;
            if nat {
                sedes_en_vivo(&p)?;
            }
            Ok(json!({ "activa": true, "publica": publica, "nat": nat, "ufw": ufw }))
        }
        "vpn_pares" => {
            let p = leer_pares(a)?;
            let (privada, _) = clave_servidor()?;
            let (lan, _, _) = redes_de_casa();
            escribir_conf(&p, &privada, lan.as_deref().filter(|l| nombre_iface_valido(l)))?;
            if activa_root() {
                crate::ayudante::orden("wg", &["syncconf", IFACE, PARES], None)?;
                sedes_en_vivo(&p)?;
            }
            Ok(json!({ "pares": p.pares.len() }))
        }
        "vpn_apagar" => {
            let u = format!("wg-quick@{IFACE}");
            let _ = crate::ayudante::orden("systemctl", &["disable", "--now", "--quiet", &u], None);
            if let Some(pu) = a["puerto"].as_u64().filter(|x| (1024..=65535).contains(x)) {
                if ufw_activo() {
                    ufw_cerrar(pu as u16);
                }
            }
            // El reenvío se deja como lo pidió la VPN solo si nadie más lo necesita: aquí se quita nuestro archivo.
            let _ = std::fs::remove_file(SYSCTL);
            Ok(json!({ "activa": false }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

// =====================================================================
// Núcleo
// =====================================================================

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS vpn_dispositivos (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            nombre TEXT NOT NULL UNIQUE,
            ip TEXT NOT NULL UNIQUE,
            clave_publica TEXT NOT NULL UNIQUE,
            todo_trafico INTEGER NOT NULL DEFAULT 0,
            creado INTEGER NOT NULL,
            creado_por TEXT NOT NULL DEFAULT ''
         );",
    )
}

#[derive(Clone)]
struct Config {
    activa: bool,
    puerto: u16,
    subred: String,
    endpoint: String,
    dns: Vec<String>,
}

fn config(e: &Estado) -> Config {
    let v: Value = e.0.datos.ajuste("vpn").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    Config {
        activa: v["activa"] == true,
        puerto: v["puerto"].as_u64().map(|p| p as u16).unwrap_or(PUERTO),
        subred: v["subred"].as_str().unwrap_or(SUBRED).to_string(),
        endpoint: v["endpoint"].as_str().unwrap_or("").to_string(),
        dns: v["dns"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
    }
}

fn guardar_config(e: &Estado, c: &Config) -> R<()> {
    let v = json!({ "activa": c.activa, "puerto": c.puerto, "subred": c.subred, "endpoint": c.endpoint, "dns": c.dns });
    e.0.datos.poner_ajuste("vpn", &v.to_string()).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))
}

struct Dispositivo {
    id: i64,
    nombre: String,
    ip: String,
    clave: String,
    todo: bool,
    creado: i64,
    por: String,
}

fn dispositivos(e: &Estado) -> Vec<Dispositivo> {
    let c = e.0.datos.c();
    let Ok(mut s) = c.prepare("SELECT id, nombre, ip, clave_publica, todo_trafico, creado, creado_por FROM vpn_dispositivos ORDER BY nombre COLLATE NOCASE") else { return vec![] };
    s.query_map([], |r| Ok(Dispositivo { id: r.get(0)?, nombre: r.get(1)?, ip: r.get(2)?, clave: r.get(3)?, todo: r.get::<_, i64>(4)? != 0, creado: r.get(5)?, por: r.get(6)? }))
        .map(|f| f.flatten().collect())
        .unwrap_or_default()
}

fn args_pares(e: &Estado, c: &Config) -> Value {
    let mut pares: Vec<Value> = dispositivos(e).iter().map(|d| json!({ "clave": d.clave, "ip": d.ip })).collect();
    // Las sedes solo si siguen en esta subred (al cambiarla hay que volver a enlazarlas).
    if let Some(s) = subred_valida(&c.subred) {
        let pre = format!("{}.{}.{}.", s[0], s[1], s[2]);
        pares.extend(crate::sedes::pares_central(e).into_iter().filter(|p| p["ip"].as_str().is_some_and(|ip| ip.starts_with(&pre))));
    }
    json!({ "puerto": c.puerto, "subred": c.subred, "pares": pares, "panel": e.0.config.puerto })
}

/// Pares con la configuración guardada (para sedes.rs).
pub(crate) fn args_pares_actuales(e: &Estado) -> Value {
    args_pares(e, &config(e))
}

pub(crate) fn ips_dispositivos(e: &Estado) -> Vec<String> {
    dispositivos(e).into_iter().map(|d| d.ip).collect()
}

async fn pedir(accion: &str, args: Value) -> R<Value> {
    crate::ayudante::pedir(accion, args, Duration::from_secs(60)).await.map_err(|m| {
        let cod = if m.contains("no está en marcha") { StatusCode::SERVICE_UNAVAILABLE } else if m.contains("Falta WireGuard") { StatusCode::NOT_IMPLEMENTED } else { StatusCode::BAD_REQUEST };
        error(cod, &m)
    })
}

fn ahora() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Estado de la VPN, sus dispositivos (con si están conectados) y las recomendaciones que faltan.
pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let c = config(&e);
    let r = pedir("vpn_estado", json!({})).await?;
    let pares: Vec<Value> = r["pares"].as_array().cloned().unwrap_or_default();
    let t = ahora();
    let lista: Vec<Value> = dispositivos(&e)
        .iter()
        .map(|d| {
            let p = pares.iter().find(|p| p["clave"].as_str() == Some(&d.clave));
            let saludo = p.and_then(|p| p["saludo"].as_i64()).filter(|s| *s > 0);
            json!({
                "id": d.id, "nombre": d.nombre, "ip": d.ip, "todo_trafico": d.todo, "creado": d.creado, "creado_por": d.por,
                "conectado": saludo.is_some_and(|s| t - s < CONECTADO_SEG),
                "ultimo_saludo": saludo, "desde": p.map(|p| p["desde"].clone()).unwrap_or(Value::Null),
                "recibido": p.map(|p| p["recibido"].clone()).unwrap_or(json!(0)), "enviado": p.map(|p| p["enviado"].clone()).unwrap_or(json!(0)),
            })
        })
        .collect();
    let (_, casa, puerta) = redes_de_casa();
    let mut rec = vec![];
    if !yo.totp_activo {
        rec.push(json!({ "clave": "totp", "texto": "Activa la verificación en dos pasos en tu cuenta: con la VPN, cualquiera con un dispositivo tuyo llega a la pantalla de entrada." }));
    }
    if lista.iter().any(|d| d["todo_trafico"] == true) {
        rec.push(json!({ "clave": "todo", "texto": "Hay dispositivos que mandan todo su tráfico por la VPN: es más lento y gasta la conexión de casa. Si no lo necesitas, crea su configuración otra vez solo con la red de casa." }));
    }
    let viejo = t - 30 * 86400;
    if lista.iter().any(|d| d["creado"].as_i64().unwrap_or(t) < viejo && d["ultimo_saludo"].as_i64().map_or(true, |s| s < viejo)) {
        rec.push(json!({ "clave": "viejos", "texto": "Hay dispositivos que no se conectan desde hace más de un mes: si ya no los usas, quítalos." }));
    }
    Ok(Json(json!({
        "instalada": r["instalada"], "activa": c.activa && r["activa"] == true, "configurada": c.activa, "puerto": c.puerto, "subred": c.subred,
        "endpoint": c.endpoint, "dns": c.dns, "red_casa": casa, "puerta_enlace": puerta,
        "reenvio": r["reenvio"], "cortafuegos": r["ufw"], "nat": r["nat"], "dispositivos": lista, "recomendaciones": rec,
    })))
}

#[derive(Deserialize)]
pub struct Activar {
    mi_contrasena: String,
    endpoint: String,
    puerto: Option<u16>,
    subred: Option<String>,
    dns: Option<Vec<String>>,
}

fn validar_dns(d: &[String]) -> R<()> {
    if d.len() > 3 || d.iter().any(|x| ipv4(x).is_none()) {
        return Err(error(StatusCode::BAD_REQUEST, "DNS no válido: hasta tres direcciones IPv4"));
    }
    Ok(())
}

/// Enciende la VPN (o cambia puerto, subred o dirección). Con mi contraseña: abre un puerto hacia fuera.
pub async fn activar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Activar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let antes = config(&e);
    let endpoint = p.endpoint.trim().to_ascii_lowercase();
    if !endpoint_valido(&endpoint) {
        return Err(error(StatusCode::BAD_REQUEST, "Escribe la dirección pública de tu casa: su IP o un nombre (por ejemplo, de un DNS dinámico)"));
    }
    let puerto = p.puerto.unwrap_or(antes.puerto);
    if puerto < 1024 {
        return Err(error(StatusCode::BAD_REQUEST, "Puerto no válido (de 1024 a 65535)"));
    }
    let subred = p.subred.map(|s| s.trim().to_string()).unwrap_or(antes.subred.clone());
    if subred_valida(&subred).is_none() {
        return Err(error(StatusCode::BAD_REQUEST, "Subred no válida: una red privada /24, como 10.73.0.0/24"));
    }
    if subred != antes.subred && (!dispositivos(&e).is_empty() || !crate::sedes::ips_usadas(&e).is_empty()) {
        return Err(error(StatusCode::CONFLICT, "Para cambiar la subred quita antes los dispositivos y las sedes (sus configuraciones usan la subred actual)"));
    }
    let dns = p.dns.unwrap_or(antes.dns.clone());
    validar_dns(&dns)?;
    let nueva = Config { activa: true, puerto, subred, endpoint, dns };
    let mut args = args_pares(&e, &nueva);
    if antes.activa {
        args["puerto_anterior"] = json!(antes.puerto);
    }
    let r = pedir("vpn_activar", args).await?;
    guardar_config(&e, &nueva)?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} encendió la VPN (puerto {}/udp)", yo.usuario, nueva.puerto), json!({ "ruta": "red" }));
    Ok(Json(json!({ "activa": true, "nat": r["nat"], "cortafuegos": r["ufw"] })))
}

#[derive(Deserialize)]
pub struct Cambio {
    endpoint: Option<String>,
    dns: Option<Vec<String>>,
}

/// Cambia lo que solo afecta a las configuraciones nuevas (dirección pública y DNS): no toca el servidor.
pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Cambio>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let mut c = config(&e);
    if let Some(x) = p.endpoint {
        let x = x.trim().to_ascii_lowercase();
        if !endpoint_valido(&x) {
            return Err(error(StatusCode::BAD_REQUEST, "Dirección no válida"));
        }
        c.endpoint = x;
    }
    if let Some(d) = p.dns {
        validar_dns(&d)?;
        c.dns = d;
    }
    guardar_config(&e, &c)?;
    Ok(Json(json!({ "endpoint": c.endpoint, "dns": c.dns })))
}

#[derive(Deserialize)]
pub struct ConContrasena {
    mi_contrasena: String,
}

pub async fn apagar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConContrasena>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let mut c = config(&e);
    pedir("vpn_apagar", json!({ "puerto": c.puerto })).await?;
    c.activa = false;
    guardar_config(&e, &c)?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} apagó la VPN", yo.usuario), json!({ "ruta": "red" }));
    Ok(Json(json!({ "activa": false })))
}

#[derive(Deserialize)]
pub struct NuevoDispositivo {
    nombre: String,
    #[serde(default)]
    todo_trafico: bool,
}

fn nombre_valido(n: &str) -> bool {
    let n = n.trim();
    !n.is_empty() && n.chars().count() <= 40 && !n.chars().any(|c| c.is_control())
}

/// Lo que el dispositivo manda por la VPN: la subred de la VPN y la red de casa, o todo.
fn permitidas(subred: &str, todo: bool, casa: &[String]) -> Vec<String> {
    if todo {
        return vec!["0.0.0.0/0".into(), "::/0".into()];
    }
    let mut v = vec![subred.to_string()];
    v.extend(casa.iter().filter(|r| !se_pisan(r, subred)).cloned());
    v
}

/// Texto de la configuración de un dispositivo (lo que se importa en la app de WireGuard).
fn texto_cliente(c: &Config, publica_servidor: &str, privada: &str, ip: &str, todo: bool, casa: &[String]) -> String {
    let permitidas = permitidas(&c.subred, todo, casa);
    let dns = if c.dns.is_empty() { String::new() } else { format!("DNS = {}\n", c.dns.join(", ")) };
    format!(
        "[Interface]\nPrivateKey = {privada}\nAddress = {ip}/32\n{dns}\n[Peer]\nPublicKey = {publica_servidor}\nEndpoint = {}:{}\nAllowedIPs = {}\nPersistentKeepalive = 25\n",
        c.endpoint,
        c.puerto,
        permitidas.join(", ")
    )
}

/// Crea un dispositivo: genera sus claves, lo añade al servidor y devuelve **una sola vez** su configuración y el QR.
pub async fn nuevo(State(e): State<Estado>, h: HeaderMap, Json(p): Json<NuevoDispositivo>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let c = config(&e);
    if !c.activa {
        return Err(error(StatusCode::CONFLICT, "Enciende la VPN antes de añadir dispositivos"));
    }
    let nombre = p.nombre.trim().to_string();
    if !nombre_valido(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Ponle un nombre de hasta 40 letras (por ejemplo, «Celular de Lucas»)"));
    }
    if dispositivos(&e).iter().any(|d| d.nombre.eq_ignore_ascii_case(&nombre)) {
        return Err(error(StatusCode::CONFLICT, "Ya hay un dispositivo con ese nombre"));
    }
    // Claves del dispositivo: la privada no se guarda en ningún sitio.
    let privada = crate::ayudante::orden("wg", &["genkey"], None).map_err(|_| error(StatusCode::NOT_IMPLEMENTED, "Falta WireGuard en el equipo"))?.trim().to_string();
    let publica = crate::ayudante::orden("wg", &["pubkey"], Some(&privada)).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?.trim().to_string();
    if !clave_valida(&privada) || !clave_valida(&publica) {
        return Err(error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudieron generar las claves"));
    }
    let (id, ip) = alta_par(&e, &nombre, &publica, p.todo_trafico, &yo.usuario).await?;
    let r = pedir("vpn_estado", json!({})).await?;
    let publica_srv = r["publica"].as_str().unwrap_or("").to_string();
    let (_, casa, _) = redes_de_casa();
    let texto = texto_cliente(&c, &publica_srv, &privada, &ip, p.todo_trafico, &casa);
    crate::bitacora::anotar(&e, "sistema", &format!("{} añadió el dispositivo «{nombre}» a la VPN", yo.usuario), json!({ "ruta": "red" }));
    let archivo = format!("{}.conf", nombre.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect::<String>().trim_matches('-').chars().take(15).collect::<String>().trim_end_matches('-').to_string());
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "nombre": nombre, "ip": ip, "configuracion": texto, "qr_svg": crate::totp::qr_svg(&texto), "archivo": if archivo == ".conf" { "crewdeck.conf".into() } else { archivo } }))))
}

/// Da de alta un par con su clave pública (del formulario o de un teléfono, 68b) → (id, IP). La VPN debe estar encendida.
pub(crate) async fn alta_par(e: &Estado, nombre: &str, publica: &str, todo: bool, por: &str) -> R<(i64, String)> {
    let c = config(e);
    if !c.activa {
        return Err(error(StatusCode::CONFLICT, "Enciende la VPN antes de añadir dispositivos"));
    }
    if !clave_valida(publica) {
        return Err(error(StatusCode::BAD_REQUEST, "La clave del dispositivo no es válida"));
    }
    let lista = dispositivos(e);
    if lista.len() >= MAX_DISPOSITIVOS {
        return Err(error(StatusCode::CONFLICT, "Ya hay demasiados dispositivos"));
    }
    let s = subred_valida(&c.subred).ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "Subred guardada no válida"))?;
    let mut usadas: std::collections::HashSet<String> = lista.iter().map(|d| d.ip.clone()).collect();
    usadas.extend(crate::sedes::ips_usadas(e));
    let ip = (2..=254u8).map(|n| format!("{}.{}.{}.{n}", s[0], s[1], s[2])).find(|ip| !usadas.contains(ip)).ok_or_else(|| error(StatusCode::CONFLICT, "No quedan direcciones libres en la subred"))?;
    let id = {
        let con = e.0.datos.c();
        con.execute("INSERT INTO vpn_dispositivos (nombre, ip, clave_publica, todo_trafico, creado, creado_por) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![nombre, ip, publica, todo as i64, ahora(), por])
            .map_err(|_| error(StatusCode::CONFLICT, "No se pudo guardar el dispositivo (¿nombre o clave repetidos?)"))?;
        con.last_insert_rowid()
    };
    if let Err(x) = pedir("vpn_pares", args_pares(e, &c)).await {
        let _ = e.0.datos.c().execute("DELETE FROM vpn_dispositivos WHERE id=?1", [id]);
        return Err(x);
    }
    Ok((id, ip))
}

/// Quita un par (al quitar el teléfono que lo usaba). Si la VPN está apagada, solo se borra la fila.
pub(crate) async fn baja_par(e: &Estado, id: i64) -> R<()> {
    let c = config(e);
    let n = e.0.datos.c().execute("DELETE FROM vpn_dispositivos WHERE id=?1", [id]).unwrap_or(0);
    if n > 0 && c.activa {
        pedir("vpn_pares", args_pares(e, &c)).await?;
    }
    Ok(())
}

/// Revisión externa, punto 1: al quitar una cuenta o quitarle el rol de administrador, se dan de baja los pares que
/// creó (a mano o con sus teléfonos) → sus nombres. Los teléfonos que usaban esos pares se quedan solo con fotos.
pub(crate) async fn baja_creados_por(e: &Estado, usuario: &str) -> Vec<String> {
    let c = config(e);
    let nombres: Vec<String> = dispositivos(e).into_iter().filter(|d| d.por.eq_ignore_ascii_case(usuario)).map(|d| d.nombre).collect();
    if nombres.is_empty() {
        return nombres;
    }
    {
        let con = e.0.datos.c();
        let _ = con.execute("DELETE FROM vpn_dispositivos WHERE creado_por=?1 COLLATE NOCASE", [usuario]);
        let _ = con.execute("UPDATE dispositivos SET vpn=NULL, permisos='fotos' WHERE vpn IS NOT NULL AND vpn NOT IN (SELECT id FROM vpn_dispositivos)", []);
    }
    if c.activa {
        let _ = pedir("vpn_pares", args_pares(e, &c)).await;
    }
    nombres
}

/// ¿Está encendida la VPN de Crewdeck? (para ofrecerla al conectar un teléfono)
pub(crate) fn activa(e: &Estado) -> bool {
    config(e).activa
}

/// El puerto UDP local de WireGuard (para el puente del WebSocket, 68b).
pub(crate) fn puerto(e: &Estado) -> u16 {
    config(e).puerto
}

/// Lo que necesita la app para montar su túnel (sin claves privadas: la suya la generó el teléfono).
pub(crate) async fn datos_cliente(e: &Estado, ip: &str) -> R<Value> {
    let c = config(e);
    let r = pedir("vpn_estado", json!({})).await?;
    let (_, casa, _) = redes_de_casa();
    Ok(json!({
        "direccion": format!("{ip}/32"), "dns": c.dns, "permitidas": permitidas(&c.subred, false, &casa),
        "clave_servidor": r["publica"], "endpoint": (!c.endpoint.is_empty()).then(|| format!("{}:{}", c.endpoint, c.puerto)),
        "ws": "/api/vpn/ws", "keepalive": 25,
        // Fuera de casa la app llega por el túnel de Cloudflare (la dirección con que se conectó puede ser la de casa).
        "ws_publico": e.0.datos.ajuste("tunel_dominio").filter(|d| crate::tunel::dominio_valido(d)).map(|d| format!("wss://{d}/api/vpn/ws")),
    }))
}

pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let c = config(&e);
    let nombre: String = e.0.datos.c().query_row("SELECT nombre FROM vpn_dispositivos WHERE id=?1", [id], |r| r.get(0)).map_err(|_| error(StatusCode::NOT_FOUND, "Ese dispositivo no existe"))?;
    e.0.datos.c().execute("DELETE FROM vpn_dispositivos WHERE id=?1", [id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo quitar"))?;
    if c.activa {
        pedir("vpn_pares", args_pares(&e, &c)).await?;
    }
    crate::bitacora::anotar(&e, "sistema", &format!("{} quitó el dispositivo «{nombre}» de la VPN", yo.usuario), json!({ "ruta": "red" }));
    Ok(Json(json!({ "quitado": id })))
}

/// IP pública de casa, preguntándole a un servicio externo (solo si la persona pulsa «Detectar»).
pub async fn ip_publica(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let o = tokio::time::timeout(
        Duration::from_secs(8),
        tokio::process::Command::new("curl").args(["-fsS", "--max-time", "6", "--proto", "=https", "--url", "https://api.ipify.org"]).stdin(std::process::Stdio::null()).kill_on_drop(true).output(),
    )
    .await
    .ok()
    .and_then(|r| r.ok())
    .filter(|o| o.status.success());
    let ip = o.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| ipv4(s).is_some()).ok_or_else(|| error(StatusCode::BAD_GATEWAY, "No se pudo averiguar la IP pública (¿hay internet?)"))?;
    Ok(Json(json!({ "ip": ip })))
}

/// Al arrancar: si la VPN estaba encendida, que el servidor tenga los dispositivos de la base de datos.
pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let c = config(&e);
        if c.activa {
            if let Err(m) = crate::ayudante::pedir("vpn_pares", args_pares(&e, &c), Duration::from_secs(60)).await {
                eprintln!("VPN: no se pudieron poner al día los dispositivos: {m}");
            }
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn validaciones() {
        assert!(clave_valida("yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk="));
        assert!(!clave_valida("yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk") && !clave_valida("yAnz5TF lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk="));
        assert_eq!(subred_valida("10.73.0.0/24"), Some([10, 73, 0]));
        assert!(subred_valida("172.20.5.0/24").is_some() && subred_valida("192.168.77.0/24").is_some());
        for m in ["8.8.8.0/24", "10.73.0.1/24", "10.73.0.0/16", "172.32.0.0/24", "10.73.0.0", "010.1.1.0/24"] {
            assert!(subred_valida(m).is_none(), "{m}");
        }
        assert!(ip_en_subred("10.73.0.2", [10, 73, 0]) && !ip_en_subred("10.73.0.1", [10, 73, 0]) && !ip_en_subred("10.73.1.2", [10, 73, 0]) && !ip_en_subred("10.73.0.255", [10, 73, 0]));
        for b in ["casa.duckdns.org", "189.203.4.10", "mi-casa.ejemplo.mx"] {
            assert!(endpoint_valido(b), "{b}");
        }
        for m in ["", "casa", "-x.com", "a..b", "1.2.3", "casa.org:51820", "http://casa.org", "ca sa.org", "999.1.1.1"] {
            assert!(!endpoint_valido(m), "{m}");
        }
        assert!(se_pisan("10.73.0.0/24", "10.0.0.0/8") && se_pisan("10.73.0.0/24", "10.73.0.0/24") && !se_pisan("10.73.0.0/24", "192.168.0.0/24") && !se_pisan("10.73.0.0/24", "10.73.1.0/24"));
    }

    #[test]
    fn pares_del_ayudante() {
        let k = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
        let ok = json!({ "puerto": 51820, "subred": "10.73.0.0/24", "pares": [{ "clave": k, "ip": "10.73.0.2" }] });
        let p = leer_pares(&ok).unwrap();
        assert!(texto_pares(&p).contains("AllowedIPs = 10.73.0.2/32"));
        for malo in [
            json!({ "puerto": 22, "subred": "10.73.0.0/24", "pares": [] }),
            json!({ "puerto": 51820, "subred": "8.8.8.0/24", "pares": [] }),
            json!({ "puerto": 51820, "subred": "10.73.0.0/24", "pares": [{ "clave": k, "ip": "10.73.0.1" }] }),
            json!({ "puerto": 51820, "subred": "10.73.0.0/24", "pares": [{ "clave": "x\nPostUp = rm -rf /", "ip": "10.73.0.2" }] }),
            json!({ "puerto": 51820, "subred": "10.73.0.0/24", "pares": [{ "clave": k, "ip": "10.73.0.2" }, { "clave": k, "ip": "10.73.0.3" }] }),
            json!({ "puerto": 51820, "subred": "10.73.0.0/24", "pares": [{ "clave": k, "ip": "10.73.0.2\nPostUp=x" }] }),
        ] {
            assert!(leer_pares(&malo).is_err(), "{malo}");
        }
    }

    #[test]
    fn cliente() {
        let c = Config { activa: true, puerto: 51820, subred: "10.73.0.0/24".into(), endpoint: "casa.duckdns.org".into(), dns: vec!["192.168.0.1".into()] };
        let t = texto_cliente(&c, "SRV=", "PRIV=", "10.73.0.2", false, &["192.168.0.0/24".into()]);
        assert!(t.contains("AllowedIPs = 10.73.0.0/24, 192.168.0.0/24") && t.contains("Endpoint = casa.duckdns.org:51820") && t.contains("DNS = 192.168.0.1") && t.contains("Address = 10.73.0.2/32"));
        let t = texto_cliente(&c, "SRV=", "PRIV=", "10.73.0.2", true, &["192.168.0.0/24".into()]);
        assert!(t.contains("AllowedIPs = 0.0.0.0/0, ::/0"));
    }
}
